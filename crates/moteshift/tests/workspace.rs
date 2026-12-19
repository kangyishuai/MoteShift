//! Real SQLite transactions and process restart. All files are temporary.
use moteshift::config::{Boundary, Preferences, Prompt};
use moteshift::storage::{Store, local_ref};
use moteshift_core::agent::{Conversation, Evidence, Intent, Operation};
use std::path::PathBuf;
use std::process::Command;

type Test = Result<(), Box<dyn std::error::Error>>;
const TARGET: Conversation = Conversation {
    device: 7,
    host: 2,
    session: 17,
};
struct Directory(PathBuf);
impl Directory {
    fn new() -> Result<Self, &'static str> {
        Ok(Self(std::env::temp_dir().join(format!(
            "mote-test-{}-{}",
            std::process::id(),
            local_ref()?
        ))))
    }
}
impl Drop for Directory {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

#[test]
fn persist_then_exit() -> Test {
    let Some(dir) = std::env::var_os("MOTESHIFT_FAKE_RECEIPT_DIRECTORY") else {
        return Ok(());
    };
    let mut store = Store::open(&PathBuf::from(dir))?;
    store.reserve(TARGET, false, Intent::Start, &[Intent::Start])?;
    // No destructors, no receipt, and no user data in the simulated request.
    std::process::exit(41);
}

#[test]
fn after_process_loss_only_the_original_session_is_frozen() -> Test {
    let dir = Directory::new()?;
    let output = Command::new(std::env::current_exe()?)
        .arg("--exact")
        .arg("persist_then_exit")
        .env("MOTESHIFT_FAKE_RECEIPT_DIRECTORY", &dir.0)
        .output()?;
    assert_eq!(output.status.code(), Some(41));
    let mut store = Store::open(&dir.0)?;
    assert!(store.journal()?.blocked(TARGET));
    let (rev, mut settings) = store.settings()?;
    settings.theme = "dark".into();
    let r = store.save(rev, &settings)?;
    store.rollback(r)?;
    assert!(
        store
            .reserve(TARGET, false, Intent::Start, &[Intent::Start])
            .is_err()
    );
    let other = Conversation {
        device: 3,
        ..TARGET
    };
    let op = store.reserve(other, false, Intent::Start, &[Intent::Start])?;
    assert!(store.reconcile(op, Evidence::Terminal)?);
    let first = Operation {
        target: TARGET,
        serial: 1,
    };
    assert!(store.reconcile(first, Evidence::Queued)?);
    drop(store);
    let mut store = Store::open(&dir.0)?;
    assert!(!store.reconcile(first, Evidence::NotReceived)?);
    assert!(!store.reconcile(first, Evidence::Unknown)?);
    assert!(store.journal()?.blocked(TARGET));
    assert!(store.reconcile(first, Evidence::Terminal)?);
    assert_eq!(store.journal()?.blocked_count(), 0);
    Ok(())
}

#[test]
fn competing_writers_cannot_both_reserve_or_overwrite_configuration() -> Test {
    let dir = Directory::new()?;
    let mut first = Store::open(&dir.0)?;
    let mut second = Store::open(&dir.0)?;
    let (rev, mut original) = first.settings()?;
    original.theme = "light".into();
    first.save(rev, &original)?;
    assert!(second.save(rev, &Preferences::default()).is_err());
    let a =
        std::thread::spawn(move || first.reserve(TARGET, false, Intent::Start, &[Intent::Start]));
    let b = second.reserve(TARGET, false, Intent::Start, &[Intent::Start]);
    assert_ne!(a.join().map_err(|_| "worker")?.is_ok(), b.is_ok());
    assert_eq!(second.journal()?.blocked_count(), 1);
    Ok(())
}

#[test]
fn corrupt_or_deleted_database_is_not_recreated_as_empty() -> Test {
    let dir = Directory::new()?;
    drop(Store::open(&dir.0)?);
    let file = dir.0.join("state.sqlite3");
    std::fs::write(&file, b"broken")?;
    assert!(Store::open(&dir.0).is_err());
    assert_eq!(std::fs::read(&file)?, b"broken");
    std::fs::remove_file(&file)?;
    assert!(Store::open(&dir.0).is_err());
    Ok(())
}

#[test]
fn history_needs_consent_expires_and_clears_on_policy_change() -> Test {
    let dir = Directory::new()?;
    let mut db = Store::open(&dir.0)?;
    assert!(!db.remember(1, "not retained", false, 1)?);
    let (revision, mut prefs) = db.settings()?;
    prefs.history_minutes = 1;
    let next = db.save(revision, &prefs)?;
    assert!(!db.remember(next, "private", true, 2)?);
    assert!(db.remember(next, "ok", false, 3)?);
    assert_eq!(db.history(62)?.len(), 1);
    assert!(db.history(63)?.is_empty());
    db.remember(next, "other", false, 70)?;
    prefs.history_minutes = 0;
    db.save(next, &prefs)?;
    assert!(db.history(71)?.is_empty());
    Ok(())
}

#[test]
fn portable_settings_cannot_enable_transmission_or_restore_machine_data() -> Test {
    let mut prefs = Preferences::default();
    let original = prefs.clone();
    prefs.boundary = Boundary::Cloud;
    prefs.prompts.push(Prompt {
        name: "Sample".into(),
        text: "Draft".into(),
    });
    prefs.private_apps.push("hidden".into());
    prefs
        .bindings
        .insert("global:ok".into(), "run-anything".into());
    let backup = prefs.backup()?;
    assert!(!backup.contains("127.0.0.1"));
    assert!(!backup.contains("hidden"));
    let restored = original.restore(&backup)?;
    assert_eq!(restored.boundary, Boundary::Local);
    assert_eq!(restored.prompts, prefs.prompts);
    assert!(restored.bindings.is_empty());
    for text in [
        r#"{"schema":1,"schema":2}"#,
        r#"{"schema":1,"secret":"demo"}"#,
        "{}",
        "[]",
    ] {
        assert!(original.restore(text).is_err());
    }
    Ok(())
}

#[test]
fn service_validation_precedes_every_transfer() {
    let mut service = Preferences::default().services.remove(0);
    assert!(service.endpoint(Boundary::Local).is_ok());
    for address in [
        "http://192.168.1.2",
        "https://example.org",
        "http://localhost:1001",
        "http://127.0.0.1/?key=not-a-key",
        "file:///tmp/sample",
        "https://127.0.0.1#anchor",
    ] {
        service.url = address.into();
        assert!(service.endpoint(Boundary::Local).is_err());
    }
    service.url = "https://example.org/v1".into();
    service.boundary = Boundary::Cloud;
    assert!(service.endpoint(Boundary::Lan).is_err());
    assert!(service.endpoint(Boundary::Cloud).is_ok());
}
#[test]
fn corruption_and_outdated_permissions_do_not_enable_persistence() -> Test {
    let dir = Directory::new()?;
    let mut a = Store::open(&dir.0)?;
    let mut b = Store::open(&dir.0)?;
    let (rev, mut prefs) = a.settings()?;
    prefs.history_minutes = 1;
    let active = a.save(rev, &prefs)?;
    prefs.history_minutes = 0;
    let off = b.save(active, &prefs)?;
    prefs.history_minutes = 1;
    b.save(off, &prefs)?;
    assert!(!a.remember(active, "revoked", false, 1)?);
    assert!(a.history(2)?.is_empty());
    let raw = rusqlite::Connection::open(dir.0.join("state.sqlite3"))?;
    raw.execute("UPDATE config SET data='{}'", [])?;
    assert!(a.history(3).is_err());
    assert!(
        b.reserve(TARGET, false, Intent::Start, &[Intent::Start])
            .is_err()
    );
    assert!(Store::open(&dir.0).is_err());
    Ok(())
}

#[test]
fn portable_config_roundtrips_a_full_dictionary_without_native_paths() -> Test {
    use moteshift::config::Term;
    let mut prefs = Preferences::default();
    for i in 0..10 {
        prefs.dictionaries.insert(
            format!("group{i}"),
            (0..500)
                .map(|n| Term {
                    source: format!("word{n}"),
                    replacement: String::new(),
                })
                .collect(),
        );
    }
    prefs
        .bindings
        .insert("/private/sample:ok".into(), "voice".into());
    prefs
        .bindings
        .insert("global:home".into(), "/private/other".into());
    prefs.validate()?;
    let data = prefs.backup()?;
    assert!(!data.contains("/private"));
    assert_eq!(prefs.restore(&data)?, prefs);
    assert!(Preferences::default().restore(&data)?.bindings.is_empty());
    Ok(())
}
#[test]
fn emergency_overrides_are_inert_in_every_layer() -> Test {
    for gesture in ["tap", "double", "hold"] {
        let key = format!("global:emergency:{gesture}");
        let mut p = Preferences::default();
        p.bindings.insert(key.clone(), "voice".into());
        assert!(p.validate().is_err());
        let restored = Preferences::default().restore(&serde_json::to_string(&p)?)?;
        assert!(!restored.bindings.contains_key(&key));
    }
    Ok(())
}

#[test]
fn platform_overrides_and_named_layers_round_trip_while_app_rules_stay_local() -> Test {
    let mut p = Preferences::default();
    for (k, v) in [
        ("global:ok:tap", "confirm"),
        ("windows:up:hold", "nextLayer"),
        ("mac:up:hold", "off"),
        ("layer-voice:left:tap", "voice"),
        ("app-synthetic:left:tap", "agents"),
    ] {
        p.bindings.insert(k.into(), v.into());
    }
    let data = p.backup()?;
    assert!(!data.contains("synthetic"));
    let restored = Preferences::default().restore(&data)?;
    assert_eq!(restored.bindings.len(), 4);
    assert_eq!(restored.bindings["mac:up:hold"], "off");
    assert_eq!(
        p.restore(&data)?.bindings["app-synthetic:left:tap"],
        "agents"
    );
    Ok(())
}

#[test]
fn second_schema_upgrades_once_preserving_pending_and_settings() -> Test {
    let dir = Directory::new()?;
    let mut initial = Store::open(&dir.0)?;
    let (rev, mut prefs) = initial.settings()?;
    prefs.theme = "dark".into();
    initial.save(rev, &prefs)?;
    initial.reserve(TARGET, false, Intent::Start, &[Intent::Start])?;
    drop(initial);
    let raw = rusqlite::Connection::open(dir.0.join("state.sqlite3"))?;
    raw.execute_batch("DROP TABLE routines; PRAGMA user_version=2;")?;
    drop(raw);
    for _ in 0..2 {
        let upgraded = Store::open(&dir.0)?;
        assert!(upgraded.routines()?.is_empty());
        assert!(upgraded.journal()?.blocked(TARGET));
        assert_eq!(upgraded.settings()?.1, prefs);
    }
    Ok(())
}

#[test]
fn local_streams_are_atomic_invisible_to_old_clients_and_never_portable() -> Test {
    let dir = Directory::new()?;
    let mut store = Store::open(&dir.0)?;
    let (rev, mut prefs) = store.settings()?;
    let model = "sherpa-onnx-stream-v1";
    let old = &mut prefs.services[0];
    old.model = model.into();
    let mut profile = old.clone();
    profile.id = "live-demo".into();
    profile.kind = "stream".into();
    profile.url = "ws://127.0.0.1:6006/".into();
    profile.mapping = None;
    profile.boundary = Boundary::Local;
    let legacy = prefs.clone();
    let before = store.save(rev, &legacy)?;
    prefs.services.push(profile.clone());
    let active = store.save(before, &prefs)?;
    assert!(!prefs.backup()?.contains(model));
    assert!(!prefs.backup()?.contains("6006"));
    assert!(store.save(before, &legacy).is_err());
    assert_eq!(store.settings()?, (active, prefs.clone()));
    drop(store);
    let db = rusqlite::Connection::open(dir.0.join("state.sqlite3"))?;
    let version: u32 = db.pragma_query_value(None, "user_version", |r| r.get(0))?;
    assert_eq!(version, 3);
    let raw: String = db.query_row("SELECT data FROM config WHERE id=1", [], |r| r.get(0))?;
    assert!(!raw.contains("ws://"));
    assert_eq!(serde_json::from_str::<Preferences>(&raw)?, legacy);

    // Simulate a v3 write. It can edit all regular services without
    // overwriting or selecting the unknown local table.
    let mut changed = legacy;
    changed.theme = "dark".into();
    while changed.services.len() < 24 {
        let mut extra = changed.services[0].clone();
        extra.id = format!("old-{}", changed.services.len());
        changed.services.push(extra);
    }
    db.execute(
        "UPDATE config SET data=?1,revision=revision+1 WHERE id=1",
        [serde_json::to_string(&changed)?],
    )?;
    let mut reopened = Store::open(&dir.0)?;
    let (n, full) = reopened.settings()?;
    assert_eq!(n, active + 1);
    let mut expected = changed.clone();
    expected.services.push(profile.clone());
    assert_eq!(full, expected);
    assert!(!full.services[0].is_realtime());

    db.execute_batch("CREATE TRIGGER deny_profile BEFORE UPDATE ON live_profiles BEGIN SELECT RAISE(ABORT,'synthetic'); END;")?;
    expected.theme = "light".into();
    expected.services.last_mut().ok_or("missing")?.name = "changed".into();
    assert!(reopened.save(n, &expected).is_err());
    assert_eq!(reopened.settings()?, (n, full));
    db.execute_batch("DROP TRIGGER deny_profile;")?;
    let saved = reopened.save(n, &expected)?;
    let restored = reopened.rollback(saved)?;
    let (_, after) = reopened.settings()?;
    assert_eq!(after.theme, "dark");
    assert_eq!(after.services, expected.services);
    reopened.save(restored, &changed)?;
    drop(reopened);
    assert_eq!(Store::open(&dir.0)?.settings()?.1, changed);
    let count: i64 = db.query_row("SELECT COUNT(*) FROM live_profiles", [], |r| r.get(0))?;
    assert_eq!(count, 0);
    Ok(())
}

#[test]
fn stream_profiles_have_a_separate_limit_and_cannot_be_routed_as_default() -> Test {
    let mut prefs = Preferences::default();
    let mut stream = prefs.services[0].clone();
    stream.kind = "stream".into();
    stream.url = "ws://[::1]:6006/".into();
    stream.model = "sherpa-onnx-stream-v1".into();
    stream.boundary = Boundary::Local;
    stream.mapping = None;
    for i in 0..8 {
        stream.id = format!("live-{i}");
        prefs.services.push(stream.clone());
    }
    prefs.validate()?;
    for name in ["asr", "stream"] {
        let mut invalid = prefs.clone();
        invalid.selected.insert(name.into(), stream.id.clone());
        assert!(invalid.validate().is_err());
    }
    stream.id = "live-8".into();
    prefs.services.push(stream);
    assert!(prefs.validate().is_err());
    Ok(())
}

#[test]
fn preset_links_migrate_without_private_app_identity_and_keep_personal_overrides() -> Test {
    let mut local = Preferences::default();
    for (k, v) in [
        ("preset-v1:global", "browser"),
        ("preset-v1:mac", "document"),
        ("preset-v1:windows", "editor"),
        ("preset-v1:layer-browse", "player"),
        ("layer-voice:left", "off"),
        ("preset-v1:app-local", "presentation"),
        ("app-local:left:tap", "off"),
        ("global:right:tap", "voice"),
        ("preset-v1:layer-unknown", "editor"),
        ("preset-v1:layer-voice", "unlisted"),
    ] {
        local.bindings.insert(k.into(), v.into());
    }
    local.validate()?;
    let encoded = local.backup()?;
    assert!(
        !encoded.contains("app-local")
            && !encoded.contains("unlisted")
            && !encoded.contains("layer-unknown")
    );
    let imported = Preferences::default().restore(&encoded)?;
    assert_eq!(imported.bindings.len(), 6);
    assert_eq!(imported.bindings["layer-voice:left"], "off");
    assert_eq!(imported.bindings["global:right:tap"], "voice");
    assert_eq!(imported.bindings["preset-v1:windows"], "editor");
    let mut forged: serde_json::Value = serde_json::from_str(&encoded)?;
    forged["bindings"]["preset-v1:app-local"] = serde_json::json!("agents");
    forged["bindings"]["preset-v1:other"] = serde_json::json!("voice");
    let restored = local.restore(&forged.to_string())?;
    assert_eq!(restored.bindings["preset-v1:app-local"], "presentation");
    assert!(!restored.bindings.contains_key("preset-v1:other"));
    Ok(())
}
