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

// Register a zero only at a decision or attempted call that could
// produce the observation. An untouched route must not emit a count.
fn watch(counts: &mut Counts, keys: &[&'static str]) {
    for key in keys {
        counts.entry(key).or_default();
    }
}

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
    fn absence_and_rejection_are_distinct_for_each_conditional_route() -> Result<(), &'static str> {
        // No approach to a sink, a rejected attempt, and a simulated
        // positive dispatch must not all look like a default zero.
        let panel = replay("panel native request_nonactivating_panel")?;
        assert!(!panel.contains_key("submit"));
        assert_eq!(
            replay("panel native request_nonactivating_panel physical_ok release")?["submit"],
            1
        );
        assert_eq!(
            replay("panel isolated open_panel physical_ok release")?["submit"],
            0
        );
        let draft = replay("batch editor precheck forget_result delayed_result")?;
        assert!(!draft.contains_key("editor_writes"));
        assert_eq!(
            replay("batch editor precheck move_cursor commit_editor")?["editor_writes"],
            0
        );
        assert_eq!(
            replay("batch editor precheck forget_result delayed_result commit_editor")?["editor_writes"],
            1
        );
        let inactive = replay("audio external_unknown choose_host request_dictation")?;
        assert!(!inactive.contains_key("new_upload"));
        let drain = replay("audio buffered release cancel late_final")?;
        assert!(!drain.contains_key("mixed_frame"));
        assert_eq!(drain["new_upload"], 0);
        assert_eq!(drain["late_delivery"], 0);
        // Same sender-side cancellation. Dropping the receiver notice
        // without expiring its lease leaves the preloaded frame readable.
        let still_queued = replay("audio buffered release cancel cancel_notice_lost late_final")?;
        assert_eq!(still_queued["drafts"], 0);
        assert_eq!(still_queued["late_delivery"], 1);
        let next = replay("audio buffered release cancel late_final start_next frame_next")?;
        assert_eq!(next["mixed_frame"], 0);
        assert_eq!(next["next_delivery"], 1);
        assert!(!replay("panel practice press clock_expired end")?.contains_key("unconfirmed"));
        assert_eq!(
            replay("panel practice press release end")?["unconfirmed"],
            0
        );
        assert_eq!(
            replay("panel practice press release lost")?["unconfirmed"],
            1
        );
        Ok(())
    }
    #[test]
    fn no_new_agent_attempt_does_not_count_as_a_blocked_one() -> Result<(), &'static str> {
        let partial = replay("agent idle two_unresolved terminal_a try_submit_b")?;
        for field in ["append", "retries", "wake"] {
            assert!(!partial.contains_key(field));
        }
        let blocked = replay(
            "agent idle submit_a ack_lost restart reconnect submit_a compose_b try_submit_b",
        )?;
        assert_eq!(blocked["host_receipts"], 1);
        for field in ["append", "retries", "wake", "new_submit"] {
            assert_eq!(blocked[field], 0);
        }
        assert!(!replay("agent admission_only request_stop")?.contains_key("cancel_b"));
        let stale = replay("agent turn_checked stop_a_requested finish_a start_b stop_a_arrives")?;
        assert_eq!(stale["cancel_b"], 0);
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
