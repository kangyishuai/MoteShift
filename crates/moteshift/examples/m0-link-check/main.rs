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
#[derive(Clone, Copy, PartialEq, Eq)]
enum ReturnPath {
    Fixed,
    Temporary,
    Client,
}
impl ReturnPath {
    fn opens_receiver(self, side: Side) -> bool {
        !(self == Self::Client && side == Side::Join)
    }
}
impl Side {
    fn other(self) -> Self {
        match self {
            Self::Host => Self::Join,
            Self::Join => Self::Host,
        }
    }
    fn name(self, path: ReturnPath) -> &'static str {
        match (self, path) {
            (Self::Host, ReturnPath::Client) => "MoteShift A host",
            (Self::Join, ReturnPath::Client) => "MoteShift B client",
            (Self::Host, ReturnPath::Fixed) => "MoteShift A",
            (Self::Join, ReturnPath::Fixed) => "MoteShift B",
            (Self::Host, ReturnPath::Temporary) => "MoteShift A temporary return",
            (Self::Join, ReturnPath::Temporary) => "MoteShift B temporary return",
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

fn mode(args: &[String]) -> Result<Option<(Side, ReturnPath)>> {
    let (role, path) = match args {
        [flag] if flag == "--preflight" => return Ok(None),
        [role] => (role, ReturnPath::Fixed),
        [role, flag] if flag == "--temporary-return" => (role, ReturnPath::Temporary),
        [role, flag] if flag == "--client-receive" => (role, ReturnPath::Client),
        _ => return Err("请在双方确认后分别以 --host、--join 启动"),
    };
    match role.as_str() {
        "--host" => Ok(Some((Side::Host, path))),
        "--join" => Ok(Some((Side::Join, path))),
        _ => Err("需经双方明确同意并在两个普通权限终端分别选择 --host 和 --join"),
    }
}

fn keypad_mode(args: &[String]) -> Result<bool> {
    if !args.iter().any(|arg| arg == "--keypad") {
        return Ok(false);
    }
    if !matches!(args,[role,temp,keypad] if role=="--join" && matches!(temp.as_str(),"--temporary-return"|"--client-receive") && keypad=="--keypad")
    {
        return Err("点击输入仅用于 Windows 端指定模式的双机核对");
    }
    Ok(true)
}

fn operator_entry(
    gate: &Switch,
    keypad: bool,
    number: u8,
    cards: Option<(&str, &str)>,
) -> Result<String> {
    if !keypad {
        return prompt(gate);
    }
    gate.check()?;
    let mut request = serde_json::json!({"type":"linkEntry","number":number,
        "remaining":gate.expires().saturating_duration_since(Instant::now()).as_millis(),"card":cards.is_some()});
    if let Some((a, b)) = cards {
        request["a"] = display_card(a)?.into();
        request["b"] = display_card(b)?.into();
    }
    let result = moteshift_platform::call(&request.to_string())?;
    gate.check()?;
    let value = serde_json::from_str::<serde_json::Value>(&result).map_err(|_| STOP)?;
    let entry = value["entry"].as_str().ok_or(STOP)?;
    if value != serde_json::json!({"entry":entry}) || entry.len() > 4 {
        return Err(STOP);
    }
    Ok(entry.to_string())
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

fn display_card(value: &str) -> Result<String> {
    if value.len() != 64 || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(WRONG);
    }
    Ok((0..64)
        .step_by(8)
        .map(|offset| &value[offset..offset + 8])
        .collect::<Vec<_>>()
        .join(" "))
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

// Count only completed steps. Never include a prompt response, a port,
// a card or a provider's error string in the numeric observation.
#[derive(Default)]
struct Progress(std::cell::Cell<u8>);
impl Progress {
    fn advance(&self) {
        self.0.set(self.0.get() + 1);
    }
    fn stopped(&self, elapsed: Duration) -> String {
        format!("0,{},{}", self.0.get(), elapsed.as_millis())
    }
}
fn pair(trial: &Trial<'_>, keypad: bool) -> Result<Pair> {
    let gate = &trial.gate;
    let identity = Identity::create(trial.side.name(trial.path))?;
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
    if candidate.card().name() != trial.side.other().name(trial.path) {
        return Err(WRONG);
    }
    let mine = card.fingerprint()?;
    let other = candidate.card().fingerprint()?;
    let (a, b) = if trial.side == Side::Host {
        (&mine, &other)
    } else {
        (&other, &mine)
    };
    trial.progress.advance();
    eprintln!("请当面对照两屏的完整两行，有任何不同请按 Ctrl+C 停止。");
    eprintln!("A  {}\nB  {}", display_card(a)?, display_card(b)?);
    match trial.side {
        Side::Host => eprintln!("两行都一致，才在本机输入 B 行最后 4 位并回车。"),
        Side::Join => eprintln!("两行都一致且 A 显示已就绪，才在本机输入 A 行最后 4 位并回车。"),
    }
    let entered = operator_entry(gate, keypad, trial.local.octets()[3], Some((a, b)))?;
    if !approved(trial.side, a, b, &entered) {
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
    let mut args: Vec<_> = std::env::args().skip(1).collect();
    let keypad = keypad_mode(&args)?;
    if keypad {
        if !cfg!(windows) {
            return Err("请在 Windows 普通桌面使用点击输入");
        }
        args.pop();
    }
    let selected = mode(&args)?;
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
    let Some((side, path)) = selected else {
        eprintln!("已核对终端权限与网卡。未开启监听或发送。");
        return Ok(());
    };
    let progress = Progress::default();
    let result = check(side, path, local, gate, started, &progress, keypad);
    if result.is_err() {
        println!("{}", progress.stopped(started.elapsed()));
    }
    result
}

fn check(
    side: Side,
    path: ReturnPath,
    local: Ipv4Addr,
    gate: Switch,
    started: Instant,
    progress: &Progress,
    keypad: bool,
) -> Result<()> {
    eprintln!("{} · 仅一次双向合成测试，170 秒后停止。", side.name(path));
    match path {
        ReturnPath::Temporary => eprintln!("A 固定接收。B 核对后仅申请本次两个临时端口。"),
        ReturnPath::Fixed => eprintln!("两端均使用固定接收端口。"),
        ReturnPath::Client => eprintln!("B 仅主动连接 A。每个方向单独核对文字与标记，B 不监听。"),
    }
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
    let remote = partner(
        local,
        &operator_entry(&gate, keypad, local.octets()[3], None)?,
    )?;
    link::validate_route(local, remote)?;
    progress.advance();
    let trial = Trial {
        local,
        remote,
        side,
        gate,
        path,
        progress,
    };
    let pair = pair(&trial, keypad)?;
    progress.advance();
    let data = trial.both(&pair);
    trial.gate.stop();
    drop(pair);
    let (counts, received) = data?;
    if progress.0.get() != if path.opens_receiver(side) { 11 } else { 9 } {
        return Err(STOP);
    }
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
        assert!(mode(&[]).is_err());
        assert!(mode(&["--host".into(), "extra".into()]).is_err());
        assert!(mode(&["--preflight".into(), "--temporary-return".into()]).is_err());
        assert!(mode(&["--join".into()])? == Some((Side::Join, ReturnPath::Fixed)));
        assert!(
            mode(&["--host".into(), "--temporary-return".into()])?
                == Some((Side::Host, ReturnPath::Temporary))
        );
        for side in [Side::Host, Side::Join] {
            assert_ne!(
                side.name(ReturnPath::Temporary),
                side.name(ReturnPath::Fixed)
            );
            assert_ne!(
                side.name(ReturnPath::Temporary),
                side.other().name(ReturnPath::Temporary)
            );
        }
        let local = Ipv4Addr::new(10, 4, 9, 7);
        for n in ["", "7", "0", "255", "17.", "017", "+17", "256", " 17"] {
            assert!(partner(local, n).is_err());
        }
        assert!(partner(Ipv4Addr::LOCALHOST, "17").is_err());
        assert_eq!(partner(local, "17")?, Ipv4Addr::new(10, 4, 9, 17));
        Ok(())
    }
    #[test]
    fn keypad_is_only_for_reviewed_join_and_obeys_the_original_expiry() -> Result<()> {
        assert!(!keypad_mode(&["--join".into()])?);
        assert!(keypad_mode(&[
            "--join".into(),
            "--temporary-return".into(),
            "--keypad".into()
        ])?);
        for args in [
            vec![
                "--host".into(),
                "--temporary-return".into(),
                "--keypad".into(),
            ],
            vec!["--join".into(), "--keypad".into()],
            vec!["--keypad".into(), "--join".into()],
        ] {
            assert!(keypad_mode(&args).is_err());
        }
        let gate = Switch::window(Duration::ZERO);
        assert!(operator_entry(&gate, true, 2, None).is_err());
        assert!(operator_entry(&gate, true, 2, Some(("one", "two"))).is_err());
        Ok(())
    }
    #[test]
    fn the_client_does_not_open_a_receiver_or_mix_up_the_other_modes() -> Result<()> {
        let args = ["--join".into(), "--client-receive".into()];
        assert!(mode(&args)? == Some((Side::Join, ReturnPath::Client)));
        assert!(keypad_mode(&[
            args[0].clone(),
            args[1].clone(),
            "--keypad".into()
        ])?);
        assert!(
            mode(&[
                args[0].clone(),
                args[1].clone(),
                "--temporary-return".into()
            ])
            .is_err()
        );
        assert!(!ReturnPath::Client.opens_receiver(Side::Join));
        assert!(ReturnPath::Client.opens_receiver(Side::Host));
        for other in [ReturnPath::Fixed, ReturnPath::Temporary] {
            assert!(other.opens_receiver(Side::Join));
            for side in [Side::Host, Side::Join] {
                assert_ne!(side.name(ReturnPath::Client), side.name(other));
            }
        }
        Ok(())
    }
    #[test]
    fn failures_only_include_completed_count_and_elapsed_time() {
        let progress = Progress::default();
        for n in 0..=11 {
            assert_eq!(
                progress.stopped(Duration::from_millis(42)),
                format!("0,{n},42")
            );
            progress.advance();
        }
    }
    #[test]
    fn both_complete_cards_and_explicit_other_suffix_are_required() {
        let a = "A".repeat(64);
        let b = "B".repeat(64);
        let grouped = display_card(&a);
        assert!(grouped.is_ok_and(|s| s.split(' ').count() == 8 && s.replace(' ', "") == a));
        assert!(display_card(&a[..63]).is_err());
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
