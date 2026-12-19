//! Optional local measurement in an isolated, hidden application. No tray,
//! input registration, microphone, assistant or LAN action is enabled here.
//! Host process only. Browser helper processes must be measured separately.
use crate::session::native;
use moteshift::storage::Result;
use serde_json::json;
use std::time::{Duration, Instant};

const OPENINGS: u8 = 30;
const CHECKPOINTS: [u64; 7] = [5, 30, 60, 600, 3600, 28800, 86400];
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    Open,
    Done,
}
pub struct Trial {
    began: Instant,
    until: u64,
    closed: u8,
    last_close: Option<Instant>,
    next: Option<Instant>,
}
impl Trial {
    pub fn new(seconds: Option<String>) -> Result<Self> {
        let until = seconds
            .as_deref()
            .unwrap_or("60")
            .parse::<u64>()
            .ok()
            .filter(|s| (5..=86400).contains(s))
            .ok_or("关窗测量请指定 5 到 86400 秒")?;
        Ok(Self {
            began: Instant::now(),
            until,
            closed: 0,
            last_close: None,
            next: None,
        })
    }
    pub fn deadline(&self) -> Instant {
        self.began + Duration::from_secs(self.until + 1200)
    }
    pub fn next(&self) -> Option<Instant> {
        self.next
    }
    pub fn sample(&self, stage: &str) -> Result<()> {
        let mut result = native(json!({"type":"measureHost"}))?;
        if !["cpu_us", "resident_bytes", "private_bytes"]
            .iter()
            .all(|k| result[k].as_u64().is_some())
        {
            return Err("无法测量本进程");
        }
        result["host_only"] = json!(true);
        result["stage"] = json!(stage);
        result["views_closed"] = json!(self.closed);
        result["elapsed_ms"] = json!(self.began.elapsed().as_millis() as u64);
        result["idle_ms"] = json!(self.last_close.map(|t| t.elapsed().as_millis() as u64));
        println!("{result}");
        Ok(())
    }
    pub fn close(&mut self, now: Instant) -> Result<()> {
        self.closed += 1;
        self.last_close = Some(now);
        self.next = Some(if self.closed < OPENINGS {
            now + Duration::from_millis(350)
        } else {
            now + Duration::from_secs(self.until.min(CHECKPOINTS[0]))
        });
        self.sample("closed")
    }
    pub fn advance(&mut self, now: Instant) -> Result<Step> {
        if self.next.is_none_or(|next| next > now) {
            return Ok(Step::Wait);
        }
        if self.closed < OPENINGS {
            self.next = None;
            self.last_close = None;
            return Ok(Step::Open);
        }
        let closed = self.last_close.ok_or("测量状态缺失")?;
        let seconds = now.saturating_duration_since(closed).as_secs();
        self.sample("idle")?;
        if seconds >= self.until {
            self.next = None;
            return Ok(Step::Done);
        }
        let tick = CHECKPOINTS
            .into_iter()
            .find(|v| *v > seconds)
            .unwrap_or(self.until)
            .min(self.until);
        self.next = Some(closed + Duration::from_secs(tick));
        Ok(Step::Wait)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn time_limits_and_steps() -> Result<()> {
        for bad in ["-1", "100000", "4", ""] {
            assert!(Trial::new(Some(bad.into())).is_err());
        }
        let mut t = Trial::new(None)?;
        let now = Instant::now();
        t.next = Some(now);
        assert_eq!(t.advance(now)?, Step::Open);
        assert_eq!(t.advance(now)?, Step::Wait);
        Ok(())
    }
}
