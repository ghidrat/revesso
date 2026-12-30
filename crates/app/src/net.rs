//! The few requests the IDE makes by itself: after a click, or to look for a new version. They go
//! through the `curl` that comes with the system, which already knows its certificates. A proxy has
//! to be in `HTTPS_PROXY`: curl does not read the one in the settings of Windows.

use std::fs::File;
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const MAX_SIZE: u64 = 8_000_000;

fn curl() -> PathBuf {
    // The full path keeps a `curl` planted in a project folder from running.
    match std::env::var_os("SystemRoot") {
        Some(windows) if cfg!(windows) => PathBuf::from(windows).join("System32").join("curl.exe"),
        _ => "curl".into(),
    }
}

/// Runs one request described in curl's config format, so that nothing private shows up in the
/// list of processes. The answer goes to `into`, up to `limit` bytes: older versions of curl do
/// not count one that comes without a size. Call it away from the main thread.
fn request(config: &str, limit: u64, into: &mut impl Write) -> io::Result<()> {
    let mut command = Command::new(curl());
    command
        // `-q` ignores the user's own curl settings.
        .arg("-q")
        .args(["--silent", "--show-error", "--fail", "--max-time", "20"])
        // After the usual limit, which it may change.
        .args(["--config", "-"])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    // Tests answer from this machine, without encryption.
    if !cfg!(any(test, feature = "driver")) {
        command.args(["--proto", "=https"]);
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        command.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = command.spawn()?;
    if let Some(mut input) = child.stdin.take() {
        input.write_all(config.as_bytes())?;
    }
    if let Some(answer) = child.stdout.take() {
        let copied = io::copy(&mut answer.take(limit + 1), into);
        if !copied.as_ref().is_ok_and(|size| *size <= limit) {
            let _ = child.kill();
            let _ = child.wait();
            copied?;
            return Err(io::Error::other("A resposta veio maior que o combinado."));
        }
    }
    let output = child.wait_with_output()?;
    if !output.status.success() {
        let error = String::from_utf8_lossy(&output.stderr);
        return Err(io::Error::other(error.trim().to_string()));
    }
    Ok(())
}

/// A short answer, as text.
fn text(config: &str) -> io::Result<String> {
    let mut answer = Vec::new();
    request(config, MAX_SIZE, &mut answer)?;
    String::from_utf8(answer).map_err(io::Error::other)
}

/// A value inside double quotes in curl's config format.
fn quoted(value: &str) -> String {
    let mut quoted = String::from("\"");
    for char in value.chars() {
        match char {
            '"' | '\\' => quoted.extend(['\\', char]),
            '\n' | '\r' => {}
            _ => quoted.push(char),
        }
    }
    quoted.push('"');
    quoted
}

pub fn get(url: &str, headers: &[&str]) -> io::Result<String> {
    let mut config = format!("url = {}\nuser-agent = \"revesso\"\n", quoted(url));
    for header in headers {
        config.push_str(&format!("header = {}\n", quoted(header)));
    }
    text(&config)
}

pub fn post(url: &str, fields: &[(&str, &str)]) -> io::Result<String> {
    let mut config = format!(
        "url = {}\nuser-agent = \"revesso\"\nheader = \"Accept: application/json\"\n",
        quoted(url)
    );
    for (name, value) in fields {
        config.push_str(&format!(
            "data-urlencode = {}\n",
            quoted(&format!("{name}={value}"))
        ));
    }
    text(&config)
}

/// Downloads a published file of up to `size` bytes to `path`.
pub fn download(url: &str, path: &Path, size: u64) -> io::Result<()> {
    let config = format!(
        "{}max-time = 1800\nspeed-limit = 1000\nspeed-time = 60\n",
        followed(url)
    );
    let downloaded = File::create(path).and_then(|mut file| request(&config, size, &mut file));
    if downloaded.is_err() {
        let _ = std::fs::remove_file(path);
    }
    downloaded
}

/// A short published file, as text.
pub fn published(url: &str) -> io::Result<String> {
    text(&followed(url))
}

/// GitHub sends whoever asks for a published file to another address.
fn followed(url: &str) -> String {
    let mut config = format!(
        "url = {}\nuser-agent = \"revesso\"\nlocation\nmax-redirs = 5\n",
        quoted(url)
    );
    if !cfg!(any(test, feature = "driver")) {
        config.push_str("proto-redir = \"=https\"\n");
    }
    config
}

/// What to tell the user about a request that failed.
pub fn explain(error: &io::Error) -> String {
    let text = error.to_string();
    // What curl says when there is no connection, a name cannot be found or time runs out.
    match ["curl: (6)", "curl: (7)", "curl: (28)"]
        .iter()
        .any(|code| text.contains(code))
    {
        true => "Sem conexão com o GitHub. Se a sua rede usa proxy, ele precisa estar na variável \
                 HTTPS_PROXY."
            .into(),
        false => text,
    }
}

/// `text` as part of an address.
pub fn encode(text: &str) -> String {
    let mut encoded = String::with_capacity(text.len() * 3 / 2);
    for byte in text.bytes() {
        match byte {
            b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                encoded.push(byte as char);
            }
            _ => encoded.push_str(&format!("%{byte:02X}")),
        }
    }
    encoded
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::{BufRead, BufReader};
    use std::net::TcpListener;

    /// Answers one request and returns what was asked.
    fn answer(
        status: &'static str,
        body: &'static str,
    ) -> (String, std::thread::JoinHandle<String>) {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a", server.local_addr().unwrap());
        let asked = std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut request = String::new();
            let mut length = 0;
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if let Some(value) = line.to_lowercase().strip_prefix("content-length:") {
                    length = value.trim().parse().unwrap();
                }
                request.push_str(&line);
                if line == "\r\n" {
                    break;
                }
            }
            let mut content = vec![0; length];
            reader.read_exact(&mut content).unwrap();
            request.push_str(&String::from_utf8(content).unwrap());
            let size = body.len();
            write!(
                stream,
                "HTTP/1.1 {status}\r\nContent-Length: {size}\r\nConnection: close\r\n\r\n{body}"
            )
            .unwrap();
            request
        });
        (url, asked)
    }

    #[core::prelude::v1::test]
    fn sends_forms_and_headers_and_reports_refusals() {
        let (url, asked) = answer("200 OK", "{\"ok\":1}");
        let reply = post(&url, &[("client_id", "a b&\"c\"")]).unwrap();
        assert_eq!(reply, "{\"ok\":1}");
        assert!(asked.join().unwrap().ends_with("client_id=a+b%26%22c%22"));

        let (url, asked) = answer("200 OK", "oi");
        assert_eq!(get(&url, &["Authorization: Bearer x"]).unwrap(), "oi");
        assert!(asked.join().unwrap().contains("Authorization: Bearer x"));

        let (url, _) = answer("404 Not Found", "nada");
        assert!(get(&url, &[]).unwrap_err().to_string().contains("404"));
    }

    #[core::prelude::v1::test]
    fn downloads_a_file_through_a_redirect_and_no_more_than_agreed() {
        let folder = tempfile::tempdir().unwrap();
        let folder = folder.path().join("ação 日本");
        std::fs::create_dir(&folder).unwrap();
        let serve = |size: u64| {
            let (last, _) = answer("200 OK", "conteúdo");
            let server = TcpListener::bind("127.0.0.1:0").unwrap();
            let first = format!("http://{}/a", server.local_addr().unwrap());
            std::thread::spawn(move || {
                let (mut stream, _) = server.accept().unwrap();
                let _ = stream.read(&mut [0; 4096]);
                write!(
                    stream,
                    "HTTP/1.1 302 Found\r\nLocation: {last}\r\nContent-Length: 0\r\n\r\n"
                )
                .unwrap();
            });
            download(&first, &folder.join("a b.exe"), size)
        };
        serve(9).unwrap();
        assert_eq!(
            std::fs::read_to_string(folder.join("a b.exe")).unwrap(),
            "conteúdo"
        );
        assert!(serve(8).is_err());
        assert!(!folder.join("a b.exe").exists());
    }

    #[core::prelude::v1::test]
    fn an_answer_without_a_size_still_has_a_limit() {
        let server = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/a", server.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = server.accept().unwrap();
            let _ = stream.read(&mut [0; 4096]);
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n");
            // It never ends by itself.
            while stream.write_all(&[b'x'; 1 << 16]).is_ok() {}
        });
        let mut answer = Vec::new();
        let config = format!("url = {}\n", quoted(&url));
        assert!(request(&config, 100_000, &mut answer).is_err());
        assert_eq!(answer.len(), 100_001);
    }

    #[core::prelude::v1::test]
    fn encodes_text_for_an_address() {
        assert_eq!(encode("a/ç\n~"), "a%2F%C3%A7%0A~");
    }
}
