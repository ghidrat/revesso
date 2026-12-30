//! One running server and the conversation with it.

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::marker::PhantomData;
use std::path::{Path, PathBuf};
use std::pin::Pin;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, mpsc as blocking};
use std::task::{Context, Poll};
use std::time::{Duration, Instant};
use std::{fmt, thread};

use futures::channel::{mpsc, oneshot};
use lsp_types::PublishDiagnosticsParams;
use lsp_types::notification::Notification;
use lsp_types::request::Request;
use programs::Invocation;
use serde::de::DeserializeOwned;
use serde::{Deserialize, Serialize};
use serde_json::value::RawValue;
use serde_json::{Value, json};

use crate::watch::Watched;
use crate::wire;

/// How long a server may take to say goodbye.
const FAREWELL: Duration = Duration::from_secs(3);

#[derive(Debug)]
pub enum Event {
    /// The problems of a file, whenever the server thinks they changed.
    Problems(PublishDiagnosticsParams),
    /// Problems the server gave when asked may no longer be true.
    Stale,
    /// Something the server wants the user to read.
    Message(String),
    /// The server is gone; no more events follow.
    Exited(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// The server is gone.
    Gone,
    Refused {
        code: i64,
        message: String,
    },
    Unreadable(String),
}

impl Error {
    /// The answer would be about a text that is no longer there, so asking again makes sense.
    pub fn is_outdated(&self) -> bool {
        // ServerCancelled and ContentModified.
        matches!(
            self,
            Self::Refused {
                code: -32802 | -32801,
                ..
            }
        )
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Gone => f.write_str("o servidor fechou"),
            Self::Refused { message, .. } => f.write_str(message),
            Self::Unreadable(error) => write!(f, "resposta ilegível: {error}"),
        }
    }
}

impl std::error::Error for Error {}

#[derive(Deserialize)]
struct Incoming<'a> {
    #[serde(borrow)]
    id: Option<&'a RawValue>,
    method: Option<String>,
    #[serde(borrow)]
    params: Option<&'a RawValue>,
    #[serde(borrow)]
    result: Option<&'a RawValue>,
    error: Option<Refusal>,
}

#[derive(Deserialize)]
struct Refusal {
    code: i64,
    message: String,
}

type Answer = Result<Box<RawValue>, Error>;

/// What a server may ask about the place it works in.
pub struct Host {
    /// Settings by section. A section that is not here keeps the server's defaults.
    pub settings: Value,
    /// The `workspaceFolders` of the protocol.
    pub folders: Value,
}

/// What the threads of a server share.
struct Link {
    /// `None` ends the writer, and with it the server's input.
    out: blocking::Sender<Option<Vec<u8>>>,
    waiting: Mutex<HashMap<i64, oneshot::Sender<Answer>>>,
    next: AtomicI64,
    watched: Mutex<Watched>,
    host: Host,
}

impl Link {
    fn send(&self, message: &impl Serialize) {
        if let Ok(body) = serde_json::to_vec(message) {
            let _ = self.out.send(Some(body));
        }
    }

    fn waiting(&self) -> MutexGuard<'_, HashMap<i64, oneshot::Sender<Answer>>> {
        self.waiting
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }

    fn watched(&self) -> MutexGuard<'_, Watched> {
        self.watched
            .lock()
            .unwrap_or_else(|error| error.into_inner())
    }
}

pub struct Server {
    link: Arc<Link>,
    process: Option<Child>,
}

/// An answer on its way. Dropping it tells the server not to bother.
pub struct Reply<T> {
    id: i64,
    link: Arc<Link>,
    answer: oneshot::Receiver<Answer>,
    done: bool,
    _result: PhantomData<fn() -> T>,
}

impl<T: DeserializeOwned> Future for Reply<T> {
    type Output = Result<T, Error>;

    fn poll(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Self::Output> {
        let answer = match Pin::new(&mut self.answer).poll(cx) {
            Poll::Pending => return Poll::Pending,
            Poll::Ready(answer) => answer.unwrap_or(Err(Error::Gone)),
        };
        self.done = true;
        Poll::Ready(answer.and_then(|result| {
            serde_json::from_str(result.get()).map_err(|error| Error::Unreadable(error.to_string()))
        }))
    }
}

impl<T> Drop for Reply<T> {
    fn drop(&mut self) {
        if !self.done && self.link.waiting().remove(&self.id).is_some() {
            self.link.send(&json!({
                "jsonrpc": "2.0",
                "method": "$/cancelRequest",
                "params": { "id": self.id },
            }));
        }
    }
}

impl Server {
    /// Runs `program`, without `hidden` environment variables.
    pub fn start(
        program: &Invocation,
        hidden: &[&str],
        host: Host,
    ) -> io::Result<(Self, mpsc::UnboundedReceiver<Event>)> {
        let mut command = Command::new(&program.program);
        command
            .args(&program.args)
            // Not in the project: Windows also looks for libraries in the current folder.
            .current_dir(program.program.parent().unwrap_or(Path::new("/")))
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped());
        for name in hidden {
            command.env_remove(name);
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            const CREATE_NO_WINDOW: u32 = 0x0800_0000;
            command.creation_flags(CREATE_NO_WINDOW);
        }
        let mut process = command.spawn()?;
        let (Some(stdin), Some(stdout), Some(stderr)) = (
            process.stdin.take(),
            process.stdout.take(),
            process.stderr.take(),
        ) else {
            return Err(io::ErrorKind::BrokenPipe.into());
        };
        let (mut server, events) = Self::connect(stdout, stdin, stderr, host)?;
        server.process = Some(process);
        Ok((server, events))
    }

    pub(crate) fn connect(
        from: impl Read + Send + 'static,
        mut to: impl Write + Send + 'static,
        log: impl Read + Send + 'static,
        host: Host,
    ) -> io::Result<(Self, mpsc::UnboundedReceiver<Event>)> {
        let (out, outgoing) = blocking::channel::<Option<Vec<u8>>>();
        let (events, event_rx) = mpsc::unbounded();
        let link = Arc::new(Link {
            out,
            waiting: Mutex::default(),
            next: AtomicI64::new(1),
            watched: Mutex::default(),
            host,
        });
        // Writing may block while the server is busy, so it never happens on the caller's thread.
        thread::Builder::new()
            .name("lsp-write".into())
            .spawn(move || {
                while let Ok(Some(body)) = outgoing.recv() {
                    if wire::write(&mut to, &body).is_err() {
                        return;
                    }
                }
            })?;
        // A log nobody reads fills its pipe and stops the server.
        let last_words = Arc::new(Mutex::new(LastWords::default()));
        let heard = last_words.clone();
        let logger = thread::Builder::new()
            .name("lsp-log".into())
            .spawn(move || keep_end(log, &heard))?;
        let reader = link.clone();
        thread::Builder::new()
            .name("lsp-read".into())
            .spawn(move || {
                let mut from = BufReader::new(from);
                let error = loop {
                    match wire::read(&mut from) {
                        Ok(Some(body)) => receive(&body, &reader, &events),
                        Ok(None) => break None,
                        Err(error) => break Some(error.to_string()),
                    }
                };
                reader.waiting().clear();
                let reason = error.unwrap_or_else(|| {
                    // The log ends with the process, unless something it started holds it open.
                    let deadline = Instant::now() + Duration::from_millis(500);
                    while !logger.is_finished() && Instant::now() < deadline {
                        thread::sleep(Duration::from_millis(5));
                    }
                    let words = last_words.lock().unwrap_or_else(|error| error.into_inner());
                    words.reason()
                });
                let _ = events.unbounded_send(Event::Exited(reason));
            })?;
        Ok((
            Self {
                link,
                process: None,
            },
            event_rx,
        ))
    }

    pub fn request<R: Request>(&self, params: R::Params) -> Reply<R::Result>
    where
        R::Params: Serialize,
        R::Result: DeserializeOwned,
    {
        self.ask(R::METHOD, &params)
    }

    pub(crate) fn ask<T>(&self, method: &str, params: &impl Serialize) -> Reply<T> {
        let id = self.link.next.fetch_add(1, Ordering::Relaxed);
        let (sender, answer) = oneshot::channel();
        self.link.waiting().insert(id, sender);
        let mut message = json!({
            "jsonrpc": "2.0",
            "id": id,
            "method": method,
            "params": params,
        });
        // Some servers refuse a null where the protocol has nothing.
        if message["params"].is_null()
            && let Some(message) = message.as_object_mut()
        {
            message.remove("params");
        }
        self.link.send(&message);
        Reply {
            id,
            link: self.link.clone(),
            answer,
            done: false,
            _result: PhantomData,
        }
    }

    pub fn notify<N: Notification>(&self, params: N::Params)
    where
        N::Params: Serialize,
    {
        self.outlet().notify::<N>(params);
    }

    pub fn outlet(&self) -> Outlet {
        Outlet(self.link.clone())
    }
}

/// Tells things to a server from anywhere. What comes after its end goes nowhere.
pub struct Outlet(Arc<Link>);

impl Outlet {
    pub fn notify<N: Notification>(&self, params: N::Params)
    where
        N::Params: Serialize,
    {
        self.0.send(&json!({
            "jsonrpc": "2.0",
            "method": N::METHOD,
            "params": params,
        }));
    }

    /// Those of `paths` the server asked to hear about.
    pub fn watched<'a>(&self, paths: impl Iterator<Item = &'a PathBuf>) -> Vec<&'a PathBuf> {
        let watched = self.0.watched();
        paths.filter(|path| watched.contains(path)).collect()
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        let mut answer = self.ask::<Value>("shutdown", &Value::Null);
        let link = self.link.clone();
        let process = self.process.take();
        let farewell = move || {
            let deadline = Instant::now() + FAREWELL;
            let pause = || thread::sleep(Duration::from_millis(20));
            // The protocol wants `exit` only after the answer to `shutdown`.
            while matches!(answer.answer.try_recv(), Ok(None)) && Instant::now() < deadline {
                pause();
            }
            link.send(&json!({ "jsonrpc": "2.0", "method": "exit" }));
            let _ = link.out.send(None);
            let Some(mut process) = process else {
                return;
            };
            while matches!(process.try_wait(), Ok(None)) && Instant::now() < deadline {
                pause();
            }
            let _ = process.kill();
            let _ = process.wait();
        };
        let _ = thread::Builder::new()
            .name("lsp-end".into())
            .spawn(farewell);
    }
}

/// What a server wrote in its log before it ended.
#[derive(Default)]
struct LastWords {
    end: Vec<u8>,
    /// Why it crashed. Much more may follow, about where in its code.
    crash: Option<String>,
}

impl LastWords {
    const KEEP: usize = 4096;

    fn add(&mut self, words: &[u8]) {
        self.end.extend_from_slice(words);
        if self.crash.is_none() {
            self.crash = crash(&String::from_utf8_lossy(&self.end));
        }
        let extra = self.end.len().saturating_sub(Self::KEEP);
        self.end.drain(..extra);
    }

    fn reason(&self) -> String {
        let end = String::from_utf8_lossy(&self.end);
        let last = end
            .lines()
            .rev()
            .map(str::trim)
            .find(|line| !line.is_empty());
        let reason = self.crash.as_deref().or(last);
        // It goes in one line of the window.
        reason
            .unwrap_or("fechou sozinho")
            .chars()
            .take(300)
            .collect()
    }
}

/// How Go and Rust programs tell why they gave up, once the whole line is there.
fn crash(log: &str) -> Option<String> {
    let mut lines = log
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'));
    while let Some(line) = lines.next() {
        let line = line.trim();
        if line.starts_with("panic: ") || line.starts_with("fatal error: ") {
            return Some(line.into());
        }
        if line.contains("panicked at ") {
            return lines.next().map(|line| line.trim().into());
        }
    }
    None
}

fn keep_end(mut log: impl Read, words: &Mutex<LastWords>) {
    let mut buffer = [0; 4096];
    while let Ok(count @ 1..) = log.read(&mut buffer) {
        let mut words = words.lock().unwrap_or_else(|error| error.into_inner());
        words.add(&buffer[..count]);
    }
}

fn receive(body: &[u8], link: &Link, events: &mpsc::UnboundedSender<Event>) {
    // One bad message says nothing about the next, so it is only skipped.
    let Ok(message) = serde_json::from_slice::<Incoming>(body) else {
        return;
    };
    match (message.method.as_deref(), message.id) {
        (Some(method), Some(id)) => {
            let reply = answer(method, message.params, link, events);
            link.send(&match reply {
                Some(result) => json!({ "jsonrpc": "2.0", "id": id, "result": result }),
                None => json!({
                    "jsonrpc": "2.0",
                    "id": id,
                    "error": { "code": -32601, "message": "not supported" },
                }),
            });
        }
        (Some(method), None) => notice(method, message.params, events),
        (None, Some(id)) => {
            let Some(waiting) = id
                .get()
                .parse()
                .ok()
                .and_then(|id| link.waiting().remove(&id))
            else {
                return;
            };
            let _ = waiting.send(match (message.error, message.result) {
                (Some(refusal), _) => Err(Error::Refused {
                    code: refusal.code,
                    message: refusal.message,
                }),
                (None, Some(result)) => Ok(result.to_owned()),
                (None, None) => Ok(RawValue::NULL.to_owned()),
            });
        }
        (None, None) => {}
    }
}

/// Answers a question of the server. Many stop working until they get one. `None` when the
/// client never said it can do that.
fn answer(
    method: &str,
    params: Option<&RawValue>,
    link: &Link,
    events: &mpsc::UnboundedSender<Event>,
) -> Option<Value> {
    let params = || serde_json::from_str::<Value>(params?.get()).ok();
    match method {
        "workspace/configuration" => {
            let params = params()?;
            let sections = params["items"].as_array()?.iter();
            let settings = sections.map(|item| {
                let section = item["section"].as_str().unwrap_or_default();
                link.host.settings[section].clone()
            });
            Some(settings.collect())
        }
        "workspace/workspaceFolders" => Some(link.host.folders.clone()),
        "client/registerCapability" => {
            link.watched().add(&params()?);
            Some(Value::Null)
        }
        "client/unregisterCapability" => {
            link.watched().remove(&params()?);
            Some(Value::Null)
        }
        "workspace/diagnostic/refresh" => {
            let _ = events.unbounded_send(Event::Stale);
            Some(Value::Null)
        }
        "window/workDoneProgress/create" | "window/showMessageRequest" => Some(Value::Null),
        method if method.starts_with("workspace/") && method.ends_with("/refresh") => {
            Some(Value::Null)
        }
        // The editor applies only what the user asked for.
        "workspace/applyEdit" => Some(json!({ "applied": false })),
        _ => None,
    }
}

fn notice(method: &str, params: Option<&RawValue>, events: &mpsc::UnboundedSender<Event>) {
    let Some(params) = params else {
        return;
    };
    let event = match method {
        "textDocument/publishDiagnostics" => {
            serde_json::from_str(params.get()).ok().map(Event::Problems)
        }
        "window/showMessage" => serde_json::from_str::<Value>(params.get())
            .ok()
            // Errors only: the rest is chatter about what the server is doing.
            .filter(|params| params["type"] == 1)
            .and_then(|params| Some(Event::Message(params["message"].as_str()?.into()))),
        _ => None,
    };
    if let Some(event) = event {
        let _ = events.unbounded_send(event);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use std::io::{PipeReader, PipeWriter, pipe};

    use futures::StreamExt;
    use futures::executor::block_on;

    use super::*;

    /// The server's side of a conversation.
    pub struct Fake {
        from: BufReader<PipeReader>,
        to: PipeWriter,
    }

    impl Fake {
        pub fn new() -> (Server, mpsc::UnboundedReceiver<Event>, Self) {
            let ((from, client_to), (client_from, to)) = (pipe().unwrap(), pipe().unwrap());
            let host = Host {
                settings: json!({ "a": { "b": 1 } }),
                folders: json!([{ "uri": "file:///p", "name": "p" }]),
            };
            let log = "aviso\nfalta memória\n\n".as_bytes();
            let (server, events) = Server::connect(client_from, client_to, log, host).unwrap();
            let from = BufReader::new(from);
            (server, events, Self { from, to })
        }

        /// The next message, or nothing once the client hung up.
        pub fn read(&mut self) -> Option<Value> {
            let body = wire::read(&mut self.from).unwrap()?;
            Some(serde_json::from_slice(&body).unwrap())
        }

        pub fn write(&mut self, message: Value) {
            wire::write(&mut self.to, message.to_string().as_bytes()).unwrap();
        }

        pub fn answer(&mut self, request: &Value, result: Value) {
            self.write(json!({ "jsonrpc": "2.0", "id": request["id"], "result": result }));
        }
    }

    #[test]
    fn every_question_of_the_server_gets_an_answer() {
        let (_server, _events, mut fake) = Fake::new();
        for (method, params, expected) in [
            (
                "workspace/configuration",
                json!({ "items": [{ "section": "a" }, { "section": "c" }, {}] }),
                json!([{ "b": 1 }, null, null]),
            ),
            (
                "workspace/workspaceFolders",
                Value::Null,
                json!([{ "uri": "file:///p", "name": "p" }]),
            ),
            (
                "client/registerCapability",
                json!({ "registrations": [] }),
                Value::Null,
            ),
            (
                "client/unregisterCapability",
                json!({ "unregisterations": [] }),
                Value::Null,
            ),
            (
                "window/workDoneProgress/create",
                json!({ "token": 1 }),
                Value::Null,
            ),
            (
                "window/showMessageRequest",
                json!({ "type": 1, "message": "" }),
                Value::Null,
            ),
            ("workspace/diagnostic/refresh", Value::Null, Value::Null),
            ("workspace/semanticTokens/refresh", Value::Null, Value::Null),
            (
                "workspace/applyEdit",
                json!({ "edit": {} }),
                json!({ "applied": false }),
            ),
        ] {
            for id in [json!(7), json!("texto")] {
                fake.write(json!({ "id": id, "method": method, "params": params }));
                let answer = fake.read().unwrap();
                assert_eq!(answer["id"], id, "{method}");
                assert_eq!(answer["result"], expected, "{method}");
                assert!(answer.get("error").is_none(), "{method}");
            }
        }
        fake.write(json!({ "id": 1, "method": "inventado/agora" }));
        assert_eq!(fake.read().unwrap()["error"]["code"], -32601);
    }

    #[test]
    fn answers_find_their_questions_in_any_order() {
        let (server, _events, mut fake) = Fake::new();
        let first = server.ask::<i32>("um", &Value::Null);
        let second = server.ask::<i32>("dois", &Value::Null);
        let third = server.ask::<i32>("três", &Value::Null);
        let empty = server.ask::<Option<i32>>("nada", &Value::Null);
        let questions: Vec<_> = (0..4).map(|_| fake.read().unwrap()).collect();
        fake.answer(&questions[1], json!(2));
        fake.answer(&questions[0], json!(1));
        fake.answer(&questions[3], Value::Null);
        fake.write(json!({
            "id": questions[2]["id"],
            "error": { "code": -32801, "message": "mudou" },
        }));
        assert_eq!(block_on(first), Ok(1));
        assert_eq!(block_on(second), Ok(2));
        assert_eq!(block_on(empty), Ok(None));
        assert!(block_on(third).unwrap_err().is_outdated());
    }

    #[test]
    fn a_question_nobody_waits_for_is_cancelled() {
        let (server, _events, mut fake) = Fake::new();
        drop(server.ask::<i32>("lento", &Value::Null));
        let question = fake.read().unwrap();
        let cancel = fake.read().unwrap();
        assert_eq!(cancel["method"], "$/cancelRequest");
        assert_eq!(cancel["params"]["id"], question["id"]);
        // An answer that comes anyway bothers nobody.
        fake.answer(&question, json!(1));
        let next = server.ask::<i32>("outro", &Value::Null);
        let question = fake.read().unwrap();
        fake.answer(&question, json!(2));
        assert_eq!(block_on(next), Ok(2));
    }

    #[test]
    fn a_crash_ends_every_wait_and_says_why() {
        let (server, mut events, mut fake) = Fake::new();
        let waiting = server.ask::<i32>("lento", &Value::Null);
        fake.read().unwrap();
        drop(fake);
        assert_eq!(block_on(waiting), Err(Error::Gone));
        let Some(Event::Exited(reason)) = block_on(events.next()) else {
            panic!("no goodbye");
        };
        assert_eq!(reason, "falta memória");
    }

    #[test]
    fn says_goodbye_in_the_order_of_the_protocol() {
        let (server, _events, mut fake) = Fake::new();
        drop(server);
        let shutdown = fake.read().unwrap();
        assert_eq!(shutdown["method"], "shutdown");
        fake.answer(&shutdown, Value::Null);
        assert_eq!(fake.read().unwrap()["method"], "exit");
        assert_eq!(fake.read(), None);
    }

    #[test]
    fn passes_on_problems_and_errors_only() {
        let (_server, mut events, mut fake) = Fake::new();
        fake.write(json!({ "method": "window/showMessage",
            "params": { "type": 3, "message": "indexando" } }));
        fake.write(json!({ "method": "$/progress", "params": {} }));
        fake.write(json!({ "method": "window/showMessage",
            "params": { "type": 1, "message": "quebrou" } }));
        fake.write(json!({ "method": "textDocument/publishDiagnostics",
            "params": { "uri": "file:///c%3A/a.ts", "diagnostics": [] } }));
        assert!(matches!(block_on(events.next()), Some(Event::Message(text)) if text == "quebrou"));
        assert!(matches!(block_on(events.next()), Some(Event::Problems(_))));
    }

    #[test]
    fn a_crash_is_told_by_its_reason_and_not_by_its_stack() {
        let reason = |log: &str| {
            let mut words = LastWords::default();
            // In pieces, as a pipe gives them.
            log.as_bytes().chunks(7).for_each(|chunk| words.add(chunk));
            words.reason()
        };
        let stack = "\t/_work/server.go:123 +0x1d\n".repeat(400);
        let go = format!("aviso\npanic: índice fora do limite\n\ngoroutine 1:\n{stack}");
        assert_eq!(reason(&go), "panic: índice fora do limite");
        let rust = "thread 'main' panicked at src/a.rs:1:2:\nsem memória\nnote: run with X\n";
        assert_eq!(reason(rust), "sem memória");
        assert_eq!(reason("um\ndois\n\n"), "dois");
        assert_eq!(reason(""), "fechou sozinho");
    }
}
