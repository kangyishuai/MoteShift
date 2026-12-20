use super::super::tests::fixture;
use super::*;
use moteshift::config::Term;
use std::{
    io::{Read, Write},
    net::TcpListener,
};

fn dictionary(s: &mut Session) -> Result<()> {
    let mut entries = (0..500)
        .map(|n| Term {
            source: format!("word-{n:03}"),
            replacement: format!("replacement-{n}"),
        })
        .collect::<Vec<_>>();
    entries[3].source = "禁止,逗号".into();
    entries[8].source = "隐藏\u{202e}标记".into();
    entries[170].source = "轻遥".into();
    s.preferences.dictionaries.insert("默认".into(), entries);
    s.preferences.dictionaries.insert(
        "other".into(),
        vec![Term {
            source: "other-secret".into(),
            replacement: String::new(),
        }],
    );
    s.revision = s.store.save(s.revision, &s.preferences)?;
    Ok(())
}
fn action(m: &Media, s: &Session) -> Value {
    json!({"type":"voice_start","service":"local-asr","revision":s.revision,"destination":m.state()["destination"]["tag"]})
}
fn reviewed(m: &mut Media, s: &Session, indices: Value) -> Result<Value> {
    let mut r = action(m, s);
    let proof = m.prepare_words(s, &json!({"project":"默认","indices":indices,"take":r}))?;
    r["confirmed"] = json!(true);
    r["terms"] = json!(true);
    r["wordReview"] = proof;
    Ok(r)
}

#[test]
fn subsets_choose_exact_sources_in_project_order_and_never_an_implicit_prefix() -> Result<()> {
    fixture(|m, s| {
        dictionary(s)?;
        let service = selected(s, "asr")?;
        let pool = [0, 1, 4, 6, 20, 101, 170, 231, 499];
        for subset in 1..512 {
            let ids = pool
                .iter()
                .enumerate()
                .filter(|(i, _)| subset & (1 << i) != 0)
                .map(|(_, v)| *v)
                .collect::<Vec<usize>>();
            let expected = ids
                .iter()
                .map(|i| s.preferences.dictionaries["默认"][*i].source.clone())
                .collect::<Vec<_>>();
            assert_eq!(words(s, &service, &json!(ids))?, expected);
        }
        for bad in [
            json!([]),
            json!([0, 0]),
            json!([5, 2]),
            json!([3]),
            json!([8]),
            json!([500]),
            json!(["1"]),
            json!([-1]),
            json!((0..101).collect::<Vec<_>>()),
        ] {
            assert!(reviewed(m, s, bad).is_err());
        }
        let mut direct = action(m, s);
        direct["terms"] = json!(true);
        assert!(m.audio_target(s, &direct).is_err());
        direct["terms"] = json!(false);
        assert!(m.audio_target(s, &direct)?.1.is_empty());
        let take = reviewed(m, s, json!([1, 170, 499]))?;
        assert_eq!(
            take["wordReview"]["review"]["words"],
            json!(["word-001", "轻遥", "word-499"])
        );
        assert!(!take.to_string().contains("replacement"));
        assert_eq!(
            m.audio_target(s, &take)?.1,
            ["word-001", "轻遥", "word-499"]
        );
        assert!(m.audio_target(s, &take).is_err());
        Ok(())
    })
}
#[test]
fn byte_budget_includes_encoded_commas() -> Result<()> {
    fixture(|_, s| {
        let mut terms = (0..67)
            .map(|n| Term {
                source: format!("{n:03}{}", "x".repeat(117)),
                replacement: "".into(),
            })
            .collect::<Vec<_>>();
        terms.push(Term {
            source: "词".repeat(28) + "X",
            replacement: "".into(),
        });
        s.preferences.dictionaries.insert("默认".into(), terms);
        let service = selected(s, "asr")?;
        let ids = json!((0..68).collect::<Vec<_>>());
        assert_eq!(words(s, &service, &ids)?.join(",").len(), 8192);
        s.preferences.dictionaries.get_mut("默认").ok_or(STALE)?[67]
            .source
            .push('Y');
        assert!(words(s, &service, &ids).is_err());
        Ok(())
    })
}
#[test]
fn confirmation_expires_after_changes_and_old_drops_do_not_affect_a_new_take() -> Result<()> {
    fixture(|m, s| {
        dictionary(s)?;
        let before = s.preferences.clone();
        for name in [
            "terms",
            "project",
            "service",
            "wrong-job",
            "attempt",
            "endpoint",
            "destination",
            "wrong-source",
            "order",
            "scope",
            "stopped",
            "expired",
            "private",
            "old-view",
            "unconfirmed",
            "device",
            "action",
            "edit",
        ] {
            m.entered = m.gate.epoch();
            let old = reviewed(m, s, json!([0]))?;
            let mut r = reviewed(m, s, json!([1, 499]))?;
            let original = r.clone();
            let old_drop = json!({"type":"hotwords_drop","token":old["wordReview"]["token"]});
            m.gate.incoming(&old_drop);
            m.drop_words(&old_drop);
            assert!(m.audio_target(s, &old).is_err() && m.word_review.is_some());
            match name {
                "terms" => r["wordReview"]["review"]["words"][0] = json!("new"),
                "project" => s.preferences.dictionary = "other".into(),
                "service" => r["service"] = json!("other"),
                "wrong-job" => r["job"] = json!("new"),
                "attempt" => r["attempt"] = json!(2),
                "endpoint" => r["input"] = json!("other"),
                "destination" => r["destination"] = json!("unknown"),
                "wrong-source" => {
                    s.preferences.dictionaries.get_mut("默认").ok_or(STALE)?[1].source =
                        "other".into()
                }
                "order" => r["wordReview"]["review"]["indices"] = json!([499, 1]),
                "scope" => s.preferences.services[0].url = "http://127.0.0.1:20000/v2".into(),
                "stopped" => m
                    .gate
                    .incoming(&json!({"type":"hotwords_drop","token":r["wordReview"]["token"]})),
                "expired" => m.word_review.as_mut().ok_or(STALE)?.until = Instant::now(),
                "private" => s.sensitive = true,
                "old-view" => s.view += 1,
                "unconfirmed" => r["confirmed"] = json!(false),
                "device" => m.gate.remote_change(),
                "action" => r["type"] = json!("voice_retry"),
                "edit" => r["wordReview"]["review"]["bytes"] = json!(8),
                _ => return Err(STALE),
            }
            assert!(m.audio_target(s, &r).is_err(), "{name}");
            s.sensitive = false;
            s.preferences = before.clone();
            assert!(m.audio_target(s, &original).is_err());
        }
        let old = reviewed(m, s, json!([2]))?;
        let mut plain = action(m, s);
        plain["terms"] = json!(false);
        assert!(m.audio_target(s, &plain)?.1.is_empty() && m.audio_target(s, &old).is_err());
        assert!(m.workers.is_empty());
        Ok(())
    })
}

#[test]
fn a_loopback_recognizer_observes_only_the_approved_wire_value() -> Result<()> {
    for key in ["hotwords", "prompt"] {
        fixture(|m, s| {
            let tcp = TcpListener::bind(("127.0.0.1", 0)).map_err(|_| STALE)?;
            tcp.set_nonblocking(true).map_err(|_| STALE)?;
            s.preferences.services[0].url =
                format!("http://{}/recognize", tcp.local_addr().map_err(|_| STALE)?);
            s.preferences.services[0].mapping = Some(Fields {
                hints: key.into(),
                ..Fields::standard("asr")
            });
            dictionary(s)?;
            let r = reviewed(m, s, json!([170, 499]))?;
            let (service, selected) = m.audio_target(s, &r)?;
            let worker = std::thread::spawn(move || -> Option<String> {
                let start = Instant::now();
                let mut conn = loop {
                    if let Ok((stream, _)) = tcp.accept() {
                        break stream;
                    }
                    if start.elapsed() > Duration::from_secs(6) {
                        return None;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                };
                conn.set_nonblocking(false).ok()?;
                conn.set_read_timeout(Some(Duration::from_secs(4))).ok()?;
                let mut packet = Vec::new();
                let mut buf = [0; 2048];
                while packet.len() <= 32768 {
                    let n = conn.read(&mut buf).ok()?;
                    if n == 0 {
                        return None;
                    }
                    packet.extend_from_slice(&buf[..n]);
                    if packet.ends_with(b"--\r\n") && packet.windows(4).any(|v| v == b"RIFF") {
                        break;
                    }
                }
                let reply = r#"{"text":"ok"}"#;
                write!(conn,"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",reply.len(),reply).ok()?;
                Some(String::from_utf8_lossy(&packet).into_owned())
            });
            let cancel = Cancel::default();
            let actual = Transfer {
                service: &service,
                allowed: Boundary::Local,
                cancel: &cancel,
                key: None,
            }
            .transcribe(&[0; 32], &selected);
            let packet = worker.join().map_err(|_| STALE)?.ok_or(STALE)?;
            assert_eq!(actual?, "ok");
            assert!(packet.contains(&format!("name=\"{key}\"\r\n\r\n轻遥,word-499\r\n")));
            for unapproved in [
                "replacement",
                "other-secret",
                "word-000",
                "word-498",
                "默认",
            ] {
                assert!(!packet.contains(unapproved));
            }
            Ok(())
        })?;
    }
    Ok(())
}
