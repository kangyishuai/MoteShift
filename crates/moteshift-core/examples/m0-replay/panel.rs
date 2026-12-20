use super::{Counts, Result, increment, watch};
use moteshift_core::input::{Binding, Edge, Isolation, Panel, Route};

/// Synthetic native window and UU pass-through. A candidate adapter must
/// separately prove that it can enforce Suppress for the entire gesture.
pub fn run(setup: &str, events: &[&str]) -> Result<Counts> {
    if setup == "observation" {
        return observation(events);
    }
    if setup == "practice" {
        return practice(events);
    }
    if matches!(setup, "source" | "private_list") {
        use moteshift_core::input::{Opening, Origin, opening};
        let mut counts = Counts::new();
        let mut down = None;
        for input in events {
            match *input {
                "down_a" => down = Some(Origin::App(1)),
                "down_private" => down = Some(Origin::Private),
                "down_unknown" => down = Some(Origin::Unknown),
                "up_a" | "up_b" | "up_unknown" => {
                    let Some(start) = down.take() else { continue };
                    let end = match *input {
                        "up_a" => Origin::App(1),
                        "up_b" => Origin::App(2),
                        _ => Origin::Unknown,
                    };
                    watch(&mut counts, &["named", "suppressed", "generic", "private"]);
                    let key = match opening(start, end, setup == "private_list") {
                        Opening::Suppress => "suppressed",
                        Opening::General => "generic",
                        Opening::Private => "private",
                        Opening::Profile(_) => "named",
                    };
                    increment(&mut counts, key);
                }
                _ => return Err("unrecognized source edge"),
            }
        }
        return Ok(counts);
    }
    if matches!(setup, "one_window" | "local_window") {
        let choices = if setup == "local_window" {
            vec![1]
        } else {
            vec![1, 2]
        };
        let mut permit = moteshift_core::input::WindowPermit::offer(choices).ok_or("fixture")?;
        let mut result = Counts::new();
        let mut live = true;
        for event in events {
            match *event {
                "select_a" | "select_b" => {
                    watch(&mut result, &["selected"]);
                    if permit.reserve(if *event == "select_a" { 1 } else { 2 }) {
                        increment(&mut result, "selected");
                    }
                }
                "revoke" => live = false,
                "refocus" => live = true,
                "commit" => {
                    watch(&mut result, &["requested", "wrong_window"]);
                    if let Some(slot) = permit.take(live) {
                        increment(&mut result, "requested");
                        if slot != 1 {
                            increment(&mut result, "wrong_window");
                        }
                    }
                }
                _ => return Err("invalid window event"),
            }
        }
        return Ok(result);
    }
    let source = Binding {
        device: 1,
        epoch: 1,
    };
    let mut panel = Panel::new(source);
    let isolation = match setup {
        "native" => Isolation::default(),
        "isolated" | "panel_open" => Isolation {
            navigation: true,
            confirm: true,
            exit: true,
            through_release: true,
        },
        _ => return Err("unknown panel setup"),
    };
    if setup == "panel_open" {
        panel.open(isolation);
    }
    let mut observed = Counts::new();
    let mut intended_panel = setup == "panel_open";
    for event in events {
        let edge = match *event {
            "open_panel" | "request_nonactivating_panel" => {
                intended_panel = true;
                panel.open(isolation);
                continue;
            }
            "uu_mode_changed" | "isolation_lost" | "route_generation_revoked" => {
                panel.invalidate();
                continue;
            }
            "panel_hit" => {
                if observed.get("panel") != Some(&1) {
                    return Err("expected a prior physical selection");
                }
                continue;
            }
            "request_confirm" | "stale_panel_action" => {
                watch(&mut observed, &["panel"]);
                if panel.enabled() {
                    increment(&mut observed, "panel");
                }
                continue;
            }
            "physical_ok" => Edge::Down,
            "repeat" | "trailing_key" => Edge::Repeat,
            "release" => Edge::Up,
            _ => return Err("unknown panel event"),
        };
        watch(&mut observed, &["panel"]);
        if edge != Edge::Up {
            if intended_panel {
                watch(
                    &mut observed,
                    &["background_enter", "remote_enter", "submit"],
                );
            } else {
                watch(&mut observed, &["target_enter"]);
            }
        }
        match panel.edge(source, edge) {
            Route::Panel => increment(&mut observed, "panel"),
            Route::Native if edge != Edge::Up => {
                if intended_panel {
                    increment(&mut observed, "background_enter");
                    increment(&mut observed, "remote_enter");
                    increment(&mut observed, "submit");
                } else {
                    increment(&mut observed, "target_enter");
                }
            }
            Route::Native | Route::Suppress => {}
        }
    }
    observed.insert("confirm_hint", usize::from(panel.enabled()));
    Ok(observed)
}

// Only the actual bounded device counter is measured here. The native
// release evidence and the inventory state are synthetic test inputs.
fn practice(events: &[&str]) -> Result<Counts> {
    use moteshift_core::practice::{Completion, Practice};
    let mut sample = Practice::new(1, 500).ok_or("invalid practice setup")?;
    let mut result = Counts::new();
    let mut same = true;
    for (i, event) in events.iter().enumerate() {
        let now = (i as u64) * 50;
        match *event {
            "press" | "release" | "old_release" => {
                let source = if *event == "old_release" || !same {
                    2
                } else {
                    1
                };
                sample.observe(source, now, "ok", *event == "press");
            }
            "clock_expired" => {
                sample.observe(1, 60000, "ok", false);
            }
            "replaced" => same = false,
            "end" | "lost" | "discard" | "interrupted" => {
                let end = Completion::from_evidence(
                    *event != "discard",
                    *event != "lost",
                    *event != "interrupted",
                );
                watch(&mut result, &["reviews"]);
                if sample.active() {
                    watch(&mut result, &["unconfirmed"]);
                    if end == Completion::Uncertain {
                        increment(&mut result, "unconfirmed");
                    }
                }
                if sample.finish(end, same) {
                    increment(&mut result, "reviews");
                }
            }
            _ => return Err("unknown practice event"),
        }
    }
    let counts = sample.summary();
    result.insert("paired", counts.pairs as usize);
    result.insert("missing_up", counts.missing_up as usize);
    result.insert("repeats", counts.repeats as usize);
    Ok(result)
}

// Each token is a synthetic queue or native-admission input. The measured
// permit, publication and stop decisions all come from the production gate.
fn observation(events: &[&str]) -> Result<Counts> {
    use moteshift_core::practice::gate::{Gate, Stop};
    let mut gate = Gate::default();
    let mut result = Counts::new();
    for event in events {
        let (op, which) = event.rsplit_once('_').ok_or("missing practice run")?;
        let (run, epoch) = match which {
            "a" => (1, "first"),
            "b" => (2, "next"),
            _ => return Err("unknown practice run"),
        };
        match op {
            "queue" => gate.queue(run),
            "begin" | "busy" => {
                watch(&mut result, &["admissions"]);
                if gate.begin(run, op == "begin") {
                    increment(&mut result, "admissions");
                }
            }
            "publish" => {
                watch(&mut result, &["published"]);
                if gate.publish(run, epoch) {
                    increment(&mut result, "published");
                }
            }
            "review" | "abandon" | "mismatch" => {
                let (id, action) = match op {
                    "abandon" => (None, Stop::Discard),
                    "mismatch" => (Some("unrelated"), Stop::Review),
                    _ => (Some(epoch), Stop::Review),
                };
                watch(&mut result, &["prioritized"]);
                if gate.request_stop(run, id, action) {
                    increment(&mut result, "prioritized");
                }
            }
            _ => return Err("unknown practice request"),
        }
    }
    let pending = gate.pending();
    result.insert("pending_run", pending.map_or(0, |(run, _)| run as usize));
    result.insert(
        "discard",
        usize::from(matches!(pending, Some((_, Stop::Discard)))),
    );
    Ok(result)
}
