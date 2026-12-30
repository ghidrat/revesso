//! The link with GitHub and the public shelf. Nothing here runs without a click.
//!
//! Signing in asks for no permission at all: it only proves which account is whose. The token is
//! used once, to ask GitHub who it belongs to, and then forgotten.

use std::io;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use gpui_kit::*;
use serde_json::Value;
use skills::{Author, Shelf};

use crate::preferences::{self, Preferences};
use crate::{net, project};

pub enum Link {
    Off,
    Asking,
    /// Waiting for the user to type `code` on `page`.
    Waiting {
        code: SharedString,
        page: SharedString,
    },
    Failed(SharedString),
}

pub enum Fetch {
    Idle,
    Busy,
    Failed(SharedString),
}

pub struct Community {
    shelf: Option<Arc<Shelf>>,
    pub fetch: Fetch,
    pub link: Link,
    fetching: Task<()>,
    linking: Task<()>,
}

impl Community {
    pub fn new(cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            shelf: None,
            fetch: Fetch::Idle,
            link: Link::Off,
            fetching: Task::ready(()),
            linking: Task::ready(()),
        };
        // What was fetched last time is good enough until the user asks for more.
        let kept = cx.background_spawn(async {
            let text = std::fs::read_to_string(kept_shelf()?).ok()?;
            Shelf::parse(&text).ok()
        });
        this.fetching = cx.spawn(async move |this, cx| {
            if let Some(shelf) = kept.await {
                let _ = this.update(cx, |this, cx| {
                    this.shelf.get_or_insert(Arc::new(shelf));
                    cx.notify();
                });
            }
        });
        this
    }

    pub fn shelf(&self) -> Option<&Arc<Shelf>> {
        self.shelf.as_ref()
    }

    pub fn fetch(&mut self, cx: &mut Context<Self>) {
        let Some(address) = project::shelf() else {
            return;
        };
        self.fetch = Fetch::Busy;
        cx.notify();
        let fetched = cx.background_spawn(async move {
            let text = net::get(&address, &[])?;
            let shelf = Shelf::parse(&text).map_err(io::Error::other)?;
            if let Some(path) = kept_shelf() {
                // Losing the copy only means fetching again.
                let _ = std::fs::write(path, text);
            }
            io::Result::Ok(shelf)
        });
        self.fetching = cx.spawn(async move |this, cx| {
            let fetched = fetched.await;
            let _ = this.update(cx, |this, cx| {
                this.fetch = match fetched {
                    Ok(shelf) => {
                        this.shelf = Some(Arc::new(shelf));
                        Fetch::Idle
                    }
                    Err(error) => Fetch::Failed(net::explain(&error).into()),
                };
                cx.notify();
            });
        });
    }

    /// Signs in with GitHub's device flow, made for apps that cannot keep a secret.
    pub fn link(&mut self, cx: &mut Context<Self>) {
        let Some(client) = project::github_client() else {
            return;
        };
        self.link = Link::Asking;
        cx.notify();
        self.linking = cx.spawn(async move |this, cx| {
            let linked = sign_in(client, &this, cx).await;
            let _ = this.update(cx, |this, cx| {
                this.link = match linked {
                    Ok(author) => {
                        Preferences::update(cx, |preferences| {
                            preferences.set_account(Some(&author));
                        });
                        Link::Off
                    }
                    Err(error) => Link::Failed(net::explain(&error).into()),
                };
                cx.notify();
            });
        });
    }

    pub fn cancel_link(&mut self, cx: &mut Context<Self>) {
        self.linking = Task::ready(());
        self.link = Link::Off;
        cx.notify();
    }

    pub fn unlink(&mut self, cx: &mut Context<Self>) {
        Preferences::update(cx, |preferences| preferences.set_account(None));
        cx.notify();
    }
}

fn kept_shelf() -> Option<PathBuf> {
    Some(preferences::folder()?.join("vitrine.json"))
}

async fn sign_in(
    client: String,
    this: &WeakEntity<Community>,
    cx: &mut AsyncApp,
) -> io::Result<Author> {
    let id = client.clone();
    let asked = cx.background_spawn(async move {
        net::post(&project::github("login/device/code"), &[("client_id", &id)])
    });
    let asked: Value = serde_json::from_str(&asked.await?)?;
    let text = |name: &str| {
        asked[name]
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| io::Error::other("O GitHub não aceitou o pedido de entrada."))
    };
    let (device, code) = (text("device_code")?, text("user_code")?);
    let page = text("verification_uri")?;
    let end = Instant::now() + Duration::from_secs(asked["expires_in"].as_u64().unwrap_or(900));
    let mut pause = Duration::from_secs(asked["interval"].as_u64().unwrap_or(5));
    this.update(cx, |this, cx| {
        this.link = Link::Waiting {
            code: code.into(),
            page: page.into(),
        };
        cx.notify();
    })
    .map_err(io::Error::other)?;

    while Instant::now() < end {
        cx.background_executor().timer(pause).await;
        let (client, device) = (client.clone(), device.clone());
        let reply = cx.background_spawn(async move {
            let fields = [
                ("client_id", client.as_str()),
                ("device_code", device.as_str()),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
            ];
            net::post(&project::github("login/oauth/access_token"), &fields)
        });
        let reply: Value = serde_json::from_str(&reply.await?)?;
        if let Some(token) = reply["access_token"].as_str() {
            let header = format!("Authorization: Bearer {token}");
            let user =
                cx.background_spawn(
                    async move { net::get(&project::github_api("user"), &[&header]) },
                );
            let user: Value = serde_json::from_str(&user.await?)?;
            return match (user["id"].as_u64(), user["login"].as_str()) {
                (Some(id), Some(login)) => Ok(Author {
                    id,
                    login: login.into(),
                }),
                _ => Err(io::Error::other("O GitHub não disse de quem é a conta.")),
            };
        }
        match reply["error"].as_str() {
            Some("authorization_pending") => {}
            Some("slow_down") => pause += Duration::from_secs(5),
            Some("access_denied") => return Err(io::Error::other("Você recusou a entrada.")),
            Some("expired_token") => break,
            _ => return Err(io::Error::other("O GitHub recusou a entrada.")),
        }
    }
    Err(io::Error::other("O código venceu. Tente de novo."))
}
