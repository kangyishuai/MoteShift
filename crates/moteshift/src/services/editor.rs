//! Bounded, one-use handoff to a cooperating editor on this computer.
//! No shell, file writes, clipboard reads, DNS, reconnect or retry.
use super::Cancel;
use crate::storage::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use std::{
    io::{self, Read, Write},
    net::{Ipv4Addr, SocketAddr, TcpStream},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const INVALID: &str = "请从原编辑器重新获取本机接收码";
const LOST: &str = "没有核对到原编辑器，未交付文字";
const STOP: &str = "本次编辑器授权已结束";
const MAX_TEXT: usize = 16384;
const WAIT: Duration = Duration::from_millis(5);

/// Received metadata for one still-live editing location. Never a path.
#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Location {
    /// Local document basename.
    pub name: String,
    /// One-based line number.
    pub line: u32,
    /// One-based UTF-16 position on that line.
    pub column: u32,
    /// Editor revision, including edits that were subsequently undone.
    pub version: u32,
}

/// The most the sender knows. A receipt never means the file was edited.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// The editor accepted this one preview for manual review.
    Staged,
    /// No body was given to the socket.
    NotSent,
    /// Some bytes may already have left the sender. Never resubmit.
    Unknown,
}

/// Volatile address and two opaque, independently generated values.
pub struct Ticket {
    port: u16,
    request: Zeroizing<String>,
    response: Zeroizing<String>,
}

fn opaque(s: &str) -> bool {
    s.len() == 32
        && s.bytes()
            .all(|v| v.is_ascii_hexdigit() && !v.is_ascii_uppercase())
}

fn number(s: &str) -> Result<u32> {
    let n = s.parse::<u32>().map_err(|_| INVALID)?;
    if n == 0 || s != n.to_string() {
        return Err(INVALID);
    }
    Ok(n)
}

/// Inspect the code locally. It must have an explicit unprivileged port.
/// The host is never taken from the UI or from the editor.
pub fn ticket(code: &str) -> Result<Ticket> {
    if code.len() > 80 || !code.is_ascii() {
        return Err(INVALID);
    }
    let fields: Vec<_> = code.split('-').collect();
    let ["MS1", port, request, response] = fields.as_slice() else {
        return Err(INVALID);
    };
    let port = u16::try_from(number(port)?).map_err(|_| INVALID)?;
    if port < 1024 || !opaque(request) || !opaque(response) || request == response {
        return Err(INVALID);
    }
    Ok(Ticket {
        port,
        request: Zeroizing::new((*request).to_owned()),
        response: Zeroizing::new((*response).to_owned()),
    })
}

/// Text remains plain data. Reject controls that could disguise its contents.
pub fn validate_text(value: &str) -> Result<()> {
    if value.trim().is_empty() || value.len() > MAX_TEXT || value.chars().any(|c|
        (c.is_control() && !matches!(c,'\r'|'\n'|'\t')) ||
        matches!(c, '\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'|'\u{fffd}')) {
        return Err("请选择不含隐藏控制符的普通文字，最多 16 KiB");
    }
    Ok(())
}

struct Channel {
    socket: TcpStream,
    permit: Cancel,
    until: Instant,
}
impl Channel {
    fn check(&self) -> Result<()> {
        if self.permit.stopped() || Instant::now() >= self.until {
            return Err(STOP);
        }
        Ok(())
    }
    fn send(&mut self, mut bytes: &[u8], touched: &mut bool) -> Result<()> {
        while !bytes.is_empty() {
            let result = {
                let _one = self.permit.admit().ok_or(STOP)?;
                self.check()?;
                self.socket.write(bytes)
            };
            match result {
                Ok(0) => return Err(LOST),
                Ok(written) => {
                    *touched = true;
                    bytes = &bytes[written..];
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(WAIT),
                Err(_) => return Err(LOST),
            }
        }
        self.check()
    }
    fn line(&mut self, max: usize) -> Result<Zeroizing<String>> {
        let mut data = Zeroizing::new(String::new());
        let mut block = Zeroizing::new([0u8; 512]);
        loop {
            self.check()?;
            match self.socket.read(block.as_mut_slice()) {
                Ok(0) => return Err(LOST),
                Ok(n) => {
                    if data.len() + n > max {
                        return Err(LOST);
                    }
                    for (index, &byte) in block[..n].iter().enumerate() {
                        if byte == b'\n' && index + 1 == n {
                            self.check()?;
                            return Ok(data);
                        }
                        if !(32..=126).contains(&byte) {
                            return Err(LOST);
                        }
                        data.push(byte as char);
                    }
                }
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(WAIT),
                Err(_) => return Err(LOST),
            }
        }
    }

    fn quiet(&self) -> Result<()> {
        self.check()?;
        // A peer sending an acknowledgement before the text cannot be
        // trusted. Never move a confirmation to a replacement socket.
        match self.socket.peek(&mut [0; 1]) {
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => Ok(()),
            _ => Err(LOST),
        }
    }
}

/// Holds a single checked, connected socket. Dropping it discards the right
/// to deliver. The UI never receives this object or either code component.
pub struct Connected {
    channel: Channel,
    exchange: Zeroizing<String>,
    location: Location,
}
impl Ticket {
    /// Run on a worker after the user's consent to inspect the local editor.
    /// Never accepts or reads draft text.
    pub fn connect(self, permit: &Cancel, until: Instant) -> Result<Connected> {
        let start = Instant::now();
        if permit.stopped() || start >= until {
            return Err(STOP);
        }
        let addr = SocketAddr::from((Ipv4Addr::LOCALHOST, self.port));
        let socket =
            TcpStream::connect_timeout(&addr, Duration::from_millis(1500)).map_err(|_| LOST)?;
        if socket.peer_addr().ok() != Some(addr) {
            return Err(LOST);
        }
        socket.set_nonblocking(true).map_err(|_| LOST)?;
        socket.set_nodelay(true).map_err(|_| LOST)?;
        let mut channel = Channel {
            socket,
            permit: permit.clone(),
            until: until.min(start + Duration::from_secs(4)),
        };
        if channel.line(48)?.as_str() != "MOTESHIFT-EDITOR/1" {
            return Err(LOST);
        }
        channel.quiet()?;
        let request = Zeroizing::new(format!("LOOK {}\n", self.request.as_str()));
        channel.send(request.as_bytes(), &mut false)?;
        let line = channel.line(512)?;
        let parts: Vec<_> = line.split(' ').collect();
        let [
            "HERE",
            proof,
            exchange,
            remaining,
            version,
            row,
            column,
            name,
        ] = parts.as_slice()
        else {
            return Err(LOST);
        };
        if *proof != self.response.as_str()
            || !opaque(exchange)
            || proof == exchange
            || *exchange == self.request.as_str()
        {
            return Err(LOST);
        }
        let available = number(remaining)?;
        if available > 120000 {
            return Err(LOST);
        }
        let bytes = STANDARD.decode(name).map_err(|_| LOST)?;
        if bytes.len() > 160 || STANDARD.encode(&bytes) != *name {
            return Err(LOST);
        }
        let name = String::from_utf8(bytes).map_err(|_| LOST)?;
        validate_text(&name)?;
        let lower = name.to_lowercase();
        if name.trim() != name
            || name.starts_with('.')
            || name.contains(['/', '\\', '\r', '\n', '\t'])
            || ![".txt", ".md", ".markdown"]
                .iter()
                .any(|ext| lower.ends_with(ext))
        {
            return Err(LOST);
        }
        let location = Location {
            name,
            line: number(row)?,
            column: number(column)?,
            version: number(version)?,
        };
        channel.quiet()?;
        // Charge the handshake against the receiver's remaining time.
        channel.until = until.min(start + Duration::from_millis(u64::from(available)));
        channel.check()?;
        Ok(Connected {
            channel,
            exchange: Zeroizing::new((*exchange).to_owned()),
            location,
        })
    }
}

impl Connected {
    /// Metadata only. Require a new explicit approval before delivery.
    pub fn location(&self) -> &Location {
        &self.location
    }
    /// The earlier of the sender's and receiver's cutoff.
    pub fn deadline(&self) -> Instant {
        self.channel.until
    }
    /// Check continued ownership while the user is reading the preview.
    pub fn waiting(&self) -> Result<()> {
        self.channel.quiet()
    }

    /// Consume once for the same immutable location. No additional write
    /// is authorized after revocation. Do not interpret the text as code.
    pub fn stage(mut self, target: &Location, text: &str) -> Outcome {
        if target != &self.location || validate_text(text).is_err() || self.waiting().is_err() {
            return Outcome::NotSent;
        }
        let mut message = Zeroizing::new(format!("OFFER {} ", self.exchange.as_str()));
        STANDARD.encode_string(text.as_bytes(), &mut message);
        message.push('\n');
        let mut touched = false;
        self.channel.until = self
            .channel
            .until
            .min(Instant::now() + Duration::from_secs(4));
        if self.channel.send(message.as_bytes(), &mut touched).is_err() {
            return if touched {
                Outcome::Unknown
            } else {
                Outcome::NotSent
            };
        }
        match self.channel.line(48) {
            Ok(ack) if ack.strip_prefix("STAGED ") == Some(self.exchange.as_str()) => {
                Outcome::Staged
            }
            _ => Outcome::Unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        io::{BufRead, BufReader},
        net::TcpListener,
    };

    fn simulate(mode: &'static str) -> Result<()> {
        let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| LOST)?;
        listener.set_nonblocking(true).map_err(|_| LOST)?;
        let port = listener.local_addr().map_err(|_| LOST)?.port();
        let code = format!("MS1-{port}-{}-{}", "1".repeat(32), "2".repeat(32));
        let server = std::thread::spawn(move || -> Result<(usize, bool)> {
            let deadline = Instant::now() + Duration::from_secs(5);
            let socket = loop {
                if let Ok((peer, _)) = listener.accept() {
                    break peer;
                }
                if Instant::now() >= deadline {
                    return Err(LOST);
                }
                std::thread::sleep(WAIT);
            };
            socket.set_nonblocking(false).map_err(|_| LOST)?;
            socket
                .set_read_timeout(Some(Duration::from_secs(3)))
                .map_err(|_| LOST)?;
            socket
                .set_write_timeout(Some(Duration::from_secs(3)))
                .map_err(|_| LOST)?;
            let mut rx = BufReader::new(socket);
            let mut text = String::new();
            if mode == "foreign" {
                rx.get_mut().write_all(b"OTHER\n").map_err(|_| LOST)?;
            } else {
                rx.get_mut()
                    .write_all(b"MOTESHIFT-EDITOR/1\n")
                    .map_err(|_| LOST)?;
                rx.read_line(&mut text).map_err(|_| LOST)?;
                assert_eq!(text, format!("LOOK {}\n", "1".repeat(32)));
                let proof = if mode == "bad-proof" {
                    "4".repeat(32)
                } else {
                    "2".repeat(32)
                };
                let exchange = "3".repeat(32);
                let age = if mode == "expired" { "0" } else { "5000" };
                let name = if mode == "path" {
                    "../foreign.md"
                } else {
                    "simple.txt"
                };
                let extra = if mode == "early" {
                    format!("STAGED {exchange}\n")
                } else {
                    String::new()
                };
                write!(
                    rx.get_mut(),
                    "HERE {proof} {exchange} {age} 8 12 3 {}\n{extra}",
                    STANDARD.encode(name)
                )
                .map_err(|_| LOST)?;
            }
            text.clear();
            match rx.read_line(&mut text) {
                Ok(_) => {}
                Err(e) if e.kind() == io::ErrorKind::ConnectionReset => {}
                Err(_) => return Err(LOST),
            }
            let size = text.len();
            if size != 0 {
                assert_eq!(
                    text,
                    format!("OFFER {} {}\n", "3".repeat(32), STANDARD.encode("手动核对"))
                );
                if mode == "wrong-ack" {
                    writeln!(rx.get_mut(), "STAGED {}", "4".repeat(32)).map_err(|_| LOST)?;
                }
            }
            drop(rx);
            let extra = listener.accept().is_ok();
            Ok((size, extra))
        });
        let permit = Cancel::default();
        let ready = ticket(&code)?.connect(&permit, Instant::now() + Duration::from_secs(8));
        let outcome = match ready {
            Err(_) => Outcome::NotSent,
            Ok(connection) => {
                let mut at = connection.location().clone();
                if mode == "moved" {
                    at.column += 1;
                }
                if mode == "cancel" {
                    permit.stop();
                }
                if mode == "early" {
                    let until = Instant::now() + Duration::from_secs(1);
                    while connection.waiting().is_ok() && Instant::now() < until {
                        std::thread::sleep(WAIT);
                    }
                }
                connection.stage(&at, "手动核对")
            }
        };
        let (bytes, extra) = server.join().map_err(|_| LOST)??;
        if matches!(mode, "drop" | "wrong-ack") {
            assert_eq!(outcome, Outcome::Unknown);
            assert!(bytes > 0);
        } else {
            assert_eq!(outcome, Outcome::NotSent);
            assert_eq!(bytes, 0, "{mode}");
        }
        assert!(!extra);
        Ok(())
    }
    #[test]
    fn foreign_early_stale_wrong_or_cancelled_destinations_receive_no_body() -> Result<()> {
        for mode in [
            "foreign",
            "bad-proof",
            "expired",
            "path",
            "early",
            "moved",
            "cancel",
        ] {
            simulate(mode)?;
        }
        Ok(())
    }
    #[test]
    fn loss_after_the_body_or_an_unrelated_ack_is_unknown() -> Result<()> {
        for mode in ["drop", "wrong-ack"] {
            simulate(mode)?;
        }
        Ok(())
    }
    #[test]
    fn no_address_injection_and_no_disguised_body() {
        let suffix = format!("-{}-{}", "a".repeat(32), "b".repeat(32));
        for port in [
            "0",
            "80",
            "1023",
            "65536",
            "+4001",
            "04001",
            "host:4001",
            "4001/",
            " 4001",
        ] {
            assert!(ticket(&format!("MS1-{port}{suffix}")).is_err());
        }
        assert!(ticket(&format!("MS1-4001{suffix}")).is_ok());
        for value in [" ", "abc\u{200b}", "\0", "\u{202e}stale", "a\u{fffd}b"] {
            assert!(validate_text(value).is_err());
        }
        assert!(validate_text(&"a".repeat(MAX_TEXT)).is_ok());
        assert!(validate_text(&"a".repeat(MAX_TEXT + 1)).is_err());
    }
}
