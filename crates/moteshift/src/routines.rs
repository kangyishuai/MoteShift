//! Device-local, user-authored sequences. No shell, scripting language,
//! recursion, network transport, event hooks or automatic startup.
use crate::storage::{Result, Store, local_ref};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};
use url::{Host, Url};

pub(crate) const MIGRATE: &str =
    "CREATE TABLE routines(id TEXT PRIMARY KEY,rev INTEGER NOT NULL,body TEXT NOT NULL);
    PRAGMA user_version=3;";
const INVALID: &str = "请核对步骤、文字和目标";
const FAILED: &str = "无法核对本机操作，请重新打开列表";

/// A native file-picker result. No free-form arguments or environment.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Application {
    /// Actual local path, displayed again before launch.
    pub path: String,
    /// Opaque native file version. Rechecked on every launch.
    pub stamp: String,
}
/// Fixed grammar. Only the last step may transfer focus.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(
    tag = "kind",
    content = "value",
    rename_all = "snake_case",
    deny_unknown_fields
)]
pub enum Step {
    /// A short, inert note in the local progress area.
    Notice(String),
    /// Wait this many milliseconds without blocking the UI thread.
    Wait(u32),
    /// Append static text to the local draft. Never type or send.
    Draft(String),
    /// Open an internal page.
    Page(String),
    /// Request the default system browser to open an explicit HTTPS address.
    Web(String),
    /// Request an application chosen on this machine.
    App(Application),
}

/// Immutable description captured before confirmation.
#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
pub struct Program {
    /// User-assigned label.
    pub title: String,
    /// At most eight steps. No loop or nested routine.
    pub steps: Vec<Step>,
}

/// Persisted, versioned local record.
#[derive(Clone, Serialize)]
pub struct Routine {
    /// Process-independent local reference.
    pub id: String,
    /// Optimistic edit revision.
    pub revision: u64,
    /// Validated program.
    pub program: Program,
}

fn visible(text: &str, max: usize) -> bool {
    !text.trim().is_empty() && text.len()<=max && !text.chars().any(|c|
        c.is_control()||matches!(c,'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2066}'..='\u{2069}'|'\u{feff}'))
}

fn site(s: &str) -> Result<String> {
    if !visible(s, 2048)
        || !s.starts_with("https://")
        || s.chars().any(|c| c.is_whitespace() || "\\\"<>".contains(c))
    {
        return Err("请仅使用完整的 HTTPS 地址");
    }
    let url = Url::parse(s).map_err(|_| INVALID)?;
    if url.scheme() != "https"
        || url.password().is_some()
        || !url.username().is_empty()
        || url.query().is_some()
        || url.fragment().is_some()
        || url.port().is_some()
        || !matches!(url.host(),Some(Host::Domain(name)) if name.contains('.')&&!name.ends_with('.')&&!name.ends_with(".localhost"))
        || s.split('/')
            .nth(2)
            .is_none_or(|a| a.contains('@') || a.contains('%'))
    {
        return Err("只允许没有账号、查询串和片段的 HTTPS 域名链接");
    }
    if url.as_str().len() > 2048 {
        return Err(INVALID);
    }
    Ok(url.to_string())
}
impl Program {
    /// Normalize URLs before display. The serialized version must match the
    /// one shown at confirmation time. Unrecognized data never executes.
    pub fn check(&mut self) -> Result<()> {
        let size = self.steps.len();
        if !visible(&self.title, 144) || size == 0 || size > 8 {
            return Err(INVALID);
        }
        let mut delay = 0u32;
        for (i, step) in self.steps.iter_mut().enumerate() {
            if matches!(step, Step::Page(_) | Step::Web(_) | Step::App(_)) && i + 1 != size {
                return Err("切换页面、网页或应用必须放在最后一步");
            }
            match step {
                Step::Notice(label) if visible(label, 240) => {}
                Step::Wait(ms) if (200..=15000).contains(ms) => {
                    delay += *ms;
                }
                Step::Draft(text) if visible(text, 4096) => {}
                Step::Page(page)
                    if matches!(
                        page.as_str(),
                        "home" | "voice" | "windows" | "agents" | "remote" | "peer" | "settings"
                    ) => {}
                Step::Web(url) => *url = site(url)?,
                Step::App(app)
                    if visible(&app.path, 2048)
                        && visible(&app.stamp, 1024)
                        && std::path::Path::new(&app.path).is_absolute() => {}
                _ => return Err(INVALID),
            }
        }
        if delay > 30000 {
            return Err("总等待时间不能超过 30 秒");
        }
        Ok(())
    }
}

impl Store {
    /// Show all local actions. No file is opened, and none are imported.
    pub fn routines(&self) -> Result<Vec<Routine>> {
        let mut query = self
            .db
            .prepare("SELECT id,rev,body FROM routines ORDER BY rowid LIMIT 51")
            .map_err(|_| FAILED)?;
        let mut output = vec![];
        let rows = query
            .query_map([], |row| {
                Ok((
                    row.get::<_, String>(0)?,
                    row.get::<_, u64>(1)?,
                    row.get::<_, String>(2)?,
                ))
            })
            .map_err(|_| FAILED)?;
        for row in rows {
            let (id, revision, body) = row.map_err(|_| FAILED)?;
            if id.len() != 16
                || !id.bytes().all(|b| b.is_ascii_hexdigit())
                || revision == 0
                || revision > 1_000_000
                || body.len() > 65536
                || output.len() >= 50
            {
                return Err(FAILED);
            }
            let mut program: Program = serde_json::from_str(&body).map_err(|_| FAILED)?;
            program.check()?;
            output.push(Routine {
                id,
                revision,
                program,
            });
        }
        Ok(output)
    }

    /// Resolve a record at its reviewed revision.
    pub fn routine(&self, id: &str, revision: u64) -> Result<Routine> {
        self.routines()?
            .into_iter()
            .find(|r| r.id == id && r.revision == revision)
            .ok_or("操作已变化，请刷新")
    }

    /// Replace only the selected version or create a fresh record.
    pub fn save_routine(&self, existing: Option<(&str, u64)>, mut program: Program) -> Result<()> {
        program.check()?;
        let body = serde_json::to_string(&program).map_err(|_| INVALID)?;
        if body.len() > 65536 {
            return Err(INVALID);
        }
        let changes = match existing {
            Some((id, rev)) => self.db.execute(
                "UPDATE routines SET body=?1,rev=rev+1 WHERE id=?2 AND rev=?3 AND rev<1000000",
                params![body, id, rev],
            ),
            None => self.db.execute(
                "INSERT INTO routines SELECT ?1,1,?2 WHERE (SELECT count(*) FROM routines)<50",
                params![format!("{:016x}", local_ref()?), body],
            ),
        }
        .map_err(|_| FAILED)?;
        if changes != 1 {
            return Err("操作已变化或已达 50 项上限");
        }
        Ok(())
    }

    /// Remove exactly one local version; never delete the referenced app.
    pub fn forget_routine(&self, id: &str, rev: u64) -> Result<()> {
        if self
            .db
            .execute(
                "DELETE FROM routines WHERE id=?1 AND rev=?2",
                params![id, rev],
            )
            .map_err(|_| FAILED)?
            != 1
        {
            return Err(FAILED);
        }
        Ok(())
    }
}

/// Monotonic one-shot scheduler. The UI loop calls one step at a time.
/// A wait consumes its own slot. Late wakeups never sprint through a backlog.
pub struct Running {
    routine: Routine,
    position: usize,
    due: Instant,
    expires: Instant,
}
impl Running {
    /// Launch from the exact, reviewed program and an application-supplied time.
    pub fn begin(routine: Routine, now: Instant) -> Self {
        Self {
            routine,
            position: 0,
            due: now,
            expires: now + Duration::from_secs(45),
        }
    }
    /// The next bounded wakeup.
    pub fn deadline(&self) -> Instant {
        self.due.min(self.expires)
    }
    /// Display progress with no effect on execution.
    pub fn position(&self) -> usize {
        self.position
    }
    /// Local definition for identity checks, not for user input.
    pub fn source(&self) -> &Routine {
        &self.routine
    }
    /// True after the final step has been consumed.
    pub fn finished(&self) -> bool {
        self.position == self.routine.program.steps.len()
    }
    /// Extract exactly one step. Caller must recheck focus and handle errors
    /// before accepting any later step. Dropping this value cancels the rest.
    pub fn take(&mut self, now: Instant) -> Result<Option<Step>> {
        if now >= self.expires || now.saturating_duration_since(self.due) > Duration::from_secs(2) {
            return Err("操作超时，已停止剩余步骤");
        }
        if now < self.due {
            return Ok(None);
        }
        let Some(step) = self.routine.program.steps.get(self.position).cloned() else {
            return Ok(None);
        };
        self.position += 1;
        self.due = now
            + Duration::from_millis(match &step {
                Step::Wait(ms) => u64::from(*ms),
                Step::Notice(_) => 900,
                _ => 240,
            });
        Ok(Some(step))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_freeform_shell_arguments_urls_or_loops() {
        for value in [
            "file:///sample",
            "javascript:example",
            "https://a@b.example",
            "https://example.org/?x=1",
            "http://example.org",
            "https://127.0.0.1",
            "https://localhost",
            "https://a.example/\n",
            "https://a.example:9990",
        ] {
            assert!(site(value).is_err());
        }
        assert_eq!(
            site("https://example.org").as_deref(),
            Ok("https://example.org/")
        );
        for input in [
            r#"{"kind":"shell","value":"ignored"}"#,
            r#"{"kind":"notice","value":"text","args":[]}"#,
            r#"{"kind":"page","value":"home","run":true}"#,
        ] {
            assert!(serde_json::from_str::<Step>(input).is_err());
        }
        for steps in [
            vec![Step::Wait(1)],
            vec![Step::Wait(9000); 4],
            vec![Step::Notice("hello".into()); 9],
            vec![
                Step::Web("https://example.org".into()),
                Step::Draft("x".into()),
            ],
            vec![Step::Page("approve".into())],
            vec![Step::Draft("x\u{202e}".into())],
        ] {
            assert!(
                Program {
                    title: "sample".into(),
                    steps
                }
                .check()
                .is_err()
            );
        }
    }
    #[test]
    fn waits_are_monotonic_and_suspend_expires_a_run() -> Result<()> {
        let start = Instant::now();
        let routine = Routine {
            id: "test".into(),
            revision: 1,
            program: Program {
                title: "sample".into(),
                steps: vec![Step::Wait(1000), Step::Draft("x".into())],
            },
        };
        let mut run = Running::begin(routine, start);
        assert!(matches!(run.take(start)?, Some(Step::Wait(1000))));
        assert!(run.take(start + Duration::from_millis(999))?.is_none());
        assert!(run.take(start + Duration::from_secs(6)).is_err());
        assert_eq!(run.position(), 1);
        Ok(())
    }
}
