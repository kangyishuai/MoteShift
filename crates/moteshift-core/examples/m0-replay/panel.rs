use super::{Counts, Result, increment};
use moteshift_core::input::{Binding, Edge, Isolation, Panel, Route};

/// Synthetic native window and UU pass-through. A candidate adapter must
/// separately prove that it can enforce Suppress for the entire gesture.
pub fn run(setup: &str, events: &[&str]) -> Result<Counts> {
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
    let mut observed = Counts::from([
        ("panel", 0),
        ("background_enter", 0),
        ("local_enter", 0),
        ("remote_enter", 0),
        ("submit", 0),
        ("target_enter", 0),
        ("custom_key", 0),
    ]);
    let mut intended_panel = setup == "panel_open";
    for event in events {
        let edge = match *event {
            "open_panel" | "request_nonactivating_panel" => {
                intended_panel = true;
                panel.open(isolation);
                continue;
            }
            "uu_mode_changed" | "isolation_lost" => {
                panel.invalidate();
                continue;
            }
            "panel_hit" => {
                if observed["panel"] != 1 {
                    return Err("expected a prior physical selection");
                }
                continue;
            }
            "request_confirm" | "stale_panel_action" => {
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
