use super::*;
use crate::link::{Grants, Identity, Receiver as CommandReceiver};
use std::net::TcpListener;

fn pairs() -> Result<(Pair, Pair)> {
    let a = Identity::create("Desk")?;
    let b = Identity::create("Desk")?;
    let client = a.trust(b.public(), &b.public().fingerprint()?)?;
    let server = b.trust(a.public(), &a.public().fingerprint()?)?;
    Ok((client, server))
}
fn endpoints() -> Result<(TcpStream, TcpStream)> {
    let endpoint = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).map_err(|_| IO)?;
    let tx = TcpStream::connect(endpoint.local_addr().map_err(|_| IO)?).map_err(|_| IO)?;
    Ok((tx, endpoint.accept().map_err(|_| IO)?.0))
}
fn sample(mark: bool) -> Summary {
    Summary {
        rows: vec![
            Row {
                provider: "claude".into(),
                state: "approval".into(),
                label: "待办 1".into(),
                minutes: Some(10),
                project: "演示".into(),
            },
            Row {
                provider: "opencode".into(),
                state: "review".into(),
                label: "待办 2".into(),
                minutes: None,
                project: String::new(),
            },
        ],
        mark,
    }
}

struct Owner {
    stop: Switch,
    summary: Summary,
    released: u8,
    marks: Vec<usize>,
    stop_on_release: bool,
    stop_after_mark: bool,
    stale: bool,
}
impl Owner {
    fn new(mark: bool) -> Self {
        Self {
            stop: Switch::window(Duration::from_secs(15)),
            summary: sample(mark),
            released: 0,
            marks: vec![],
            stop_on_release: false,
            stop_after_mark: false,
            stale: false,
        }
    }
}
impl Publisher for Owner {
    fn release(&mut self) -> Result<Summary> {
        self.released += 1;
        if self.stop_on_release {
            self.stop.stop();
        }
        Ok(self.summary.clone())
    }
    fn mark(&mut self, slot: usize, until: Instant) -> Result<()> {
        if self.stale || until <= Instant::now() {
            return Err(OFF);
        }
        self.marks.push(slot);
        if self.stop_after_mark {
            self.stop.stop();
        }
        Ok(())
    }
}

fn exercise(
    owner: &mut Owner,
    wrong: bool,
    act: impl FnOnce(View, &Switch),
) -> Result<(Result<()>, Result<()>)> {
    let (mut client, server) = pairs()?;
    if wrong {
        client = pairs()?.0;
    }
    let (tx, rx) = endpoints()?;
    let client_gate = Switch::window(Duration::from_secs(15));
    let server_gate = owner.stop.clone();
    std::thread::scope(|s| {
        let job = s.spawn(|| {
            publish(
                synthetic(rx, false, &server_gate),
                &server,
                &server_gate,
                owner,
            )
        });
        let viewed = read_socket(tx, &client, &client_gate, |v| act(v, &client_gate));
        Ok((job.join().map_err(|_| IO)?, viewed))
    })
}

#[test]
fn roster_rejects_equivalent_aliases_without_merging_shared_projects() {
    for (a, b) in [
        ("A", "Ａ"),
        ("x（1）", "X(1)"),
        ("I", "Ⅰ"),
        ("正常", "a\u{3164}b"),
    ] {
        let mut list = sample(true);
        list.rows[0].label = a.into();
        list.rows[1].label = b.into();
        assert!(list.validate().is_err());
    }
    let mut list = sample(false);
    for row in &mut list.rows {
        row.project = "相同项目".into();
    }
    assert!(list.validate().is_ok());
    list.rows[0].project = "\u{3164}".into();
    assert!(list.validate().is_err());
}
#[test]
fn short_names_states_and_ages_are_bounded_and_ordinary_commands_have_no_slot() -> Result<()> {
    let ok = sample(true);
    ok.validate()?;
    let bytes = serde_json::to_vec(&ok).map_err(|_| BAD)?;
    assert!(serde_json::from_slice::<Summary>(&bytes).is_ok_and(|s| s == ok));
    for bad in [
        "",
        " ",
        "a  b",
        " name",
        "a/b",
        "a:b",
        "a.b",
        "<i>",
        "换\n行",
        "x\u{202e}y",
        "a\u{2066}b",
        "待办 2",
        "abcdefghijklmnopqrstuvwxyz",
    ] {
        let mut copy = ok.clone();
        copy.rows[0].label = bad.into();
        assert!(copy.validate().is_err());
    }
    let mut full = ok.clone();
    full.rows = (1..=9)
        .map(|n| Row {
            label: format!("任务 {n}"),
            ..ok.rows[0].clone()
        })
        .collect();
    assert!(full.validate().is_err());
    full.rows.pop();
    full.validate()?;
    full.rows[1].minutes = Some(43201);
    assert!(full.validate().is_err());
    full.rows[1].minutes = Some(43200);
    full.validate()?;
    full.rows[1].state = "review".into();
    assert!(full.validate().is_err());
    full.rows[1].minutes = None;
    full.validate()?;
    full.rows[1].provider = "other".into();
    assert!(full.validate().is_err());
    full.rows.clear();
    assert!(full.validate().is_err());
    let mut value = serde_json::to_value(&ok).map_err(|_| BAD)?;
    value["rows"][1]["reference"] = serde_json::json!("not-shared");
    assert!(serde_json::from_value::<Summary>(value).is_err());
    for extra in [
        r#"{"action":"open","text":"never"}"#,
        r#"{"action":"focus","slot":0}"#,
        r#"{"action":"mark","slot":0,"confirm":true}"#,
        r#"{"action":"mark","slot":256}"#,
    ] {
        assert!(serde_json::from_str::<Request>(extra).is_err());
    }
    Ok(())
}

#[test]
fn one_authenticated_view_is_not_a_command_channel() -> Result<()> {
    let mut host = Owner::new(true);
    let (shared, seen) = exercise(&mut host, false, |v, _| {
        assert!(v.summary == sample(true));
        assert!(v.until > Instant::now() && v.until <= Instant::now() + LEASE);
        assert!(v.choice.select(1).is_ok());
    })?;
    shared?;
    seen?;
    assert_eq!((host.released, host.marks), (1, vec![1]));
    Ok(())
}

#[test]
fn grant_and_deadline_cannot_be_upgraded_by_selecting_a_row() -> Result<()> {
    for scenario in ["view", "position", "stop", "expired", "stale"] {
        let mut host = Owner::new(scenario != "view");
        host.stale = scenario == "stale";
        let (shared, seen) = exercise(&mut host, false, |mut v, gate| {
            if scenario == "stop" {
                gate.stop();
            }
            if scenario == "expired" {
                v.choice.until = Instant::now();
            }
            let picked = v.choice.select(if scenario == "position" { 2 } else { 1 });
            assert_eq!(picked.is_ok(), scenario == "stale");
        })?;
        assert!(shared.is_err() && seen.is_err());
        assert_eq!(host.released, 1);
        assert!(host.marks.is_empty());
    }
    Ok(())
}

#[test]
fn wrong_identity_expired_grant_and_command_mode_reveal_nothing() -> Result<()> {
    for scenario in ["wrong", "withdraw", "timer"] {
        let mut host = Owner::new(true);
        if scenario == "timer" {
            host.stop = Switch::window(Duration::ZERO);
        }
        host.stop_on_release = scenario == "withdraw";
        let (shared, seen) = exercise(&mut host, scenario == "wrong", |_, _| {
            panic!("unexpected preview")
        })?;
        assert!(shared.is_err() && seen.is_err() && host.marks.is_empty());
        assert_eq!(host.released, u8::from(scenario == "withdraw"));
    }
    let (client, server) = pairs()?;
    let (tx, rx) = endpoints()?;
    let gate = Switch::window(Duration::from_secs(5));
    let mut ordinary = CommandReceiver::new(Grants {
        text: true,
        pages: true,
    })?;
    std::thread::scope(|s| {
        let job = s.spawn(|| {
            receive(
                synthetic(rx, false, &gate),
                &server,
                &gate,
                &mut ordinary,
                |_| panic!("command"),
            )
        });
        assert!(read_socket(tx, &client, &gate, |_| panic!("preview")).is_err());
        assert!(job.join().map_err(|_| IO)?.is_err());
        Ok(())
    })
}

#[test]
fn a_missing_reply_after_a_mark_is_reported_once_and_never_retried() -> Result<()> {
    let mut host = Owner::new(true);
    host.stop_after_mark = true;
    let (shared, seen) = exercise(&mut host, false, |v, _| assert!(v.choice.select(0).is_ok()))?;
    assert!(shared.is_err());
    assert_eq!(seen, Err(ACK_LOST));
    assert_eq!((host.released, host.marks), (1, vec![0]));
    Ok(())
}

#[test]
fn revoke_after_queue_before_worker_runs_sends_no_mark() -> Result<()> {
    let mut host = Owner::new(true);
    let (shared, viewed) = exercise(&mut host, false, |view, gate| {
        assert!(view.choice.select(0).is_ok());
        gate.stop();
    })?;
    assert!(shared.is_err() && viewed.is_err());
    assert!(host.marks.is_empty());
    Ok(())
}

#[test]
fn one_idle_pulse_never_reloads_the_summary_or_moves_the_pick() -> Result<()> {
    let mut host = Owner::new(true);
    let (shared, viewed) = exercise(&mut host, false, |view, _| {
        std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(1250));
            let _ = view.choice.select(1);
        });
    })?;
    shared?;
    viewed?;
    assert_eq!(host.released, 1);
    assert_eq!(host.marks, vec![1]);
    Ok(())
}
