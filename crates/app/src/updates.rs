//! New versions of the IDE. They are fetched, checked and put in place while the current one goes
//! on working, and take effect the next time it opens.

use std::fs::{self, File};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use gpui_kit::*;
use releases::{Release, Version};

use crate::preferences::Preferences;
use crate::{net, project};

/// Opening the window and the project comes first.
const FIRST: Duration = Duration::from_secs(10);
const PAUSE: Duration = Duration::from_secs(6 * 60 * 60);

pub enum Status {
    Idle,
    Looking,
    /// There was nothing newer.
    Current,
    Fetching(Version),
    /// In place, for the next time the IDE opens.
    Ready(Version),
    Failed(SharedString),
}

pub struct Updates {
    pub status: Status,
    /// The version waiting for the IDE to open again. It stays on offer while the next one comes.
    ready: Option<Version>,
    work: Task<()>,
    _rounds: Task<()>,
}

/// Where versions come from and where this one is installed.
#[derive(Clone)]
struct Source {
    repository: String,
    key: String,
    folder: PathBuf,
}

impl Source {
    fn find() -> Option<Self> {
        Some(Self {
            repository: project::repository()?,
            key: project::update_key()?,
            folder: releases::installed_in()?,
        })
    }

    fn address(&self, rest: &str) -> String {
        project::github(&format!("{}/releases/{rest}", self.repository))
    }

    /// The newest published version, when it is newer than this one.
    fn look(&self) -> io::Result<Option<Release>> {
        let text = net::published(&self.address("latest/download/versao.json"))?;
        let release = Release::read(&text, &self.key)?;
        Ok((release.version > current()).then_some(release))
    }

    fn install(&self, release: &Release) -> io::Result<()> {
        let folder = downloads()?;
        fs::create_dir_all(&folder)?;
        // Another window may be doing the same.
        let lock = File::create(folder.join("trava"))?;
        lock.lock()?;
        // What an interrupted round left behind.
        for entry in fs::read_dir(&folder)?.flatten() {
            if entry.file_name().to_string_lossy().starts_with("Revesso-") {
                let _ = fs::remove_file(entry.path());
            }
        }
        if self.is_in_place(release) {
            return Ok(());
        }
        let name = release.file_name();
        let path = folder.join(&name);
        let address = self.address(&format!("download/v{}/{name}", release.version));
        net::download(&address, &path, release.size)?;
        let installed = release
            .check(&path)
            .and_then(|installer| installer.run(&self.folder));
        // It is as big as the program, and has no other use.
        let _ = fs::remove_file(&path);
        installed?;
        match self.is_in_place(release) {
            true => Ok(()),
            false => Err(io::Error::other("O instalador não trocou a versão.")),
        }
    }

    fn is_in_place(&self, release: &Release) -> bool {
        releases::version_in(&self.folder).is_some_and(|version| version >= release.version)
    }
}

impl Updates {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let rounds = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(FIRST).await;
            cx.background_spawn(async {
                // This version opened and stayed open, so the one it replaced can go.
                if let Some(folder) = releases::installed_in() {
                    releases::clean(&folder);
                }
            })
            .await;
            loop {
                let round = this.update(cx, |this, cx| {
                    Preferences::refresh(cx);
                    if Preferences::read(cx).updates_itself() {
                        this.look(cx);
                    }
                });
                if round.is_err() {
                    return;
                }
                cx.background_executor().timer(PAUSE).await;
            }
        });
        Self {
            status: Status::Idle,
            ready: None,
            work: Task::ready(()),
            _rounds: rounds,
        }
    }

    /// Why this copy does not update, if it does not.
    pub fn obstacle() -> Option<&'static str> {
        if project::repository().is_none() || project::update_key().is_none() {
            return Some(
                "As atualizações começam quando houver uma chave para assinar as versões.",
            );
        }
        match releases::installed_in() {
            Some(_) => None,
            None => Some("Esta cópia não veio do instalador, então não se atualiza."),
        }
    }

    pub fn is_busy(&self) -> bool {
        matches!(self.status, Status::Looking | Status::Fetching(_))
    }

    pub fn ready(&self) -> Option<&Version> {
        self.ready.as_ref()
    }

    /// Looks for a new version and puts it in place.
    pub fn look(&mut self, cx: &mut Context<Self>) {
        let Some(source) = Source::find().filter(|_| !self.is_busy()) else {
            return;
        };
        let ready = self.ready().cloned();
        self.set(Status::Looking, cx);
        self.work = cx.spawn(async move |this, cx| {
            let set = |status, cx: &mut AsyncApp| {
                let _ = this.update(cx, |this, cx| this.set(status, cx));
            };
            let asked = source.clone();
            let found = cx.background_spawn(async move { asked.look() }).await;
            let release = match found {
                Ok(Some(release)) if ready.as_ref() != Some(&release.version) => release,
                other => {
                    let status = match (ready, other) {
                        (Some(version), _) => Status::Ready(version),
                        (None, Err(error)) => Status::Failed(net::explain(&error).into()),
                        (None, Ok(_)) => Status::Current,
                    };
                    return set(status, cx);
                }
            };
            let version = release.version.clone();
            set(Status::Fetching(version.clone()), cx);
            let installed = cx
                .background_spawn(async move { source.install(&release) })
                .await;
            let status = match (installed, ready) {
                (Ok(()), _) => Status::Ready(version),
                (Err(_), Some(version)) => Status::Ready(version),
                (Err(error), None) => Status::Failed(net::explain(&error).into()),
            };
            set(status, cx);
        });
    }

    fn set(&mut self, status: Status, cx: &mut Context<Self>) {
        if let Status::Ready(version) = &status {
            self.ready = Some(version.clone());
        }
        self.status = status;
        cx.notify();
    }
}

/// The version that is running.
pub fn current() -> Version {
    // Cargo only accepts versions that parse.
    Version::parse(env!("CARGO_PKG_VERSION")).unwrap_or(Version::new(0, 0, 0))
}

/// A folder of this computer only, unlike the preferences, which may follow the user.
fn downloads() -> io::Result<PathBuf> {
    let local = std::env::var_os("LOCALAPPDATA")
        .ok_or_else(|| io::Error::other("Falta a pasta de dados do usuário."))?;
    Ok(Path::new(&local)
        .join(crate::brand::NAME)
        .join("atualizacao"))
}
