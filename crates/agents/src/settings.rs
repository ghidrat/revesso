//! Choices an agent offers for its session: model, effort and mode.

use agent_client_protocol::v1::schema::{
    SessionConfigKind, SessionConfigOption, SessionConfigOptionCategory,
    SessionConfigSelectOptions, SessionModeState,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SettingKind {
    Model,
    Effort,
    /// How freely the agent acts, such as only planning or never asking.
    Mode,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Setting {
    pub kind: SettingKind,
    pub current: String,
    pub choices: Vec<Choice>,
    /// The agent's name for this option, or `None` when it uses the older mode API.
    pub(crate) option: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub id: String,
    pub name: String,
}

/// Reads an agent's options. Those the IDE has no control for are left at the agent's default.
pub(crate) fn from_options(options: Vec<SessionConfigOption>) -> Vec<Setting> {
    options
        .into_iter()
        .filter_map(|option| {
            let kind = match option.category? {
                SessionConfigOptionCategory::Model => SettingKind::Model,
                SessionConfigOptionCategory::ThoughtLevel => SettingKind::Effort,
                SessionConfigOptionCategory::Mode => SettingKind::Mode,
                _ => return None,
            };
            let SessionConfigKind::Select(select) = option.kind else {
                return None;
            };
            let choices = match select.options {
                SessionConfigSelectOptions::Ungrouped(options) => options,
                SessionConfigSelectOptions::Grouped(groups) => {
                    groups.into_iter().flat_map(|group| group.options).collect()
                }
                _ => return None,
            };
            Some(Setting {
                kind,
                current: select.current_value.to_string(),
                choices: choices
                    .into_iter()
                    .map(|choice| Choice {
                        id: choice.value.to_string(),
                        name: choice.name,
                    })
                    .collect(),
                option: Some(option.id.to_string()),
            })
        })
        .collect()
}

pub(crate) fn from_modes(modes: SessionModeState) -> Setting {
    Setting {
        kind: SettingKind::Mode,
        current: modes.current_mode_id.to_string(),
        choices: modes
            .available_modes
            .into_iter()
            .map(|mode| Choice {
                id: mode.id.to_string(),
                name: mode.name,
            })
            .collect(),
        option: None,
    }
}
