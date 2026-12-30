//! What is remembered between runs: provider, model and effort per provider, and the look.

use std::path::{Path, PathBuf};

use agents::{Provider, SettingKind};
use gpui_kit::{App, BorrowAppContext as _, Global};
use serde_json::{Value, json};
use skills::{Author, Profile};

use crate::appearance::Appearance;
use crate::trophies::Deed;

pub struct Preferences(Value);

impl Global for Preferences {}

impl Preferences {
    pub fn read(cx: &App) -> &Self {
        cx.global()
    }

    /// Takes in what another window of the IDE saved meanwhile.
    pub fn refresh(cx: &mut App) {
        if let Some(value) = stored() {
            cx.set_global(Self(value));
        }
    }

    pub fn update(cx: &mut App, change: impl FnOnce(&mut Self)) {
        Self::refresh(cx);
        cx.update_global(|preferences: &mut Self, _| {
            change(preferences);
            preferences.save();
        });
    }

    pub fn appearance(&self) -> Appearance {
        Appearance::from_json(&self.0["appearance"]).unwrap_or_default()
    }

    pub fn set_appearance(&mut self, appearance: Value) {
        self.0["appearance"] = appearance;
    }

    /// Missing or damaged preferences only mean defaults.
    pub fn load() -> Self {
        Self(stored().unwrap_or_else(|| json!({})))
    }

    /// The test command of a project. It is kept here and not in the project, so that opening
    /// someone else's folder never brings a command along.
    pub fn check(&self, root: &Path) -> Option<String> {
        let command = self.0.get("checks")?.get(root.to_str()?)?.as_str()?;
        Some(command.to_string())
    }

    pub fn set_check(&mut self, root: &Path, command: &str) {
        if let Some(root) = root.to_str() {
            if !self.0["checks"].is_object() {
                self.0["checks"] = json!({});
            }
            self.0["checks"][root] = command.into();
        }
    }

    /// Whether new versions come by themselves.
    pub fn updates_itself(&self) -> bool {
        self.0["updates"] != "by hand"
    }

    pub fn set_updates_itself(&mut self, itself: bool) {
        self.0["updates"] = match itself {
            true => Value::Null,
            false => "by hand".into(),
        };
    }

    /// The folders opened lately, last one first.
    pub fn recent(&self) -> Vec<PathBuf> {
        let folders = self.0["recent"].as_array().into_iter().flatten();
        folders
            .filter_map(|folder| Some(PathBuf::from(folder.as_str()?)))
            .collect()
    }

    pub fn add_recent(&mut self, folder: &Path) {
        const MOST: usize = 5;
        let mut folders = self.recent();
        folders.retain(|known| known != folder);
        folders.insert(0, folder.to_path_buf());
        folders.truncate(MOST);
        self.0["recent"] = json!(folders);
    }

    /// The GitHub account the user linked.
    pub fn account(&self) -> Option<Author> {
        serde_json::from_value(self.0["account"].clone()).ok()
    }

    pub fn set_account(&mut self, account: Option<&Author>) {
        self.0["account"] = json!(account);
    }

    pub fn profile(&self) -> Profile {
        let text = |name: &str| self.0["profile"][name].as_str().unwrap_or_default().into();
        Profile {
            name: text("name"),
            bio: text("bio"),
            mark: self.0["profile"]["mark"].as_u64().unwrap_or_default(),
        }
    }

    pub fn set_profile(&mut self, profile: &Profile) {
        self.0["profile"] = json!({
            "name": profile.name,
            "bio": profile.bio,
            "mark": profile.mark,
        });
    }

    pub fn deeds(&self, deed: Deed) -> u32 {
        self.0["deeds"][deed.id()].as_u64().unwrap_or_default() as u32
    }

    /// Counts one more and returns how many there are.
    pub fn add_deed(&mut self, deed: Deed) -> u32 {
        let count = self.deeds(deed).saturating_add(1);
        if !self.0["deeds"].is_object() {
            self.0["deeds"] = json!({});
        }
        self.0["deeds"][deed.id()] = count.into();
        count
    }

    pub fn provider(&self) -> Provider {
        Provider::ALL
            .into_iter()
            .find(|provider| self.0["provider"] == provider.id())
            .unwrap_or(Provider::OpenCode)
    }

    pub fn set_provider(&mut self, provider: Provider) {
        self.0["provider"] = provider.id().into();
    }

    /// The model comes first: the efforts on offer depend on it.
    pub fn settings(&self, provider: Provider) -> Vec<(SettingKind, String)> {
        [SettingKind::Model, SettingKind::Effort]
            .into_iter()
            .filter_map(|kind| {
                let value = self.0.get(provider.id())?.get(key(kind)?)?.as_str()?;
                Some((kind, value.to_string()))
            })
            .collect()
    }

    pub fn set(&mut self, provider: Provider, kind: SettingKind, value: &str) {
        let Some(key) = key(kind) else {
            return;
        };
        if !self.0[provider.id()].is_object() {
            self.0[provider.id()] = json!({});
        }
        self.0[provider.id()][key] = value.into();
    }

    fn save(&self) {
        // Losing a preference is not worth interrupting the user for.
        if let Some(path) = path() {
            let _ = path.parent().map(std::fs::create_dir_all);
            let _ = files::save(&path, &self.0.to_string(), Default::default(), None);
        }
    }
}

fn key(kind: SettingKind) -> Option<&'static str> {
    match kind {
        SettingKind::Model => Some("model"),
        SettingKind::Effort => Some("effort"),
        // A mode that skips approvals must be a choice made again in every session.
        SettingKind::Mode => None,
    }
}

fn stored() -> Option<Value> {
    let bytes = std::fs::read(path()?).ok()?;
    serde_json::from_slice(&bytes).ok().filter(Value::is_object)
}

fn path() -> Option<PathBuf> {
    Some(folder()?.join("preferences.json"))
}

/// The folder for what the IDE itself remembers.
pub fn folder() -> Option<PathBuf> {
    let folder = if cfg!(windows) {
        PathBuf::from(std::env::var_os("APPDATA")?)
    } else if let Some(folder) = std::env::var_os("XDG_CONFIG_HOME") {
        folder.into()
    } else {
        std::env::home_dir()?.join(".config")
    };
    Some(folder.join(crate::brand::NAME))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[core::prelude::v1::test]
    fn recent_folders_keep_order_without_repeating() {
        let mut preferences = Preferences(json!({}));
        for folder in ["a", "b", "c", "d", "e", "f", "c"] {
            preferences.add_recent(Path::new(folder));
        }
        let recent = ["c", "f", "e", "d", "b"].map(PathBuf::from);
        assert_eq!(preferences.recent(), recent);
    }

    #[core::prelude::v1::test]
    fn updates_come_by_themselves_until_told_otherwise() {
        // Whoever stops getting updates by mistake does not get the correction either.
        let mut preferences = Preferences(json!({}));
        assert!(preferences.updates_itself());
        preferences.set_updates_itself(false);
        assert!(!preferences.updates_itself());
        preferences.set_updates_itself(true);
        assert!(preferences.updates_itself());
    }

    #[core::prelude::v1::test]
    fn damaged_preferences_fall_back_to_defaults() {
        let preferences =
            Preferences(json!({ "provider": 3, "kimi": "x", "opencode": { "model": 1 } }));
        assert_eq!(preferences.provider(), Provider::OpenCode);
        assert!(preferences.settings(Provider::Kimi).is_empty());
        assert!(preferences.settings(Provider::OpenCode).is_empty());
        assert_eq!(preferences.account(), None);
        assert!(preferences.updates_itself());
        assert_eq!(preferences.deeds(Deed::Judged), 0);
        assert_eq!(preferences.profile(), Profile::default());
    }
}
