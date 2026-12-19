//! Only initial conditions and events cross stdin. Expected counters, scenario
//! IDs and case names remain in the independent Python verifier.
mod agent;
mod audio;
mod batch;
mod panel;

use std::collections::BTreeMap;
use std::io::{self, Read};

type Counts = BTreeMap<&'static str, usize>;
type Result<T> = std::result::Result<T, &'static str>;

fn increment(counts: &mut Counts, key: &'static str) {
    *counts.entry(key).or_default() += 1;
}

fn replay(input: &str) -> Result<Counts> {
    let words: Vec<_> = input.split_ascii_whitespace().collect();
    let [domain, setup, events @ ..] = words.as_slice() else {
        return Err("missing scenario input");
    };
    if events.is_empty() || events.len() > 128 {
        return Err("invalid event count");
    }
    match *domain {
        "agent" => agent::run(setup, events),
        "audio" => audio::run(setup, events),
        "panel" => panel::run(setup, events),
        "batch" => batch::run(setup, events),
        _ => Err("unknown domain"),
    }
}

fn main() -> std::result::Result<(), String> {
    let mut input = String::new();
    io::stdin()
        .lock()
        .take(65537)
        .read_to_string(&mut input)
        .map_err(|_| "invalid input")?;
    if input.is_empty() || input.len() > 65536 || !input.is_ascii() {
        return Err("invalid fixture stream".into());
    }
    for (index, line) in input.lines().enumerate() {
        let counts = replay(line).map_err(|why| format!("record {}: {why}", index + 1))?;
        // Fresh state per repetition. The parent checks the first result against
        // the independent oracle. Repetition only establishes determinism.
        for repetition in 2..=1_000 {
            if replay(line)? != counts {
                return Err(format!("record {} changed on run {repetition}", index + 1));
            }
        }
        let items = counts
            .into_iter()
            .map(|(name, n)| format!("{name}={n}"))
            .collect::<Vec<_>>();
        println!("{} runs=1000 {}", index + 1, items.join(" "));
    }
    Ok(())
}
#[cfg(test)]
mod tests {
    use super::replay;
    #[test]
    fn a_pending_entry_is_not_a_fresh_delivery_permit() -> Result<(), &'static str> {
        let result = replay("agent idle persist_pending reconnect_new_epoch submit_a")?;
        assert_eq!(result["host_receipts"], 0);
        assert_eq!(result["blocked_sessions"], 1);
        let ok = replay("agent idle persist_pending submit_a host_received")?;
        assert_eq!(ok["host_receipts"], 1);
        Ok(())
    }
    #[test]
    fn receiver_releases_after_the_final_frame() -> Result<(), &'static str> {
        let result = replay("audio buffered release flush final start_next frame_next")?;
        assert_eq!(result["next_delivery"], 1);
        assert_eq!(result["mixed_frame"], 0);
        Ok(())
    }
}
