//! One JSON-RPC response per line. Do not acknowledge requests from the
//! server. Require a complete, quiet, successful shutdown before use.
use super::{CHANGED, INVALID, Result};
use crate::{codex::Gate, local_cli::Owner, response};
use serde_json::Value;
use std::{
    io::{self, Write},
    process::{ChildStdout, Command},
    time::{Duration, Instant},
};
use zeroize::Zeroizing;

const TIMEOUT: &str = "本机 ACP 未及时完成，已停止核对";
const MAX_INPUT: usize = 512 * 1024;
type Reader = fn(&mut ChildStdout, &mut [u8]) -> io::Result<usize>;

pub(super) struct Host<'a> {
    process: Owner,
    out: ChildStdout,
    read: Reader,
    remaining: usize,
    gate: &'a Gate,
    until: Instant,
}
impl<'a> Host<'a> {
    pub(super) fn start(mut command: Command, read: Reader, gate: &'a Gate) -> Result<Self> {
        let until = gate
            .deadline()
            .min(Instant::now() + Duration::from_secs(12));
        if !gate.valid() {
            return Err(CHANGED);
        }
        let mut process = Owner(command.spawn().map_err(|_| INVALID)?);
        let out = process.0.stdout.take().ok_or(INVALID)?;
        Ok(Self {
            process,
            out,
            read,
            remaining: MAX_INPUT,
            gate,
            until,
        })
    }
    fn active(&self) -> Result<()> {
        if !self.gate.valid() {
            return Err(CHANGED);
        }
        if Instant::now() >= self.until {
            return Err(TIMEOUT);
        }
        Ok(())
    }
    fn receive(&mut self, buf: &mut [u8]) -> Result<usize> {
        loop {
            self.active()?;
            match (self.read)(&mut self.out, buf) {
                Ok(n) if n <= self.remaining && n <= buf.len() => {
                    self.remaining -= n;
                    return Ok(n);
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(12))
                }
                _ => return Err(INVALID),
            }
        }
    }
    pub(super) fn exchange(&mut self, req: &Value) -> Result<Value> {
        self.active()?;
        if !matches!(req["method"].as_str(), Some("initialize" | "session/list")) {
            return Err(INVALID);
        }
        let mut frame = Zeroizing::new(serde_json::to_vec(req).map_err(|_| INVALID)?);
        frame.push(b'\n');
        if frame.len() > 2048 {
            return Err(INVALID);
        }
        self.active()?;
        // Always wait for a matching unpredictable response ID before
        // writing another small request on this otherwise private pipe.
        self.process
            .0
            .stdin
            .as_mut()
            .ok_or(INVALID)?
            .write_all(&frame)
            .map_err(|_| INVALID)?;
        let mut line = Zeroizing::new(Vec::new());
        let mut chunk = Zeroizing::new([0; 8192]);
        loop {
            let n = self.receive(&mut chunk[..])?;
            if n == 0 || line.len() + n > 160 * 1024 {
                return Err(INVALID);
            }
            if let Some(i) = chunk[..n].iter().position(|&b| b == b'\n') {
                if i + 1 != n {
                    return Err(INVALID);
                }
                line.extend_from_slice(&chunk[..i]);
                self.active()?;
                return response::parse(&line).ok_or(INVALID);
            }
            line.extend_from_slice(&chunk[..n]);
        }
    }
    pub(super) fn finish(mut self) -> Result<()> {
        drop(self.process.0.stdin.take());
        // Even a final unsolicited message invalidates the observation.
        if self.receive(&mut [0; 1])? != 0 {
            return Err(INVALID);
        }
        loop {
            self.active()?;
            if let Some(code) = self.process.0.try_wait().map_err(|_| INVALID)? {
                return if code.success() { Ok(()) } else { Err(INVALID) };
            }
            std::thread::sleep(Duration::from_millis(12));
        }
    }
}
