//! ACP client: runs an agent's official CLI and turns its session into plain events.
//! Login and tokens stay inside the CLI.

mod provider;
mod settings;

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::ConnectionTo;
use agent_client_protocol::v1::schema::{
    CancelNotification, ContentBlock, ContentChunk, InitializeRequest, NewSessionRequest,
    PermissionOptionKind, PromptRequest, RequestPermissionOutcome, RequestPermissionRequest,
    RequestPermissionResponse, SelectedPermissionOutcome, SessionId, SessionNotification,
    SessionUpdate, SetSessionConfigOptionRequest, SetSessionModeRequest, TextContent,
    ToolCallContent, ToolCallLocation, ToolCallUpdateFields,
};
use agent_client_protocol::{AcpAgent, AcpAgentConfig, Agent, Client, ConnectTo, Error, ErrorCode};
use futures::channel::{mpsc, oneshot};
use futures::{FutureExt, StreamExt};

pub use provider::{OFFERS_READ, Offer, Provider};
pub use settings::{Choice, Setting, SettingKind};

#[derive(Debug)]
pub enum Command {
    Prompt(String),
    Cancel,
    /// Picks a choice of a [`Setting`]. Ignored during a turn.
    Set(SettingKind, String),
}

#[derive(Debug)]
pub enum Event {
    /// The session takes prompts from now on.
    Ready,
    /// The agent's settings, whenever they may have changed.
    Settings(Vec<Setting>),
    Text(String),
    /// A tool started, or more about it became known.
    Tool {
        id: String,
        title: Option<String>,
        /// The files it says it works on.
        paths: Vec<PathBuf>,
    },
    Permission(Permission),
    TurnEnded,
    /// Something was refused, but the session goes on.
    Notice(String),
    /// The CLI has no account. The connection is over.
    LoginRequired,
    /// The connection is over; no more events follow.
    Failed(String),
}

#[derive(Debug)]
pub struct Permission {
    /// The full command, or what the agent calls the action.
    pub action: String,
    /// The files it touches.
    pub paths: Vec<PathBuf>,
    /// What it would write, when the agent says so.
    pub edits: Vec<Edit>,
    pub options: Vec<PermissionChoice>,
    /// Send the chosen option id. Dropping it answers "cancelled".
    pub reply: oneshot::Sender<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    pub path: PathBuf,
    /// `None` for a new file.
    pub old: Option<String>,
    pub new: String,
}

#[derive(Debug, Clone)]
pub struct PermissionChoice {
    pub id: String,
    pub label: String,
    /// The agent will not ask again for actions like this one.
    pub lasting: bool,
}

pub struct Session {
    pub commands: mpsc::UnboundedSender<Command>,
    pub events: mpsc::UnboundedReceiver<Event>,
}

/// Starts `provider` in `cwd`, with `preferred` settings where the agent still offers them.
/// Dropping `commands` ends the agent.
pub fn start(
    provider: Provider,
    preferred: Vec<(SettingKind, String)>,
    cwd: PathBuf,
    project: &Path,
) -> std::io::Result<Session> {
    let server = provider.server(project)?;
    let config = AcpAgentConfig::new(server.program)
        .args(server.args)
        .envs(provider.env().iter().copied());
    connect(AcpAgent::new(config), preferred, cwd)
}

fn connect(
    agent: impl ConnectTo<Client> + Send + 'static,
    preferred: Vec<(SettingKind, String)>,
    cwd: PathBuf,
) -> std::io::Result<Session> {
    let (commands, command_rx) = mpsc::unbounded();
    let (event_tx, events) = mpsc::unbounded();
    std::thread::Builder::new()
        .name("acp".into())
        .spawn(move || {
            let session = run(agent, preferred, cwd, command_rx, event_tx.clone());
            if let Err(error) = futures::executor::block_on(session) {
                let _ = event_tx.unbounded_send(if error.code == ErrorCode::AUTH_REQUIRED {
                    Event::LoginRequired
                } else {
                    Event::Failed(error.to_string())
                });
            }
        })?;
    Ok(Session { commands, events })
}

/// The settings as last reported, shared with the notification handler.
#[derive(Clone)]
struct Settings {
    current: Arc<Mutex<Vec<Setting>>>,
    events: mpsc::UnboundedSender<Event>,
}

impl Settings {
    fn change(&self, change: impl FnOnce(&mut Vec<Setting>)) {
        let mut current = self
            .current
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        change(&mut current);
        let _ = self.events.unbounded_send(Event::Settings(current.clone()));
    }

    fn set_mode(&self, mode: String) {
        self.change(|settings| {
            for setting in settings {
                if setting.option.is_none() {
                    setting.current = mode.clone();
                }
            }
        });
    }

    /// Replaces the options, keeping a mode that came from the older API.
    fn set_options(&self, options: Vec<Setting>) {
        self.change(|settings| {
            settings.retain(|setting| setting.option.is_none());
            settings.extend(options);
        });
    }

    /// Finds a setting whose choice `value` exists and is not already current.
    fn find(&self, kind: SettingKind, value: &str) -> Option<Setting> {
        let current = self
            .current
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        current
            .iter()
            .find(|setting| setting.kind == kind)
            .filter(|setting| {
                setting.current != value && setting.choices.iter().any(|choice| choice.id == value)
            })
            .cloned()
    }

    async fn apply(
        &self,
        cx: &ConnectionTo<Agent>,
        session: &SessionId,
        kind: SettingKind,
        value: String,
    ) {
        let Some(setting) = self.find(kind, &value) else {
            return;
        };
        let result = match setting.option {
            Some(option) => {
                let request =
                    SetSessionConfigOptionRequest::new(session.clone(), option, value.as_str());
                cx.send_request(request).block_task().await.map(|response| {
                    self.set_options(settings::from_options(response.config_options))
                })
            }
            None => {
                let request = SetSessionModeRequest::new(session.clone(), value.clone());
                cx.send_request(request)
                    .block_task()
                    .await
                    .map(|_| self.set_mode(value))
            }
        };
        if let Err(error) = result {
            // Report the settings again, so the UI drops the choice that was refused.
            self.change(|_| {});
            let _ = self
                .events
                .unbounded_send(Event::Notice(format!("O agente recusou a opção: {error}")));
        }
    }
}

async fn run(
    agent: impl ConnectTo<Client> + 'static,
    preferred: Vec<(SettingKind, String)>,
    cwd: PathBuf,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::UnboundedSender<Event>,
) -> Result<(), Error> {
    let updates = events.clone();
    let permissions = events.clone();
    let settings = Settings {
        current: Arc::default(),
        events: events.clone(),
    };
    let reported = settings.clone();

    Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification, _cx| {
                match notification.update {
                    SessionUpdate::ConfigOptionUpdate(update) => {
                        reported.set_options(settings::from_options(update.config_options));
                    }
                    SessionUpdate::CurrentModeUpdate(update) => {
                        reported.set_mode(update.current_mode_id.to_string());
                    }
                    update => {
                        if let Some(event) = to_event(update) {
                            let _ = updates.unbounded_send(event);
                        }
                    }
                }
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: RequestPermissionRequest, responder, cx| {
                let (reply, answer) = oneshot::channel();
                let _ = permissions.unbounded_send(Event::Permission(Permission {
                    action: action(&request.tool_call.fields),
                    edits: edits(&request.tool_call.fields),
                    paths: request
                        .tool_call
                        .fields
                        .locations
                        .unwrap_or_default()
                        .into_iter()
                        .map(|location| location.path)
                        .collect(),
                    options: request
                        .options
                        .into_iter()
                        .map(|option| PermissionChoice {
                            id: option.option_id.to_string(),
                            label: option.name,
                            lasting: option.kind == PermissionOptionKind::AllowAlways,
                        })
                        .collect(),
                    reply,
                }));
                // The user may take minutes; waiting here would stall every other message.
                cx.spawn(async move {
                    let outcome = match answer.await {
                        Ok(id) => {
                            RequestPermissionOutcome::Selected(SelectedPermissionOutcome::new(id))
                        }
                        Err(_) => RequestPermissionOutcome::Cancelled,
                    };
                    responder.respond(RequestPermissionResponse::new(outcome))
                })
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(agent, async move |cx: ConnectionTo<Agent>| {
            cx.send_request(InitializeRequest::new(ProtocolVersion::V1))
                .block_task()
                .await?;
            let session = cx
                .send_request(NewSessionRequest::new(cwd))
                .block_task()
                .await?;
            let session_id = session.session_id;

            let mut offered = settings::from_options(session.config_options.unwrap_or_default());
            if let Some(modes) = session.modes
                && !offered
                    .iter()
                    .any(|setting| setting.kind == SettingKind::Mode)
            {
                offered.push(settings::from_modes(modes));
            }
            settings.change(|settings| *settings = offered);
            for (kind, value) in preferred {
                settings.apply(&cx, &session_id, kind, value).await;
            }
            let _ = events.unbounded_send(Event::Ready);

            while let Some(command) = commands.next().await {
                let text = match command {
                    Command::Prompt(text) => text,
                    Command::Set(kind, value) => {
                        settings.apply(&cx, &session_id, kind, value).await;
                        continue;
                    }
                    Command::Cancel => continue,
                };
                let prompt = PromptRequest::new(
                    session_id.clone(),
                    vec![ContentBlock::Text(TextContent::new(text))],
                );
                let mut turn = Box::pin(cx.send_request(prompt).block_task().fuse());
                loop {
                    futures::select! {
                        result = turn => {
                            result?;
                            let _ = events.unbounded_send(Event::TurnEnded);
                            break;
                        }
                        command = commands.next() => match command {
                            Some(Command::Cancel) => {
                                cx.send_notification(CancelNotification::new(session_id.clone()))?;
                            }
                            // The UI offers neither during a turn.
                            Some(Command::Prompt(_) | Command::Set(..)) => {}
                            None => return Ok(()),
                        },
                    }
                }
            }
            Ok(())
        })
        .await
}

fn to_event(update: SessionUpdate) -> Option<Event> {
    match update {
        SessionUpdate::AgentMessageChunk(ContentChunk {
            content: ContentBlock::Text(text),
            ..
        }) => Some(Event::Text(text.text)),
        SessionUpdate::ToolCall(call) => Some(Event::Tool {
            id: call.tool_call_id.to_string(),
            title: Some(call.title),
            paths: paths(&call.locations, &call.content),
        }),
        SessionUpdate::ToolCallUpdate(call) => Some(Event::Tool {
            id: call.tool_call_id.to_string(),
            title: call.fields.title,
            paths: paths(
                call.fields.locations.as_deref().unwrap_or_default(),
                call.fields.content.as_deref().unwrap_or_default(),
            ),
        }),
        _ => None,
    }
}

/// Titles may be shortened by the agent, so an approval shows the command itself.
fn action(call: &ToolCallUpdateFields) -> String {
    call.raw_input
        .as_ref()
        .and_then(|input| input.get("command")?.as_str())
        .or(call.title.as_deref())
        .unwrap_or("Ação sem descrição")
        .to_string()
}

fn paths(locations: &[ToolCallLocation], content: &[ToolCallContent]) -> Vec<PathBuf> {
    let edited = content.iter().filter_map(|content| match content {
        ToolCallContent::Diff(diff) => Some(diff.path.clone()),
        _ => None,
    });
    let located = locations.iter().map(|location| location.path.clone());
    located.chain(edited).collect()
}

fn edits(call: &ToolCallUpdateFields) -> Vec<Edit> {
    call.content
        .iter()
        .flatten()
        .filter_map(|content| match content {
            ToolCallContent::Diff(diff) => Some(Edit {
                path: diff.path.clone(),
                old: diff.old_text.clone(),
                new: diff.new_text.clone(),
            }),
            _ => None,
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use agent_client_protocol::v1::schema::{
        Diff, InitializeResponse, NewSessionResponse, PermissionOption, PromptResponse,
        SessionConfigOption, SessionConfigOptionCategory, SessionConfigOptionValue,
        SessionConfigSelectOption, SessionMode, SessionModeState, SetSessionConfigOptionResponse,
        SetSessionModeResponse, StopReason, ToolCallUpdate,
    };

    fn models(current: &str) -> Vec<SessionConfigOption> {
        let choices = ["a", "b"].map(|id| SessionConfigSelectOption::new(id, id));
        vec![
            SessionConfigOption::select("m", "Model", current.to_string(), choices.to_vec())
                .category(SessionConfigOptionCategory::Model),
        ]
    }

    /// An agent that asks before every turn and answers with the outcome.
    fn agent(signed_in: bool) -> impl ConnectTo<Client> + Send + 'static {
        Agent
            .v1()
            .on_receive_request(
                async |request: InitializeRequest, responder, _| {
                    responder.respond(InitializeResponse::new(request.protocol_version))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async move |_: NewSessionRequest, responder, _| {
                    if !signed_in {
                        return responder.respond_with_error(Error::auth_required());
                    }
                    let modes = ["ask", "yolo"].map(|id| SessionMode::new(id, id));
                    responder.respond(
                        NewSessionResponse::new("s")
                            .config_options(models("a"))
                            .modes(SessionModeState::new("ask", modes.to_vec())),
                    )
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async |request: SetSessionConfigOptionRequest, responder, _| {
                    let SessionConfigOptionValue::ValueId { value } = request.value else {
                        return responder.respond_with_error(Error::invalid_params());
                    };
                    responder.respond(SetSessionConfigOptionResponse::new(models(
                        &value.to_string(),
                    )))
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async |request: SetSessionModeRequest, responder, _| {
                    if request.mode_id.to_string() == "yolo" {
                        return responder.respond_with_error(Error::invalid_params());
                    }
                    responder.respond(SetSessionModeResponse::new())
                },
                agent_client_protocol::on_receive_request!(),
            )
            .on_receive_request(
                async |request: PromptRequest, responder, cx: ConnectionTo<Client>| {
                    let client = cx.clone();
                    cx.spawn(async move {
                        let fields = ToolCallUpdateFields::new()
                            .title("curto")
                            .content(vec![ToolCallContent::Diff(Diff::new("a.txt", "novo"))])
                            .raw_input(serde_json::json!({ "command": "rm -rf tudo" }));
                        let answer = client
                            .send_request(RequestPermissionRequest::new(
                                request.session_id.clone(),
                                ToolCallUpdate::new("t", fields),
                                vec![PermissionOption::new(
                                    "once",
                                    "Uma vez",
                                    PermissionOptionKind::AllowOnce,
                                )],
                            ))
                            .block_task()
                            .await?;
                        let text = match answer.outcome {
                            RequestPermissionOutcome::Selected(chosen) => {
                                chosen.option_id.to_string()
                            }
                            _ => "cancelado".into(),
                        };
                        client.send_notification(SessionNotification::new(
                            request.session_id,
                            SessionUpdate::AgentMessageChunk(ContentChunk::new(
                                ContentBlock::Text(TextContent::new(text)),
                            )),
                        ))?;
                        responder.respond(PromptResponse::new(StopReason::EndTurn))
                    })
                },
                agent_client_protocol::on_receive_request!(),
            )
    }

    fn next(session: &mut Session) -> Event {
        futures::executor::block_on(session.events.next()).unwrap()
    }

    fn current(event: Event) -> Vec<(SettingKind, String)> {
        let Event::Settings(settings) = event else {
            panic!("esperava opções, veio {event:?}");
        };
        settings
            .into_iter()
            .map(|setting| (setting.kind, setting.current))
            .collect()
    }

    #[test]
    fn restores_known_settings_and_ignores_missing_ones() {
        use SettingKind::{Mode, Model};
        let preferred = vec![(Model, "b".into()), (Model, "sumiu".into())];
        let mut session = connect(agent(true), preferred, ".".into()).unwrap();
        assert!(current(next(&mut session)).contains(&(Model, "a".into())));
        let restored = current(next(&mut session));
        assert!(restored.contains(&(Model, "b".into())));
        assert!(restored.contains(&(Mode, "ask".into())));
        assert!(matches!(next(&mut session), Event::Ready));
    }

    #[test]
    fn refused_setting_goes_back_and_the_session_survives() {
        let mut session = connect(agent(true), Vec::new(), ".".into()).unwrap();
        while !matches!(next(&mut session), Event::Ready) {}
        let send = |command| session.commands.unbounded_send(command).unwrap();
        send(Command::Set(SettingKind::Mode, "yolo".into()));
        send(Command::Prompt("oi".into()));
        assert!(current(next(&mut session)).contains(&(SettingKind::Mode, "ask".into())));
        assert!(matches!(next(&mut session), Event::Notice(_)));
        assert!(matches!(next(&mut session), Event::Permission(_)));
    }

    #[test]
    fn permission_shows_the_command_and_carries_the_answer() {
        for (answer, expected) in [(Some("once"), "once"), (None, "cancelado")] {
            let mut session = connect(agent(true), Vec::new(), ".".into()).unwrap();
            session
                .commands
                .unbounded_send(Command::Prompt("oi".into()))
                .unwrap();
            let permission = loop {
                if let Event::Permission(permission) = next(&mut session) {
                    break permission;
                }
            };
            assert_eq!(permission.action, "rm -rf tudo");
            let edit = Edit {
                path: "a.txt".into(),
                old: None,
                new: "novo".into(),
            };
            assert_eq!(permission.edits, [edit]);
            if let Some(answer) = answer {
                permission.reply.send(answer.into()).unwrap();
            } else {
                drop(permission);
            }
            assert!(matches!(next(&mut session), Event::Text(text) if text == expected));
            assert!(matches!(next(&mut session), Event::TurnEnded));
        }
    }

    #[test]
    fn missing_account_asks_for_login() {
        let mut session = connect(agent(false), Vec::new(), ".".into()).unwrap();
        assert!(matches!(next(&mut session), Event::LoginRequired));
    }
}
