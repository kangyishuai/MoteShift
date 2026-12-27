//! Bounded synthetic exchanges. A stalled worker must fail in the active
//! phase, not after the requested duration of a long idle trial.
use super::{Exit, Notice, Worker};
use crate::idle::workspace::{self, Usage};
use moteshift::storage::Result;
use std::{
    io::{Read, Write},
    process::{Child, ChildStdin, ChildStdout},
    sync::mpsc,
    time::{Duration, Instant},
};
use tao::event_loop::EventLoopProxy;

// The live R/G handshake never exchanges measurements or opens a window again.
// Only an explicitly selected synthetic trial may reuse that private pipe.
fn measure(
    reader: &mut impl Read,
    writer: &mut impl Write,
    windows: std::ops::RangeInclusive<u8>,
    notify: impl Fn(Notice) -> Result<()>,
) -> Result<Usage> {
    let count = *windows.end();
    for n in windows {
        let active = Usage::read(reader, workspace::OPEN, n)?;
        notify(Notice::Opened(active))?;
        let closed = Usage::read(reader, workspace::CLOSED, n)?;
        if n == count {
            notify(Notice::Closed(closed, None))?;
        } else {
            let (tx, rx) = mpsc::channel();
            notify(Notice::Closed(closed, Some(tx)))?;
            rx.recv_timeout(Duration::from_secs(5))
                .map_err(|_| "未确认下一轮开窗")?;
            writer.write_all(b"N").map_err(|_| "未能重开工作区")?;
        }
    }
    Usage::read(reader, workspace::LEAVING, count)
}

enum Progress {
    Step(Notice),
    End(Result<Option<Usage>>),
}

fn collect(
    mut permit: ChildStdin,
    mut reader: ChildStdout,
    role: Worker,
    tx: &mpsc::Sender<Progress>,
) -> Result<Option<Usage>> {
    let windows = match role {
        Worker::RegularTrial(count) => Some(1..=count),
        // First two closes must retain the pending edit and the lock.
        Worker::VerifyRegular => Some(3..=4),
        Worker::SplitTrial | Worker::VerifyClose => None,
        Worker::Window(_) => return Err("不能测量交互式窗口"),
    };
    let last = windows
        .map(|rounds| {
            measure(&mut reader, &mut permit, rounds, |event| {
                tx.send(Progress::Step(event)).map_err(|_| "计量已结束")
            })
        })
        .transpose()?;
    if !matches!(reader.read(&mut [0]), Ok(0)) {
        return Err("窗口计数未正常结束");
    }
    Ok(last)
}

fn receive(
    events: &mpsc::Receiver<Progress>,
    timeout: Duration,
    notify: impl Fn(Notice) -> Result<()>,
) -> Result<Option<Usage>> {
    loop {
        match events
            .recv_timeout(timeout)
            .map_err(|_| "窗口测量没有按时完成")?
        {
            Progress::End(result) => return result,
            Progress::Step(event) => notify(event)?,
        }
    }
}

pub(super) fn finish(
    mut child: Child,
    permit: ChildStdin,
    reader: ChildStdout,
    role: Worker,
    proxy: &EventLoopProxy<Notice>,
) -> Result<Exit> {
    // This is never called for a live workspace. Even a timed-out, approved
    // user window must keep its documents and handle an owner loss itself.
    if matches!(role, Worker::Window(_)) {
        return Err("不能测量交互式窗口");
    }
    let (tx, events) = mpsc::channel();
    let run = || {
        std::thread::Builder::new()
            .name("hidden-counters".into())
            .spawn(move || {
                let final_count = collect(permit, reader, role, &tx);
                let _ = tx.send(Progress::End(final_count));
            })
            .map_err(|_| "无法检查隐藏工作区")?;
        let usage = receive(&events, Duration::from_secs(50), |event| {
            proxy.send_event(event).map_err(|_| "计量已结束")
        })?;
        let until = Instant::now() + Duration::from_secs(5);
        loop {
            if let Some(status) = child.try_wait().map_err(|_| "无法确认隐藏工作区退出")?
            {
                return Ok(Exit {
                    code: status.code(),
                    usage,
                    handled: 0,
                });
            }
            if Instant::now() >= until {
                return Err("隐藏工作区未按时退出");
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    };
    let result = run();
    if result.is_err() {
        let _ = child.kill();
        let _ = child.wait();
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_progress_or_incomplete_records_do_not_wait_for_the_idle_period() {
        let (tx, rx) = mpsc::channel();
        assert!(receive(&rx, Duration::ZERO, |_| Ok(())).is_err());
        drop(tx);
        assert!(receive(&rx, Duration::ZERO, |_| Ok(())).is_err());
        let mut bytes = &b"O\x01\x01"[..];
        assert!(measure(&mut bytes, &mut Vec::new(), 1..=1, |_| panic!("incomplete")).is_err());
    }
}
