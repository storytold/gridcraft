//! Where MCP tool calls end up: a control-channel method call.

use std::io::{self, BufRead, BufReader, Write};
use std::net::{TcpStream, ToSocketAddrs};
use std::time::Duration;

use serde_json::{Value, json};

/// Something that answers control-channel methods (`engine.execute`, `engine.commands`,
/// `document.inspect`, `sheet.read`, `ui.screenshot`, …).
pub trait Backend {
    /// Call one method. `Ok` carries the `result`, `Err` the error message.
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String>;
    /// True when a real UI is attached (`ui.screenshot` and dialogs work).
    fn has_ui(&self) -> bool;
    /// Short human description ("headless", "connected to 127.0.0.1:7979").
    fn describe(&self) -> String;
}

/// Read/write timeout on the control connection.
const IO_TIMEOUT: Duration = Duration::from_secs(30);
/// Longest reply line accepted from the app (guards against a runaway peer).
const MAX_REPLY: u64 = 256 * 1024 * 1024;

enum AttemptError {
    Unsent(io::Error),
    OutcomeUnknown(io::Error),
}

fn retry_unsent(mut attempt: impl FnMut() -> Result<String, AttemptError>) -> Result<String, AttemptError> {
    match attempt() {
        Err(AttemptError::Unsent(_)) => attempt(),
        result => result,
    }
}

fn exchange(reader: &mut impl BufRead, writer: &mut impl Write, line: &str) -> Result<String, AttemptError> {
    let bytes = line.as_bytes();
    // A single write reports whether any request bytes were accepted. A later write_all
    // error cannot tell us how much of the request already reached the app.
    let written = loop {
        match writer.write(bytes) {
            Ok(0) => return Err(AttemptError::Unsent(io::ErrorKind::WriteZero.into())),
            Ok(n) => break n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(AttemptError::Unsent(e)),
        }
    };
    writer.write_all(&bytes[written..]).map_err(AttemptError::OutcomeUnknown)?;
    writer.write_all(b"\n").map_err(AttemptError::OutcomeUnknown)?;
    writer.flush().map_err(AttemptError::OutcomeUnknown)?;

    let mut reply = String::new();
    io::Read::take(reader, MAX_REPLY).read_line(&mut reply).map_err(AttemptError::OutcomeUnknown)?;
    if !reply.ends_with('\n') {
        return Err(AttemptError::OutcomeUnknown(io::Error::new(io::ErrorKind::UnexpectedEof, "incomplete control reply")));
    }
    Ok(reply)
}

/// A running GridCraft app, reached through its loopback control port.
pub struct Remote {
    addr: String,
    token: String,
    initial_connection: Option<(BufReader<TcpStream>, TcpStream)>,
    next_id: u64,
}

impl Remote {
    /// Connect to `addr` (`127.0.0.1:7979`), failing fast when nothing is listening. The app
    /// requires a token (#777): `GRIDCRAFT_CONTROL_TOKEN`, else the file the app wrote for this port.
    pub fn connect(addr: &str) -> std::io::Result<Self> {
        let token = crate::control_auth::client_token(addr).map_err(|e| std::io::Error::new(std::io::ErrorKind::PermissionDenied, e))?;
        Self::connect_with_token(addr, token)
    }

    /// Like [`Remote::connect`] with a token the caller already has.
    pub fn connect_with_token(addr: &str, token: String) -> std::io::Result<Self> {
        let mut remote = Self { addr: addr.to_string(), token, initial_connection: None, next_id: 1 };
        remote.initial_connection = Some(remote.open_connection()?);
        Ok(remote)
    }

    pub fn addr(&self) -> &str {
        &self.addr
    }

    fn open_connection(&self) -> std::io::Result<(BufReader<TcpStream>, TcpStream)> {
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, format!("cannot resolve {}", self.addr));
        for sa in self.addr.to_socket_addrs()? {
            // The token goes over plain TCP, so only to this machine: a network peer could read it,
            // and the app's control port listens on loopback only.
            if !sa.ip().is_loopback() {
                last = std::io::Error::new(
                    std::io::ErrorKind::PermissionDenied,
                    format!("{sa} is not a loopback address: the control token is sent only to 127.0.0.1 or ::1"),
                );
                continue;
            }
            match TcpStream::connect_timeout(&sa, Duration::from_secs(2)) {
                Ok(s) => {
                    s.set_nodelay(true).ok();
                    s.set_read_timeout(Some(IO_TIMEOUT)).ok();
                    s.set_write_timeout(Some(IO_TIMEOUT)).ok();
                    let read = s.try_clone()?;
                    let mut conn = (BufReader::new(read), s);
                    Self::authenticate(&mut conn, &self.token)?;
                    return Ok(conn);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// The handshake every connection starts with: the app closes one that doesn't send the token first.
    fn authenticate(conn: &mut (BufReader<TcpStream>, TcpStream), token: &str) -> std::io::Result<()> {
        let (reader, writer) = conn;
        writer.write_all(crate::control_auth::auth_line(0, token).as_bytes())?;
        writer.write_all(b"\n")?;
        writer.flush()?;
        let mut reply = String::new();
        let n = std::io::Read::take(reader, 64 * 1024).read_line(&mut reply)?;
        let ok = n > 0 && serde_json::from_str::<Value>(reply.trim()).ok().and_then(|v| v.get("ok").and_then(Value::as_bool)) == Some(true);
        if ok {
            Ok(())
        } else {
            Err(std::io::Error::new(
                std::io::ErrorKind::PermissionDenied,
                "the app refused the control token (is GRIDCRAFT_CONTROL_TOKEN or the app's token file for this port out of date?)",
            ))
        }
    }

    fn roundtrip(&mut self, line: &str) -> Result<String, AttemptError> {
        // The server can close after replying. Use each authenticated socket for one
        // request so a later call cannot start writing to a connection that's closing.
        let (mut reader, mut writer) = match self.initial_connection.take() {
            Some(conn) => conn,
            None => self.open_connection().map_err(AttemptError::Unsent)?,
        };
        exchange(&mut reader, &mut writer, line)
    }
}

impl Backend for Remote {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        let id = self.next_id;
        self.next_id = self.next_id.wrapping_add(1);
        let line = json!({"id": id, "method": method, "params": params}).to_string();
        let reply = retry_unsent(|| self.roundtrip(&line)).map_err(|e| match e {
            AttemptError::Unsent(e) => format!("GridCraft app at {} is not reachable: {e}", self.addr),
            AttemptError::OutcomeUnknown(e) => {
                format!("GridCraft did not confirm the request: {e}. It may have been applied. Check the workbook before retrying.")
            }
        })?;
        let v: Value = serde_json::from_str(reply.trim())
            .map_err(|e| format!("Bad reply from GridCraft: {e}. The request may have been applied. Check the workbook before retrying."))?;
        if v.get("ok").and_then(Value::as_bool) == Some(true) {
            Ok(v.get("result").cloned().unwrap_or(Value::Null))
        } else {
            Err(v.get("error").and_then(Value::as_str).unwrap_or("unknown error").to_string())
        }
    }

    fn has_ui(&self) -> bool {
        true
    }

    fn describe(&self) -> String {
        format!("connected to the GridCraft app at {}", self.addr)
    }
}

#[cfg(test)]
mod tests {
    use super::{AttemptError, exchange, io, retry_unsent};
    use std::io::{BufReader, Cursor, Read, Write};

    struct LimitedWriter(usize);

    impl Write for LimitedWriter {
        fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::ErrorKind::BrokenPipe.into());
            }
            let n = self.0.min(bytes.len());
            self.0 -= n;
            Ok(n)
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    struct TimedOut;

    impl Read for TimedOut {
        fn read(&mut self, _bytes: &mut [u8]) -> io::Result<usize> {
            Err(io::ErrorKind::TimedOut.into())
        }
    }

    #[test]
    fn retries_once_after_an_unsent_request() {
        let mut attempts = 0;
        let mut request = Vec::new();
        let result = retry_unsent(|| {
            attempts += 1;
            if attempts == 1 {
                exchange(&mut Cursor::new(b""), &mut LimitedWriter(0), "request")
            } else {
                exchange(&mut Cursor::new(b"reply\n"), &mut request, "request")
            }
        });
        assert!(matches!(result, Ok(reply) if reply == "reply\n"));
        assert_eq!(request.as_slice(), b"request\n");
        assert_eq!(attempts, 2);
    }

    #[test]
    fn does_not_retry_after_a_partial_write_or_incomplete_reply() {
        for mut writer in [LimitedWriter(2), LimitedWriter("request".len()), LimitedWriter(64)] {
            let mut attempts = 0;
            let result = retry_unsent(|| {
                attempts += 1;
                exchange(&mut Cursor::new(b"incomplete reply"), &mut writer, "request")
            });
            assert!(matches!(result, Err(AttemptError::OutcomeUnknown(_))));
            assert_eq!(attempts, 1);
        }
    }

    #[test]
    fn never_writes_the_request_again_after_a_reply_timeout() {
        let mut request = Vec::new();
        let result = retry_unsent(|| exchange(&mut BufReader::new(TimedOut), &mut request, "request"));
        assert!(matches!(result, Err(AttemptError::OutcomeUnknown(e)) if e.kind() == io::ErrorKind::TimedOut));
        assert_eq!(request.as_slice(), b"request\n");
    }
}
