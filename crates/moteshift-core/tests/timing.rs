//! Synthetic T35. The export is checked after writing to a temporary file.
use moteshift_core::timing::{Stage, Timings};
use std::{
    fs,
    io::{self, Write},
};

fn measured(network: u64, model: u64) -> Timings {
    let mut t = Timings::default();
    assert!(t.record(Stage::Capture, 100, 115));
    assert!(t.record(Stage::RoundTrip, 500, 500 + network));
    assert!(t.record(Stage::Model, 38, 38 + model));
    t
}

#[test]
fn artificial_latency_is_attributed_only_to_its_own_stage() {
    let baseline = measured(12, 40);
    let network = measured(212, 40);
    let model = measured(12, 240);
    for stage in [
        Stage::Capture,
        Stage::RoundTrip,
        Stage::Model,
        Stage::Display,
    ] {
        assert_eq!(
            baseline.duration(stage) != network.duration(stage),
            stage == Stage::RoundTrip
        );
        assert_eq!(
            baseline.duration(stage) != model.duration(stage),
            stage == Stage::Model
        );
    }
    let mut absent = Timings::default();
    assert!(!absent.record(Stage::Display, 2, 1));
    assert_eq!(absent.duration(Stage::Display), None);
    assert!(absent.record(Stage::Display, 2, 2));
    assert!(!absent.record(Stage::Display, 2, 3));
    assert_eq!(absent.duration(Stage::Display), Some(0));
}

#[test]
fn only_numeric_intervals_reach_the_file() -> io::Result<()> {
    let path = std::env::temp_dir().join(format!(
        "moteshift-test-{}-timings.json",
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .create_new(true)
        .write(true)
        .open(&path)?;
    let trace = measured(12, 40);
    file.write_all(trace.export().as_bytes())?;
    drop(file);
    let output = fs::read_to_string(&path)?;
    fs::remove_file(path)?;
    assert_eq!(
        output,
        r#"{"capture_ms":15,"round_trip_ms":12,"model_ms":40,"display_ms":null}"#
    );
    Ok(())
}
