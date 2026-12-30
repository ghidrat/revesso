//! Messages on a byte stream: a small header, then JSON.

use std::io::{self, BufRead, Read, Write};

/// A server that claims more than this is broken, and would take the memory of the whole PC.
const MAX_MESSAGE: usize = 256 * 1024 * 1024;

/// Reads one message. `None` when the stream ends between messages.
pub fn read(from: &mut impl BufRead) -> io::Result<Option<Vec<u8>>> {
    let invalid = |message: &str| io::Error::new(io::ErrorKind::InvalidData, message);
    let mut length = None;
    let mut line = Vec::new();
    loop {
        line.clear();
        // A header is a few dozen bytes. Anything longer is not one.
        let count = from.by_ref().take(4096).read_until(b'\n', &mut line)?;
        if count == 0 {
            return match length {
                None => Ok(None),
                Some(_) => Err(io::ErrorKind::UnexpectedEof.into()),
            };
        }
        // Some programs also print other things here, so a strange line is only skipped.
        let header = String::from_utf8_lossy(&line);
        let header = header.trim_end();
        if header.is_empty() {
            match length {
                Some(_) => break,
                None => continue,
            }
        }
        if let Some((name, value)) = header.split_once(':')
            && name.eq_ignore_ascii_case("content-length")
        {
            let value: usize = value
                .trim()
                .parse()
                .map_err(|_| invalid("tamanho ilegível"))?;
            if value > MAX_MESSAGE {
                return Err(invalid("mensagem grande demais"));
            }
            length = Some(value);
        }
    }
    let mut body = vec![0; length.unwrap_or_default()];
    from.read_exact(&mut body)?;
    Ok(Some(body))
}

pub fn write(to: &mut impl Write, body: &[u8]) -> io::Result<()> {
    write!(to, "Content-Length: {}\r\n\r\n", body.len())?;
    to.write_all(body)?;
    to.flush()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn messages_survive_the_trip_in_order() {
        let mut stream = Vec::new();
        for body in ["{\"a\":\"olá\"}", "", "{}"] {
            write(&mut stream, body.as_bytes()).unwrap();
        }
        let mut stream = stream.as_slice();
        assert_eq!(
            read(&mut stream).unwrap().unwrap(),
            "{\"a\":\"olá\"}".as_bytes()
        );
        assert_eq!(read(&mut stream).unwrap().unwrap(), b"");
        assert_eq!(read(&mut stream).unwrap().unwrap(), b"{}");
        assert!(read(&mut stream).unwrap().is_none());
    }

    #[test]
    fn accepts_other_headers_and_refuses_nonsense() {
        let mut stream = "olá\n\ncontent-type: x\r\nCONTENT-LENGTH: 2\r\n\r\n{}".as_bytes();
        assert_eq!(read(&mut stream).unwrap().unwrap(), b"{}");
        assert!(read(&mut "Content-Length: 99999999999\r\n\r\n".as_bytes()).is_err());
        assert!(read(&mut "Content-Length: x\r\n\r\n".as_bytes()).is_err());
        assert!(read(&mut "Content-Length: 5\r\n\r\n{}".as_bytes()).is_err());
    }
}
