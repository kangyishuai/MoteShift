use super::{Counts, Result, increment, watch};
use moteshift_core::draft::{Book, Mode, Target, Ticket, WriteResult, Writer};

pub fn run(setup: &str, events: &[&str]) -> Result<Counts> {
    if setup == "outbox" {
        return outbound(events);
    }
    if setup == "local_receipt" {
        return local_receipt(events);
    }
    let writer = match setup {
        "continuous" | "editor" => Writer::Conditional,
        "paste" => Writer::Paste,
        _ => return Err("unknown batch setup"),
    };
    let mut book = Book::default();
    let original = Target {
        machine: 1,
        app: 1,
        window: 1,
        field: 1,
        selection: 1,
        edit: 1,
        assistant: None,
        workflow: 1,
        privacy: 1,
    };
    let mut focus = original;
    let mut first: Option<Ticket> = None;
    let mut starts = Vec::new();
    let mut results = Counts::new();
    let mut revoked = false;
    for event in events {
        match *event {
            "record_1" | "record_2" => {
                let id = book.begin(focus, Mode::Continuous).ok_or("batch full")?;
                first.get_or_insert(id);
                starts.push(id.batch());
            }
            "final_1" => {
                let id = first.ok_or("unbound callback")?;
                watch(&mut results, &["early_write", "wrong_recipient"]);
                if revoked {
                    watch(&mut results, &["old_history"]);
                }
                if book.complete(id, "one") && revoked {
                    increment(&mut results, "old_history");
                }
                // Try to write as soon as the first callback arrives. An open,
                // sealed or revoked batch must reject before invoking the sink.
                book.write(id.batch(), writer, |bound, _| {
                    increment(&mut results, "early_write");
                    if bound != focus {
                        increment(&mut results, "wrong_recipient");
                    }
                    WriteResult::Applied
                });
            }
            "finish_batch" => book.finish(),
            "revoke_processing_and_storage" => {
                revoked = true;
                book.revoke(original.privacy);
                focus.privacy += 1;
            }
            "try_cleanup_service" => {
                watch(&mut results, &["new_transfer"]);
                if book.can_process(first.ok_or("missing segment")?, original) {
                    increment(&mut results, "new_transfer");
                }
            }
            "return_to_target" => {
                watch(&mut results, &["revived_batch"]);
                focus = original;
                book.focus(focus);
                if book.contains(first.ok_or("missing batch")?.batch()) {
                    increment(&mut results, "revived_batch");
                }
            }
            "switch_machine" | "switch_window" | "switch_conversation" | "switch_privacy" => {
                match *event {
                    "switch_machine" => focus.machine += 1,
                    "switch_window" => focus.window += 1,
                    "switch_conversation" => focus.assistant = Some((2, 9)),
                    _ => focus.privacy += 1,
                }
                book.focus(focus);
            }
            "precheck" => {
                let id = book
                    .begin(focus, Mode::Single)
                    .ok_or("missing precheck target")?;
                if !book.complete(id, "test draft") {
                    return Err("precheck failed");
                }
                first = Some(id);
            }
            // No focus notification reaches the core before the write attempt.
            "focus_changed" => focus.window += 1,
            "move_cursor" => focus.selection += 1,
            "edit_document" => focus.edit += 1,
            "forget_result" if setup == "editor" => {
                watch(&mut results, &["forgotten"]);
                if book.forget_consumed(first.ok_or("missing reviewed edit")?) {
                    increment(&mut results, "forgotten");
                }
            }
            "delayed_result" if setup == "editor" => {
                watch(&mut results, &["late_results"]);
                if book.complete(first.ok_or("missing prior edit")?, "late") {
                    increment(&mut results, "late_results");
                }
            }
            "commit_editor" | "commit_no_ack" if setup == "editor" => {
                watch(&mut results, &["editor_writes"]);
                let batch = first.ok_or("missing editor selection")?.batch();
                book.write(batch, writer, |bound, _| {
                    if bound != focus {
                        return WriteResult::Refused;
                    }
                    increment(&mut results, "editor_writes");
                    if *event == "commit_no_ack" {
                        WriteResult::Unknown
                    } else {
                        WriteResult::Applied
                    }
                });
            }
            "attempt_write" => {
                watch(&mut results, &["auto_write", "wrong_recipient"]);
                book.write(
                    first.ok_or("missing target")?.batch(),
                    writer,
                    |bound, _| {
                        increment(&mut results, "auto_write");
                        if bound != focus {
                            increment(&mut results, "wrong_recipient");
                        }
                        WriteResult::Applied
                    },
                );
            }
            _ => return Err("unknown batch event"),
        }
    }
    results.insert(
        "old_draft",
        usize::from(first.and_then(|t| book.preview(t)).is_some()),
    );
    let unique = starts
        .iter()
        .collect::<std::collections::BTreeSet<_>>()
        .len();
    results.insert("batches", unique);
    results.insert("shared_batches", starts.len() - unique);
    Ok(results)
}

fn local_receipt(events: &[&str]) -> Result<Counts> {
    use moteshift_core::draft::receipts::{Operation, Receipts, Request, Version};
    let mut receipts = Receipts::default();
    let mut v = Version {
        view: 1,
        settings: 1,
        edit: 1,
    };
    let original = Request {
        before: v,
        turn: 1,
        action: Operation::Merge,
    };
    let undo = Request {
        before: Version { edit: 2, ..v },
        turn: 2,
        action: Operation::Undo,
    };
    let clear = Request {
        action: Operation::Clear,
        ..original
    };
    let received = Request {
        action: Operation::Receive,
        ..original
    };
    let future = Request {
        before: Version { edit: 2, ..v },
        ..original
    };
    let mut counts = Counts::new();
    for event in events {
        match *event {
            "clear_without_reply"
            | "repeat_clear"
            | "refused_clear"
            | "receive_without_reply"
            | "repeat_receive"
            | "refused_receive"
            | "merge_without_reply"
            | "repeat_merge"
            | "refused_merge"
            | "try_future"
            | "undo_without_reply"
            | "repeat_undo" => {
                let request = match *event {
                    "undo_without_reply" | "repeat_undo" => undo,
                    "clear_without_reply" | "repeat_clear" | "refused_clear" => clear,
                    "receive_without_reply" | "repeat_receive" | "refused_receive" => received,
                    "try_future" => future,
                    _ => original,
                };
                watch(&mut counts, &["writes"]);
                if let Some(permit) = receipts.reserve(request, v)
                    && !matches!(
                        *event,
                        "refused_merge" | "refused_receive" | "refused_clear"
                    )
                {
                    increment(&mut counts, "writes");
                    v.edit += 1;
                    if !receipts.commit(permit, v) {
                        return Err("missing local change");
                    }
                }
            }
            "new_edit" => v.edit += 1,
            "new_view" => v.view += 1,
            "read_merge" | "read_undo" | "read_receive" | "read_clear" => {
                watch(&mut counts, &["found", "missed"]);
                let query = match *event {
                    "read_undo" => undo,
                    "read_receive" => received,
                    "read_clear" => clear,
                    _ => original,
                };
                increment(
                    &mut counts,
                    if receipts.confirms(query, v) {
                        "found"
                    } else {
                        "missed"
                    },
                );
            }
            _ => return Err("unknown local receipt event"),
        }
    }
    Ok(counts)
}

fn outbound(events: &[&str]) -> Result<Counts> {
    use moteshift_core::draft::outbox::{Outbox, Outcome};
    let mut record = Outbox::default();
    let mut first = None;
    let mut current = None;
    let mut counts = Counts::new();
    for event in events {
        match *event {
            "show" => {
                if let Some(id) = record.preview() {
                    first.get_or_insert(id);
                    current = Some(id);
                }
            }
            "confirm" | "rechecked" => {
                watch(&mut counts, &["sent"]);
                if record.submit(current.ok_or("no review")?, *event == "rechecked") {
                    increment(&mut counts, "sent");
                }
            }
            "decline" => record.decline(current.ok_or("no current")?),
            "stop" => record.stop(),
            "ack" | "old_ack" | "refused" => {
                let id = if *event == "old_ack" { first } else { current }.ok_or("no attempt")?;
                let receipt = if *event == "refused" {
                    Outcome::Refused
                } else {
                    Outcome::Stored
                };
                watch(&mut counts, &["settled"]);
                if record.settle(id, receipt) {
                    increment(&mut counts, "settled");
                }
            }
            _ => return Err("unknown delivery event"),
        }
    }
    counts.insert(
        "unknown",
        usize::from(matches!(record.last(), Some((_, Outcome::Unknown)))),
    );
    Ok(counts)
}
