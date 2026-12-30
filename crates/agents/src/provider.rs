//! The agents the IDE can run, and how to find and sign in to their official CLIs.

use std::io;
use std::path::{Path, PathBuf};

use programs::{Invocation, Search};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Provider {
    OpenCode,
    Kimi,
    Antigravity,
    Copilot,
    Codex,
    Junie,
    Claude,
}

/// What it takes to use an agent, from its own pages.
#[derive(Clone, Copy, Debug)]
pub struct Offer {
    /// There is a way to use it without paying that its terms allow here.
    pub free: bool,
    pub cost: &'static str,
    /// What to know before signing in.
    pub note: &'static str,
    pub page: &'static str,
}

/// When the offers were last read. They change often.
pub const OFFERS_READ: &str = "29/12/2026";

impl Provider {
    pub const ALL: [Self; 7] = [
        Self::OpenCode,
        Self::Copilot,
        Self::Antigravity,
        Self::Junie,
        Self::Codex,
        Self::Kimi,
        Self::Claude,
    ];

    /// Stable name for saved preferences.
    pub fn id(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Kimi => "kimi",
            Self::Antigravity => "antigravity",
            Self::Copilot => "copilot",
            Self::Codex => "codex",
            Self::Junie => "junie",
            Self::Claude => "claude",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::OpenCode => "OpenCode",
            Self::Kimi => "Kimi",
            Self::Antigravity => "Antigravity",
            Self::Copilot => "GitHub Copilot",
            Self::Codex => "Codex",
            Self::Junie => "Junie",
            Self::Claude => "Claude Code",
        }
    }

    /// The official page that explains how to install the CLI.
    pub fn install_page(self) -> &'static str {
        match self {
            Self::OpenCode => "https://opencode.ai/docs",
            Self::Kimi => {
                "https://www.kimi.com/code/docs/en/kimi-code-cli/guides/getting-started.html"
            }
            Self::Antigravity => "https://antigravity.google/docs/install?tab=cli",
            Self::Copilot => {
                "https://docs.github.com/en/copilot/how-tos/copilot-cli/set-up-copilot-cli/install-copilot-cli"
            }
            Self::Codex => "https://github.com/agentclientprotocol/codex-acp",
            Self::Junie => "https://junie.jetbrains.com/docs/junie-cli.html",
            Self::Claude => "https://code.claude.com/docs/en/setup",
        }
    }

    pub fn offer(self) -> Offer {
        match self {
            Self::OpenCode => Offer {
                free: true,
                cost: "Grátis com modelo no seu PC, ou plano Go",
                note: "Com o Ollama aberto, os modelos locais aparecem na lista, sem conta. Os \
                       modelos grátis da própria OpenCode ela reserva para os apps dela: usar \
                       aqui pode ser bloqueado.",
                page: "https://opencode.ai/docs/providers/",
            },
            Self::Copilot => Offer {
                free: true,
                cost: "Plano grátis, sem cartão",
                note: "No plano grátis o GitHub pode treinar com as conversas. Dá para desligar \
                       nas configurações do Copilot.",
                page: "https://github.com/features/copilot/plans",
            },
            Self::Antigravity => Offer {
                free: true,
                cost: "Plano grátis com limite semanal, 18 anos ou mais",
                note: "O Google permite usar por outro app, mas há relatos recentes de contas \
                       suspensas mesmo assim. Pense antes de entrar com uma conta importante.",
                page: "https://antigravity.google/docs/plans",
            },
            Self::Junie => Offer {
                free: true,
                cost: "Junie Lite grátis, sem cartão",
                note: "Entre com /account e escolha Lite em /model. As páginas da JetBrains \
                       discordam sobre a oferta continuar depois de 31/12/2026.",
                page: "https://junie.jetbrains.com/docs/junie-lite.html",
            },
            Self::Codex => Offer {
                free: false,
                cost: "ChatGPT Plus ou maior",
                note: "As páginas da OpenAI discordam sobre o plano grátis incluir o CLI.",
                page: "https://learn.chatgpt.com/docs/pricing",
            },
            Self::Kimi => Offer {
                free: false,
                cost: "Assinatura da Kimi",
                note: "A assinatura é só para uso interativo, sem automação.",
                page: "https://www.kimi.com/code/docs/en/kimi-code/membership.html",
            },
            Self::Claude => Offer {
                free: false,
                cost: "Assinatura do Claude",
                note: "Abre no terminal porque a Anthropic não permite o login dela dentro de \
                       outros apps.",
                page: "https://code.claude.com/docs/en/legal-and-compliance",
            },
        }
    }

    fn program(self) -> &'static str {
        match self {
            Self::OpenCode => "opencode",
            Self::Kimi => "kimi",
            Self::Antigravity => "agy",
            Self::Copilot => "copilot",
            // Codex speaks another protocol; this adapter runs it.
            Self::Codex => "codex-acp",
            Self::Junie => "junie",
            Self::Claude => "claude",
        }
    }

    /// Where the installer puts the CLI. A PATH change does not reach programs already open.
    fn install_folder(self) -> Option<PathBuf> {
        match self {
            Self::OpenCode | Self::Copilot | Self::Codex | Self::Junie => None,
            Self::Claude => std::env::home_dir().map(|home| home.join(".local").join("bin")),
            Self::Kimi => std::env::home_dir().map(|home| home.join(".kimi-code").join("bin")),
            Self::Antigravity => std::env::var_os("LOCALAPPDATA")
                .map(|folder| PathBuf::from(folder).join("agy").join("bin")),
        }
    }

    /// The CLI's ACP server. Antigravity's terms allow this only with the unmodified CLI, so
    /// it gets nothing beyond the documented command.
    pub(crate) fn server(self, project: &Path) -> io::Result<Invocation> {
        match self {
            Self::OpenCode | Self::Kimi | Self::Antigravity => self.invoke(&["acp"], Some(project)),
            Self::Copilot => self.invoke(&["--acp", "--stdio"], Some(project)),
            Self::Codex => self.invoke(&[], Some(project)),
            Self::Junie => self.invoke(&["--acp", "true"], Some(project)),
            Self::Claude => Err(io::ErrorKind::Unsupported.into()),
        }
    }

    /// Whether the user drives this agent by hand, in its own terminal interface.
    ///
    /// Anthropic does not let other products offer a claude.ai login or send requests with a
    /// subscription, but anyone may run the unmodified program and sign in there.
    pub fn is_console(self) -> bool {
        self == Self::Claude
    }

    /// The program itself, for an agent with [`Self::is_console`].
    pub fn console(self, project: &Path) -> io::Result<Invocation> {
        self.invoke(&[], Some(project))
    }

    /// Whether it is on this PC. One that came with `project` does not count.
    pub fn is_installed(self, project: Option<&Path>) -> bool {
        self.invoke(&[], project).is_ok()
    }

    /// The CLI's own sign-in. It keeps the account; the IDE never sees a token.
    pub fn login(self, project: &Path) -> io::Result<Invocation> {
        match self {
            Self::OpenCode => self.invoke(&["auth", "login"], Some(project)),
            Self::Kimi | Self::Antigravity | Self::Copilot => {
                self.invoke(&["login"], Some(project))
            }
            Self::Codex => {
                let mut login = Search::new(None, Some(project)).resolve("codex")?;
                login.args.push("login".into());
                Ok(login)
            }
            // Signing in is a command inside these.
            Self::Junie | Self::Claude => self.console(project),
        }
    }

    pub(crate) fn env(self) -> &'static [(&'static str, &'static str)] {
        match self {
            // OpenCode's default is to edit files and run commands without asking. This inline
            // config outranks the user's files, so inside the IDE both always need an answer.
            Self::OpenCode => &[(
                "OPENCODE_CONFIG_CONTENT",
                r#"{"permission":{"edit":"ask","bash":"ask"}}"#,
            )],
            _ => &[],
        }
    }

    fn invoke(self, args: &[&str], project: Option<&Path>) -> io::Result<Invocation> {
        let search = Search::new(self.install_folder(), project);
        let mut invocation = search.resolve(self.program())?;
        invocation
            .args
            .extend(args.iter().map(|arg| arg.to_string()));
        Ok(invocation)
    }
}
