//! Paths and the URIs servers know them by.

use std::path::{Component, Path, PathBuf, Prefix};

use lsp_types::Uri;

/// `None` for a path that is not absolute or not Unicode.
pub fn to_uri(path: &Path) -> Option<Uri> {
    let mut uri = String::from("file://");
    let mut parts = path.components();
    match parts.next()? {
        Component::Prefix(prefix) => match prefix.kind() {
            Prefix::Disk(letter) | Prefix::VerbatimDisk(letter) => {
                // Servers compare URIs as text, and editors write the drive like this.
                uri.push('/');
                uri.push(letter.to_ascii_lowercase() as char);
                uri.push_str("%3A");
            }
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                encode(&mut uri, host.to_str()?);
                uri.push('/');
                encode(&mut uri, share.to_str()?);
            }
            _ => return None,
        },
        Component::RootDir => {}
        _ => return None,
    }
    for part in parts {
        if let Component::Normal(part) = part {
            uri.push('/');
            encode(&mut uri, part.to_str()?);
        }
    }
    uri.parse().ok()
}

fn encode(uri: &mut String, part: &str) {
    for byte in part.bytes() {
        if byte.is_ascii_alphanumeric() || b"-._~".contains(&byte) {
            uri.push(byte as char);
        } else {
            uri.push_str(&format!("%{byte:02X}"));
        }
    }
}

/// `None` for anything but a file.
pub fn to_path(uri: &Uri) -> Option<PathBuf> {
    let rest = uri.as_str().strip_prefix("file://")?;
    let rest = rest.split(['?', '#']).next()?;
    let (host, path) = rest.split_at(rest.find('/')?);
    let path = decode(path)?;
    if !cfg!(windows) {
        return Some(path.into());
    }
    let mut path = path.replace('/', "\\");
    if !host.is_empty() && host != "localhost" {
        return Some(format!("\\\\{}{path}", decode(host)?).into());
    }
    path.remove(0);
    // The drive the way Windows writes it, so the path equals the one from the file tree.
    if path.as_bytes().get(1) == Some(&b':') {
        path[..1].make_ascii_uppercase();
    }
    Some(path.into())
}

/// Whether `path` is on this computer or on the network share where `folder` is. Just looking at
/// a path of another computer sends it the user's name.
pub fn is_near(path: &Path, folder: &Path) -> bool {
    let share = |path: &Path| match path.components().next() {
        Some(Component::Prefix(prefix)) => match prefix.kind() {
            Prefix::UNC(host, share) | Prefix::VerbatimUNC(host, share) => {
                Some((host.to_ascii_lowercase(), share.to_ascii_lowercase()))
            }
            // A device or a pipe is no place for a source file.
            Prefix::DeviceNS(_) | Prefix::Verbatim(_) => Some(Default::default()),
            Prefix::Disk(_) | Prefix::VerbatimDisk(_) => None,
        },
        _ => None,
    };
    share(path).is_none_or(|place| share(folder) == Some(place))
}

/// Without the `\\?\` that Windows puts before resolved paths, which many programs refuse.
pub fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|path| path.strip_prefix("\\\\?\\")) {
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => rest.into(),
        _ => path,
    }
}

fn decode(text: &str) -> Option<String> {
    let mut bytes = Vec::with_capacity(text.len());
    let mut rest = text.bytes();
    while let Some(byte) = rest.next() {
        if byte != b'%' {
            bytes.push(byte);
            continue;
        }
        let digits = [rest.next()?, rest.next()?];
        let digits = std::str::from_utf8(&digits).ok()?;
        bytes.push(u8::from_str_radix(digits, 16).ok()?);
    }
    String::from_utf8(bytes).ok()
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn paths_and_uris_go_both_ways() {
        for (path, uri) in [
            ("C:\\a b\\ação.ts", "file:///c%3A/a%20b/a%C3%A7%C3%A3o.ts"),
            ("D:\\x\\[id]#100%.py", "file:///d%3A/x/%5Bid%5D%23100%25.py"),
            ("\\\\casa\\pasta\\a.ts", "file://casa/pasta/a.ts"),
        ] {
            assert_eq!(to_uri(Path::new(path)).unwrap().as_str(), uri);
            assert_eq!(to_path(&uri.parse().unwrap()).unwrap(), Path::new(path));
        }
    }

    #[test]
    fn understands_how_other_programs_write_them() {
        for uri in [
            "file:///C:/a/b.ts",
            "file:///c:/a/b.ts",
            "file:///c%3a/a/b.ts",
        ] {
            assert_eq!(
                to_path(&uri.parse().unwrap()).unwrap(),
                Path::new("C:\\a\\b.ts")
            );
        }
        let verbatim = Path::new("\\\\?\\C:\\a\\b.ts");
        assert_eq!(to_uri(verbatim).unwrap().as_str(), "file:///c%3A/a/b.ts");
        assert_eq!(plain(verbatim.into()), Path::new("C:\\a\\b.ts"));
        assert_eq!(to_path(&"untitled:a".parse().unwrap()), None);
        assert_eq!(to_uri(Path::new("a\\b.ts")), None);
    }

    #[test]
    fn only_the_share_of_the_project_is_near() {
        let near = |path: &str, folder: &str| is_near(Path::new(path), Path::new(folder));
        assert!(near("D:\\lib\\a.ts", "C:\\p"));
        assert!(near("C:\\lib\\a.ts", "\\\\nas\\equipe\\p"));
        assert!(near("\\\\NAS\\Equipe\\a.ts", "\\\\nas\\equipe\\p"));
        assert!(near("\\\\?\\C:\\a.ts", "C:\\p"));
        assert!(!near("\\\\outro\\equipe\\a.ts", "\\\\nas\\equipe\\p"));
        assert!(!near("\\\\nas\\equipe\\a.ts", "C:\\p"));
        assert!(!near("\\\\.\\pipe\\a", "C:\\p"));
    }
}
