//! Talks to one provider from the terminal: `probe opencode "<prompt>"`.
//! Every permission request is cancelled.

use std::io::Write;
use std::time::Instant;

use agents::{Command, Event, Provider};
use futures::StreamExt;

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let [provider, prompt] = args.as_slice() else {
        return Err("uso: probe <opencode|kimi|antigravity> \"<prompt>\"".into());
    };
    let provider = Provider::ALL
        .into_iter()
        .find(|known| known.id() == provider)
        .ok_or("provider desconhecido")?;

    let begin = Instant::now();
    let folder = std::env::current_dir()?;
    let mut session = agents::start(provider, Vec::new(), folder.clone(), &folder)?;
    session
        .commands
        .unbounded_send(Command::Prompt(prompt.clone()))?;

    while let Some(event) = futures::executor::block_on(session.events.next()) {
        match event {
            Event::Ready => eprintln!("[pronto em {:?}]", begin.elapsed()),
            Event::Settings(settings) => {
                for setting in settings {
                    let count = setting.choices.len();
                    eprintln!("[{:?}: {} de {count}]", setting.kind, setting.current);
                }
            }
            Event::Text(text) => {
                print!("{text}");
                std::io::stdout().flush()?;
            }
            Event::Tool {
                title: Some(title), ..
            } => eprintln!("[ferramenta: {title}]"),
            Event::Tool { .. } => {}
            Event::Permission(permission) => {
                eprintln!("[permissão negada: {}]", permission.action);
            }
            Event::Notice(text) => eprintln!("[aviso: {text}]"),
            Event::TurnEnded => {
                eprintln!("\n[fim em {:?}]", begin.elapsed());
                return Ok(());
            }
            Event::LoginRequired => return Err("falta entrar na conta pelo CLI".into()),
            Event::Failed(error) => return Err(error.into()),
        }
    }
    Ok(())
}
