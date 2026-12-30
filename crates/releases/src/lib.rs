//! Published versions of the IDE: whether one is genuine, and how it takes the place of the one
//! that is installed.
//!
//! A release is a small text, signed, that names one installer by size and content. Whoever
//! controls the site, or the way to it, can hold a version back, but cannot make up another one
//! nor pass an old one off as new.

use std::fs::{self, File};
use std::io::{self, Read, Seek};
use std::path::{Path, PathBuf};
use std::process::Command;

use ring::digest::{Context, SHA256};
use ring::signature::{ED25519, UnparsedPublicKey};
pub use semver::Version;
use serde::Deserialize;

const APP: &str = "revesso";
const TARGET: &str = "windows-x64";
/// Far above what an installer needs, and small enough not to fill the disk.
const MAX_SIZE: u64 = 300 << 20;

/// What the installer leaves beside the program.
const UNINSTALLER: &str = "desinstalar.exe";
const VERSION: &str = "versao.txt";
/// How the installer names a program that was running when it was replaced.
const REPLACED: &str = "revesso.antigo";

/// The published file: the release as text, and the signature of exactly that text.
#[derive(Deserialize)]
struct Envelope {
    release: String,
    signature: String,
}

#[derive(Deserialize)]
struct Fields {
    app: String,
    target: String,
    version: Version,
    size: u64,
    sha256: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Release {
    pub version: Version,
    pub size: u64,
    sha256: [u8; 32],
}

/// An installer that matches its release. It stays open so that nothing can change it on disk.
#[derive(Debug)]
pub struct Installer {
    path: PathBuf,
    _file: File,
}

impl Release {
    /// Reads a published file, if it was signed with the private half of `key`.
    pub fn read(text: &str, key: &str) -> io::Result<Self> {
        let envelope: Envelope = serde_json::from_str(text)?;
        let (Some(key), Some(signature)) =
            (bytes::<32>(key), bytes::<64>(envelope.signature.trim()))
        else {
            return Err(io::Error::other("A assinatura da versão nova é inválida."));
        };
        UnparsedPublicKey::new(&ED25519, key)
            .verify(envelope.release.as_bytes(), &signature)
            .map_err(|_| io::Error::other("A versão nova não foi assinada pelo Revesso."))?;
        let fields: Fields = serde_json::from_str(&envelope.release)?;
        if fields.app != APP || fields.target != TARGET || fields.size > MAX_SIZE {
            return Err(io::Error::other(
                "A versão nova não é para este computador.",
            ));
        }
        let sha256 = bytes(&fields.sha256)
            .ok_or_else(|| io::Error::other("A versão nova está descrita pela metade."))?;
        Ok(Self {
            version: fields.version,
            size: fields.size,
            sha256,
        })
    }

    /// The name of the installer, the same in the release and on disk.
    pub fn file_name(&self) -> String {
        format!("Revesso-{}-x64.exe", self.version)
    }

    /// Opens the installer at `path` if it is the one of this release.
    pub fn check(&self, path: &Path) -> io::Result<Installer> {
        let mut options = File::options();
        options.read(true);
        #[cfg(windows)]
        {
            use std::os::windows::fs::OpenOptionsExt;
            const FILE_SHARE_READ: u32 = 1;
            options.share_mode(FILE_SHARE_READ);
        }
        let mut file = options.open(path)?;
        let mut digest = Context::new(&SHA256);
        let mut size = 0;
        let mut buffer = vec![0; 1 << 16];
        loop {
            let read = file.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            size += read as u64;
            digest.update(&buffer[..read]);
        }
        if size != self.size || digest.finish().as_ref() != self.sha256 {
            return Err(io::Error::other(
                "A versão nova chegou incompleta ou alterada.",
            ));
        }
        file.rewind()?;
        Ok(Installer {
            path: path.to_path_buf(),
            _file: file,
        })
    }
}

impl Installer {
    /// Puts the new version in `folder` and waits for it to finish. Programs that are running
    /// from there go on as they are.
    pub fn run(self, folder: &Path) -> io::Result<()> {
        let mut command = Command::new(&self.path);
        command.current_dir(self.path.parent().unwrap_or(folder));
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // The folder comes last and without quotes, whatever it has in it.
            command.raw_arg("/S");
            let mut place = std::ffi::OsString::from("/D=");
            place.push(folder);
            command.raw_arg(place);
        }
        let status = command.status()?;
        match status.code() {
            Some(0) => Ok(()),
            code => Err(io::Error::other(format!(
                "O instalador não terminou (código {}).",
                code.unwrap_or(-1)
            ))),
        }
    }
}

/// The folder this program was installed in. A copy that nobody installed has none.
pub fn installed_in() -> Option<PathBuf> {
    let folder = std::env::current_exe().ok()?.parent()?.to_path_buf();
    folder.join(UNINSTALLER).is_file().then_some(folder)
}

/// The version in `folder`, which is newer than the one running after an update.
pub fn version_in(folder: &Path) -> Option<Version> {
    let text = fs::read_to_string(folder.join(VERSION)).ok()?;
    Version::parse(text.trim()).ok()
}

/// Removes the versions that were replaced while they ran, except those still running.
pub fn clean(folder: &Path) {
    for entry in fs::read_dir(folder).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(REPLACED) {
            let _ = fs::remove_file(entry.path());
        }
    }
}

fn bytes<const N: usize>(hex: &str) -> Option<[u8; N]> {
    if hex.len() != N * 2 || !hex.is_ascii() {
        return None;
    }
    let mut bytes = [0; N];
    for (byte, digits) in bytes.iter_mut().zip(hex.as_bytes().chunks(2)) {
        let digit = |ix: usize| (digits[ix] as char).to_digit(16);
        *byte = (digit(0)? << 4 | digit(1)?) as u8;
    }
    Some(bytes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use ring::signature::{Ed25519KeyPair, KeyPair};

    fn hex(bytes: &[u8]) -> String {
        bytes.iter().map(|byte| format!("{byte:02x}")).collect()
    }

    fn pair(seed: u8) -> Ed25519KeyPair {
        Ed25519KeyPair::from_seed_unchecked(&[seed; 32]).unwrap()
    }

    fn sign(release: &str, pair: &Ed25519KeyPair) -> String {
        let signature = hex(pair.sign(release.as_bytes()).as_ref());
        serde_json::json!({ "release": release, "signature": signature }).to_string()
    }

    fn describe(app: &str, target: &str, content: &[u8]) -> String {
        let sha256 = hex(ring::digest::digest(&SHA256, content).as_ref());
        serde_json::json!({
            "app": app, "target": target, "version": "0.2.0", "size": content.len(), "sha256": sha256,
        })
        .to_string()
    }

    #[test]
    fn accepts_only_what_the_key_signed() {
        let (ours, other) = (pair(1), pair(2));
        let key = hex(ours.public_key().as_ref());
        let release = describe(APP, TARGET, b"x");
        let read = Release::read(&sign(&release, &ours), &key).unwrap();
        assert_eq!(read.version, Version::new(0, 2, 0));
        assert_eq!(read.file_name(), "Revesso-0.2.0-x64.exe");

        assert!(Release::read(&sign(&release, &other), &key).is_err());
        let changed = sign(&release, &ours).replace("0.2.0", "0.3.0");
        assert!(Release::read(&changed, &key).is_err());
        // Without a key nothing is genuine.
        assert!(Release::read(&sign(&release, &ours), "").is_err());
        // Signed by us, for something else.
        for release in [describe("outro", TARGET, b"x"), describe(APP, "mac", b"x")] {
            assert!(Release::read(&sign(&release, &ours), &key).is_err());
        }
        assert!(Release::read("{}", &key).is_err());
    }

    #[test]
    fn a_version_cannot_carry_a_path() {
        let ours = pair(1);
        let release = describe(APP, TARGET, b"x").replace("0.2.0", "0.2.0/../../x");
        let key = hex(ours.public_key().as_ref());
        assert!(Release::read(&sign(&release, &ours), &key).is_err());
    }

    #[test]
    fn an_installer_must_be_whole_and_stays_as_it_was() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("a.exe");
        let ours = pair(1);
        let text = sign(&describe(APP, TARGET, b"abc"), &ours);
        let release = Release::read(&text, &hex(ours.public_key().as_ref())).unwrap();
        for wrong in ["ab", "abd", "abcd"] {
            fs::write(&path, wrong).unwrap();
            assert!(release.check(&path).is_err());
        }
        fs::write(&path, "abc").unwrap();
        let installer = release.check(&path).unwrap();
        if cfg!(windows) {
            assert!(fs::write(&path, "abd").is_err());
            assert!(fs::remove_file(&path).is_err());
        }
        drop(installer);
        fs::write(&path, "abd").unwrap();
    }

    #[test]
    fn knows_the_version_on_disk_and_clears_the_replaced_ones() {
        let folder = tempfile::tempdir().unwrap();
        assert_eq!(version_in(folder.path()), None);
        fs::write(folder.path().join(VERSION), "0.2.0\r\n").unwrap();
        assert_eq!(version_in(folder.path()), Some(Version::new(0, 2, 0)));
        for name in ["revesso.antigo1.exe", "revesso.exe"] {
            fs::write(folder.path().join(name), "x").unwrap();
        }
        clean(folder.path());
        assert!(!folder.path().join("revesso.antigo1.exe").exists());
        assert!(folder.path().join("revesso.exe").exists());
    }
}
