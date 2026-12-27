//! Optional local measurement in an isolated, hidden application. No tray,
//! input registration, microphone, assistant or LAN action is enabled here.
//! Count our own hosts only. External web helpers are outside the sample.
pub(crate) mod workspace;
use crate::session::native;
use moteshift::storage::Result;
use serde_json::json;
use std::time::{Duration, Instant};

pub(crate) const OPENINGS: u8 = 30;
const CHECKPOINTS: [u64; 7] = [5, 30, 60, 600, 3600, 28800, 86400];
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Wait,
    Open,
    Done,
}
// Record only complete control cycles 2..=30 and the one extra cycle.
// The first launch includes one-off initialization. No event history,
// working directory, computer name or user input is recorded.
#[derive(Default)]
struct Reopens {
    started: Option<u64>,
    intervals: Vec<[u64; 2]>,
}
impl Reopens {
    fn begin(&mut self, closed: u8, micros: u64) -> Result<()> {
        if closed == 0
            || closed > OPENINGS
            || self.started.is_some()
            || self.intervals.len() + 1 != usize::from(closed)
            || self.intervals.last().is_some_and(|p| p[1] >= micros)
        {
            return Err("重复或缺少开窗测量");
        }
        self.started = Some(micros);
        Ok(())
    }
    fn finish(&mut self, micros: u64) -> Result<()> {
        let start = self.started.take().ok_or("缺少本次打开时刻")?;
        if start >= micros {
            return Err("开窗计时异常");
        }
        self.intervals.push([start, micros]);
        Ok(())
    }
}

pub struct Trial {
    began: Instant,
    until: u64,
    closed: u8,
    last_close: Option<Instant>,
    next: Option<Instant>,
    reopens: Option<Reopens>,
    workspace: Option<workspace::Accounting>,
}
impl Trial {
    pub fn new(mut args: impl Iterator<Item = String>) -> Result<Self> {
        let seconds = args.next();
        let reopens = match args.next().as_deref() {
            None => None,
            Some("--reopen") if args.next().is_none() => Some(Reopens::default()),
            _ => return Err("静置秒数之后仅支持 --reopen"),
        };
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
            reopens,
            workspace: None,
        })
    }
    pub fn include_workspace(&mut self) {
        self.workspace = Some(workspace::Accounting::default());
    }
    pub fn observe(&mut self, data: workspace::Usage) -> Result<()> {
        self.workspace
            .as_mut()
            .ok_or("本轮未登记窗口")?
            .observe(data)
    }
    pub fn exited(&mut self, last: workspace::Usage) -> Result<()> {
        self.workspace
            .as_mut()
            .ok_or("本轮未登记窗口")?
            .exited(last)
    }
    pub fn closed_count(&self) -> u8 {
        self.closed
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
        if let Some(account) = &self.workspace {
            account.combine(stage, self.closed, &mut result)?;
        }
        result["host_only"] = json!(true);
        result["stage"] = json!(stage);
        result["views_closed"] = json!(self.closed);
        result["elapsed_ms"] = json!(self.began.elapsed().as_millis() as u64);
        result["idle_ms"] = json!(self.last_close.map(|t| t.elapsed().as_millis() as u64));
        println!("{result}");
        Ok(())
    }
    fn micros(&self, now: Instant) -> Result<u64> {
        now.checked_duration_since(self.began)
            .and_then(|d| d.as_micros().try_into().ok())
            .ok_or("本机计时异常")
    }
    fn opening(&mut self, now: Instant) -> Result<Step> {
        let at = self.micros(now)?;
        if let Some(trace) = self.reopens.as_mut() {
            trace.begin(self.closed, at)?;
        }
        self.next = None;
        self.last_close = None;
        Ok(Step::Open)
    }
    pub fn close(&mut self, now: Instant) -> Result<()> {
        if self.next.is_some()
            || self.closed > OPENINGS
            || (self.closed == OPENINGS && self.reopens.is_none())
        {
            return Err("本轮窗口已经结束");
        }
        let at = self.micros(now)?;
        if self.closed != 0
            && let Some(trace) = self.reopens.as_mut()
        {
            trace.finish(at)?;
        }
        self.closed += 1;
        self.last_close = Some(now);
        if self.closed > OPENINGS {
            let trace = self.reopens.as_ref().ok_or("未请求额外测量")?;
            if trace.intervals.len() != usize::from(OPENINGS) {
                return Err("缺少开窗测量");
            }
            self.sample("closed")?;
            self.next = Some(now);
            return Ok(());
        }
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
            return self.opening(now);
        }
        if self.closed > OPENINGS {
            // Publish completion only once the second workspace really
            // exited. A partial stdout from a failed exit cannot pass.
            let trace = self.reopens.as_ref().ok_or("缺少重开时钟")?;
            if self.workspace.as_ref().is_some_and(|v| !v.finished()) {
                return Err("未确认重开后的工作区退出");
            }
            println!(
                "{}",
                json!({"stage":"reopened","views_closed":self.closed,
                "host_only":true,"intervals_us":trace.intervals})
            );
            self.next = None;
            return Ok(Step::Done);
        }
        let closed = self.last_close.ok_or("测量状态缺失")?;
        let seconds = now.saturating_duration_since(closed).as_secs();
        self.sample("idle")?;
        if seconds >= self.until {
            if self.reopens.is_some() {
                // Exclude the final idle measurement itself from this cycle.
                return self.opening(Instant::now());
            }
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
    fn reopen_is_explicit_and_requires_one_complete_extra_cycle() -> Result<()> {
        for bad in [
            vec!["--reopen"],
            vec!["5", "other"],
            vec!["10", "--reopen", "again"],
        ] {
            assert!(Trial::new(bad.into_iter().map(str::to_owned)).is_err());
        }
        let mut plain = Trial::new(std::iter::once("60".into()))?;
        assert!(plain.reopens.is_none());
        plain.closed = OPENINGS;
        assert!(plain.close(Instant::now()).is_err());
        let mut opted = Trial::new(["60", "--reopen"].into_iter().map(str::to_owned))?;
        let trace = opted.reopens.as_mut().ok_or("fixture")?;
        assert!(
            trace.finish(1).is_err() && trace.begin(0, 1).is_err() && trace.begin(2, 1).is_err()
        );
        for n in 1..=OPENINGS {
            let at = u64::from(n) * 500_000;
            trace.begin(n, at)?;
            assert!(trace.begin(n, at + 1).is_err());
            trace.finish(at + 120_000)?;
            assert!(trace.finish(at + 120_001).is_err());
        }
        assert_eq!(trace.intervals.len(), 30);
        assert!(trace.begin(OPENINGS + 1, 16_000_000).is_err());
        let mut reversed = Reopens::default();
        reversed.begin(1, 12)?;
        assert!(reversed.finish(11).is_err());
        Ok(())
    }

    #[test]
    fn time_limits_and_steps() -> Result<()> {
        for bad in ["-1", "100000", "4", ""] {
            assert!(Trial::new(std::iter::once(bad.into())).is_err());
        }
        let mut t = Trial::new(std::iter::empty())?;
        let now = Instant::now();
        t.next = Some(now);
        assert_eq!(t.advance(now)?, Step::Open);
        assert_eq!(t.advance(now)?, Step::Wait);
        Ok(())
    }
}
