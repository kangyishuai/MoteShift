//! Optional attended, one-shot two-host check. See docs/verification/link-check.md.
//! Display public cards only on the operator terminal. Only counts and timings
//! use stdout. This example never opens the real application or its store.
mod exercise;
mod markers;

use exercise::Trial;
use markers::BLOCKS;
use moteshift::{
    link::{self, Command, Identity, Listener, Pair, Switch},
    storage::Result,
};
use std::{
    io::{self, BufRead, IsTerminal, Read},
    net::Ipv4Addr,
    sync::mpsc,
    time::{Duration, Instant},
};
const STOP: &str = "没有获得本轮确认，不会自动重试";
const WRONG: &str = "请重新核对两台电脑与所选网络";
const LIMIT: Duration = Duration::from_secs(170);

#[derive(Clone, Copy, PartialEq, Eq)]
enum Side {
    Host = 1,
    Join = 2,
}
impl Side {
    fn other(self) -> Self {
        match self {
            Self::Host => Self::Join,
            Self::Join => Self::Host,
        }
    }
    fn name(self) -> &'static str {
        match self {
            Self::Host => "MoteShift A",
            Self::Join => "MoteShift B",
        }
    }
    fn draft(self) -> Command {
        Command::Draft {
            text: match self {
                Self::Host => "合成草稿 A\r\n仅用于收件计数",
                Self::Join => "合成草稿 B\n仅用于收件计数",
            }
            .into(),
        }
    }
}

fn mode(mut args: impl Iterator<Item = String>) -> Result<Side> {
    match (args.next().as_deref(), args.next()) {
        (Some("--host"), None) => Ok(Side::Host),
        (Some("--join"), None) => Ok(Side::Join),
        _ => Err("需经双方明确同意并在两个普通权限终端分别选择 --host 和 --join"),
    }
}

fn prompt(gate: &Switch) -> Result<String> {
    gate.check()?;
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::Builder::new()
        .spawn(move || {
            let mut answer = String::new();
            if io::stdin().lock().take(16).read_line(&mut answer).is_ok() && answer.ends_with('\n')
            {
                let _ = tx.send(answer.trim_end_matches(['\r', '\n']).to_owned());
            }
        })
        .map_err(|_| STOP)?;
    let answer = rx
        .recv_timeout(gate.expires().saturating_duration_since(Instant::now()))
        .map_err(|_| STOP)?;
    gate.check()?;
    Ok(answer)
}

// One preselected direct /24 private network. No discovery or guessing.
fn partner(local: Ipv4Addr, entry: &str) -> Result<Ipv4Addr> {
    let octet = entry.parse::<u8>().map_err(|_| WRONG)?;
    let [a, b, c, d] = local.octets();
    if !link::private(local)
        || matches!(d, 0 | 255)
        || matches!(octet, 0 | 255)
        || d == octet
        || entry != octet.to_string()
    {
        return Err(WRONG);
    }
    Ok(Ipv4Addr::new(a, b, c, octet))
}

fn address() -> Result<Ipv4Addr> {
    let local = std::env::var("MOTESHIFT_CHECK_IPV4")
        .map_err(|_| WRONG)?
        .parse::<Ipv4Addr>()
        .map_err(|_| WRONG)?;
    if !link::private(local)
        || matches!(local.octets()[3], 0 | 255)
        || !if_addrs::get_if_addrs()
            .map_err(|_| WRONG)?
            .iter()
            .any(|i| match &i.addr {
                if_addrs::IfAddr::V4(v) => {
                    v.ip == local && v.netmask.octets() == [255, 255, 255, 0]
                }
                if_addrs::IfAddr::V6(_) => false,
            })
    {
        return Err(WRONG);
    }
    Ok(local)
}

fn approved(side: Side, a: &str, b: &str, input: &str) -> bool {
    if ![a, b]
        .iter()
        .all(|f| f.len() == 64 && f.bytes().all(|c| c.is_ascii_hexdigit()))
        || a.eq_ignore_ascii_case(b)
    {
        return false;
    }
    let other = if side == Side::Host { b } else { a };
    input.eq_ignore_ascii_case(&other[60..])
}

fn pair(trial: &Trial) -> Result<Pair> {
    let gate = &trial.gate;
    let identity = Identity::create(trial.side.name())?;
    let card = identity.public();
    let candidate = match trial.side {
        Side::Host => {
            let listener = Listener::pairing(trial.local, gate)?;
            eprintln!("A 等待连接。现在可以在 B 输入 A 的号码。");
            let incoming = trial.next(&listener)?;
            drop(listener);
            let (peer, offer) = link::answer(incoming, &card, gate)?;
            if peer != trial.remote {
                return Err(WRONG);
            }
            offer
        }
        Side::Join => link::exchange(trial.local, trial.remote, &card, gate)?,
    };
    if candidate.card().name() != trial.side.other().name() {
        return Err(WRONG);
    }
    let mine = card.fingerprint()?;
    let other = candidate.card().fingerprint()?;
    let (a, b) = if trial.side == Side::Host {
        (&mine, &other)
    } else {
        (&other, &mine)
    };
    eprintln!("请当面对照两屏的完整两行，有任何不同请按 Ctrl+C 停止。");
    eprintln!("A  {a}\nB  {b}");
    match trial.side {
        Side::Host => eprintln!("两行都一致，才在本机输入 B 行最后 4 位并回车。"),
        Side::Join => eprintln!("两行都一致且 A 显示已就绪，才在本机输入 A 行最后 4 位并回车。"),
    }
    if !approved(trial.side, a, b, &prompt(gate)?) {
        return Err(STOP);
    }
    candidate.approve(&identity, gate, &other)
}

#[cfg(any(target_os = "macos", target_os = "windows"))]
fn ordinary_host() -> bool {
    moteshift_platform::listen(|_| {})
        && moteshift_platform::call(r#"{"type":"ordinaryCheckHost"}"#)
            .ok()
            .and_then(|s| serde_json::from_str::<serde_json::Value>(&s).ok())
            .is_some_and(|data| data == serde_json::json!({"ordinary":true}))
}
#[cfg(not(any(target_os = "macos", target_os = "windows")))]
fn ordinary_host() -> bool {
    false
}

fn run() -> Result<()> {
    let args: Vec<_> = std::env::args().skip(1).collect();
    let side = if args == ["--preflight"] {
        None
    } else {
        Some(mode(args.into_iter())?)
    };
    if std::env::var_os("CI").is_some()
        || !io::stdin().is_terminal()
        || !io::stderr().is_terminal()
        || !ordinary_host()
    {
        return Err("请使用 Mac 或 Windows 的普通权限交互终端");
    }
    let started = Instant::now();
    let gate = Switch::window(LIMIT);
    let local = address()?;
    let Some(side) = side else {
        eprintln!("已核对终端权限与网卡。未开启监听或发送。");
        return Ok(());
    };
    eprintln!("{} · 仅一次双向合成测试，170 秒后停止。", side.name());
    eprintln!("如出现权限或防火墙提示，停止操作，不更改系统设置。");
    eprintln!("每边一份假草稿、{BLOCKS} 包合成标记。无采集、播放或真实草稿。");
    eprintln!(
        "本机号码  {}  （所选内网地址的最后一段）",
        local.octets()[3]
    );
    match side {
        Side::Host => eprintln!("先在本机输入 B 屏的号码并回车。"),
        Side::Join => eprintln!("等 A 屏显示等待连接，再输入 A 屏的号码并回车。"),
    }
    let remote = partner(local, &prompt(&gate)?)?;
    link::validate_route(local, remote)?;
    let trial = Trial {
        local,
        remote,
        side,
        gate,
    };
    let pair = pair(&trial)?;
    let data = trial.both(&pair);
    trial.gate.stop();
    drop(pair);
    let (counts, received) = data?;
    eprintln!("本端核对完成。还需比对两边的计数和回执。");
    println!(
        "{},{},{},{},{},{},{},{},{},{},{},{},{}",
        counts.confirmed,
        received.drafts,
        counts.duplicate_refused,
        counts.sent,
        counts.acknowledged,
        received.verified,
        received.tails,
        received.drains,
        counts.text_ms,
        counts.audio_ms,
        counts.ack95_ms,
        counts.ack_max_ms,
        started.elapsed().as_millis()
    );
    Ok(())
}

fn main() -> std::process::ExitCode {
    match run() {
        Ok(()) => std::process::ExitCode::SUCCESS,
        Err(reason) => {
            eprintln!("已停止。{reason}");
            std::process::ExitCode::FAILURE
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn no_default_or_implicit_peer() -> Result<()> {
        assert!(mode(std::iter::empty()).is_err());
        assert!(mode(["--host".to_owned(), "extra".to_owned()].into_iter()).is_err());
        let local = Ipv4Addr::new(10, 4, 9, 7);
        for n in ["", "7", "0", "255", "17.", "017", "+17", "256", " 17"] {
            assert!(partner(local, n).is_err());
        }
        assert!(partner(Ipv4Addr::LOCALHOST, "17").is_err());
        assert_eq!(partner(local, "17")?, Ipv4Addr::new(10, 4, 9, 17));
        Ok(())
    }
    #[test]
    fn both_complete_cards_and_explicit_other_suffix_are_required() {
        let a = "A".repeat(64);
        let b = "B".repeat(64);
        assert!(approved(Side::Host, &a, &b, "bbbb"));
        assert!(approved(Side::Join, &a, &b, "AAAA"));
        for (first, second, answer) in [
            (&a[..63], b.as_str(), "BBBB"),
            (&a, &a, "AAAA"),
            (&a, &b, "AAAA"),
            (&a, &b, ""),
        ] {
            assert!(!approved(Side::Host, first, second, answer));
        }
        assert_ne!(Side::Host.draft(), Side::Join.draft());
    }
}
