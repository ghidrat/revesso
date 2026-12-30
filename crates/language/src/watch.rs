//! The files a server asked to hear about.

use std::path::{Path, PathBuf};

use globset::{GlobBuilder, GlobMatcher};
use serde_json::Value;

use crate::place;

const METHOD: &str = "workspace/didChangeWatchedFiles";

#[derive(Default)]
pub struct Watched(Vec<(String, Vec<Watcher>)>);

struct Watcher {
    /// What the pattern is relative to, when it says so.
    base: Option<PathBuf>,
    pattern: GlobMatcher,
}

impl Watched {
    /// Takes note of the parameters of `client/registerCapability`.
    pub fn add(&mut self, params: &Value) {
        for registration in params["registrations"].as_array().into_iter().flatten() {
            if registration["method"] != METHOD {
                continue;
            }
            let id = registration["id"].as_str().unwrap_or_default();
            let watchers = registration["registerOptions"]["watchers"].as_array();
            let watchers = watchers.into_iter().flatten().filter_map(watcher);
            self.0.push((id.into(), watchers.collect()));
        }
    }

    pub fn remove(&mut self, params: &Value) {
        // The protocol really spells it like this.
        for gone in params["unregisterations"].as_array().into_iter().flatten() {
            self.0.retain(|(id, _)| gone["id"] != id.as_str());
        }
    }

    pub fn contains(&self, path: &Path) -> bool {
        self.0
            .iter()
            .flat_map(|(_, watchers)| watchers)
            .any(|watcher| {
                let path = match &watcher.base {
                    Some(base) => path.strip_prefix(base).ok(),
                    None => Some(path),
                };
                path.is_some_and(|path| watcher.pattern.is_match(path))
            })
    }
}

fn watcher(watcher: &Value) -> Option<Watcher> {
    let pattern = &watcher["globPattern"];
    let (base, pattern) = match pattern.as_str() {
        Some(pattern) => (None, pattern),
        None => {
            let base = &pattern["baseUri"];
            let base = base.as_str().or_else(|| base["uri"].as_str())?;
            let base = place::to_path(&base.parse().ok()?)?;
            (Some(base), pattern["pattern"].as_str()?)
        }
    };
    let pattern = GlobBuilder::new(pattern)
        .literal_separator(true)
        .case_insensitive(cfg!(windows))
        .build()
        .ok()?;
    Some(Watcher {
        base,
        pattern: pattern.compile_matcher(),
    })
}

#[cfg(all(test, windows))]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn matches_only_what_was_asked_for() {
        let mut watched = Watched::default();
        watched.add(&json!({ "registrations": [
            { "id": "a", "method": METHOD, "registerOptions": { "watchers": [
                { "globPattern": "**/*.{py,pyi}" },
                { "globPattern": "C:/fora/**/*.cfg" },
                { "globPattern": { "baseUri": "file:///c%3A/p", "pattern": "*.toml" } },
            ] } },
            { "id": "b", "method": "textDocument/completion", "registerOptions": {} },
        ] }));
        for path in [
            "C:\\p\\x\\a.py",
            "C:\\outro\\a.PYI",
            "C:\\p\\a.toml",
            "C:\\fora\\x\\a.cfg",
        ] {
            assert!(watched.contains(Path::new(path)), "{path}");
        }
        for path in [
            "C:\\p\\a.ts",
            "C:\\p\\x\\a.toml",
            "C:\\q\\a.toml",
            "C:\\p\\a.cfg",
        ] {
            assert!(!watched.contains(Path::new(path)), "{path}");
        }
        watched.remove(&json!({ "unregisterations": [{ "id": "a", "method": METHOD }] }));
        assert!(!watched.contains(Path::new("C:\\p\\a.py")));
    }
}
