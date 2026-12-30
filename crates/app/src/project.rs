//! Where the project lives on GitHub. A value that is still empty turns off what depends on it,
//! which says so on screen.

/// `owner/name` of the repository.
const REPOSITORY: &str = "ghidrat/revesso";
/// The public half of the key that signs new versions, in hexadecimal. `instalador/chave.ps1`
/// makes the pair.
const UPDATE_KEY: &str = "";
/// The client id of the project's GitHub OAuth App, with device flow on. It is not a secret.
const GITHUB_CLIENT: &str = "";

fn value(known: &str, test: &str) -> Option<String> {
    let value = match cfg!(feature = "driver") {
        true => std::env::var(test).unwrap_or_default(),
        false => known.to_string(),
    };
    (!value.is_empty()).then_some(value)
}

pub fn repository() -> Option<String> {
    value(REPOSITORY, "TEST_REPOSITORY")
}

pub fn github_client() -> Option<String> {
    value(GITHUB_CLIENT, "TEST_GITHUB_CLIENT")
}

pub fn update_key() -> Option<String> {
    value(UPDATE_KEY, "TEST_UPDATE_KEY")
}

fn host(official: &str) -> String {
    value(official, "TEST_GITHUB").unwrap_or_else(|| official.into())
}

pub fn github(path: &str) -> String {
    format!("{}/{path}", host("https://github.com"))
}

pub fn github_api(path: &str) -> String {
    format!("{}/{path}", host("https://api.github.com"))
}

/// The shelf, written by the project's workflow to a branch of its own.
pub fn shelf() -> Option<String> {
    let repository = repository()?;
    let host = host("https://raw.githubusercontent.com");
    Some(format!("{host}/{repository}/vitrine/index.json"))
}
