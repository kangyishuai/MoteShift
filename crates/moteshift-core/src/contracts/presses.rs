//! A physical down without an intervening release is never a second choice.
use super::*;
use crate::input::{Binding, Edge, Isolation, Panel, Route};

const SOURCE: Binding = Binding {
    device: 1,
    epoch: 1,
};
#[derive(Clone, Copy, Debug)]
enum Event {
    Open(u8),
    Lose,
    Edge(Binding, Edge),
}
#[derive(Clone, PartialEq, Eq, Hash)]
struct State {
    panel: Panel,
    authorized: bool,
    // Some(true) means this physical press already selected the panel.
    down: Option<bool>,
    tail: bool,
}

fn invariant(s: &State) -> Result<(), &'static str> {
    require(
        s.panel.enabled() == s.authorized,
        "hint differs from the verified permission",
    )?;
    require(
        !s.tail || s.down.is_none(),
        "a tail cannot become a fresh press",
    )
}

fn step(s: &mut State, e: Event) -> Checks {
    let mut witness = 0;
    match e {
        Event::Open(bits) => {
            let proof = Isolation {
                navigation: bits & 1 != 0,
                confirm: bits & 2 != 0,
                exit: bits & 4 != 0,
                through_release: bits & 8 != 0,
            };
            s.authorized = bits == 15 && s.down.is_none();
            require(
                s.panel.open(proof) == s.authorized,
                "opened without a complete proof or stole held key",
            )?;
            if bits != 15 {
                witness |= 1;
            }
        }
        Event::Lose => {
            s.panel.invalidate();
            s.authorized = false;
        }
        Event::Edge(source, edge) => {
            let out = s.panel.edge(source, edge);
            if source != SOURCE {
                require(out == Route::Native, "unrelated input was intercepted")?;
                return Ok(2);
            }
            match (s.down, edge) {
                (None, Edge::Down) => {
                    require(
                        out == if s.authorized {
                            Route::Panel
                        } else {
                            Route::Native
                        },
                        "wrong initial owner",
                    )?;
                    if out == Route::Panel {
                        witness |= 4;
                    }
                    s.down = Some(s.authorized);
                    s.tail = false;
                }
                (Some(owned), edge) => {
                    require(
                        out == if owned {
                            Route::Suppress
                        } else {
                            Route::Native
                        },
                        "duplicate decision or transferred physical owner",
                    )?;
                    if owned && !s.authorized {
                        witness |= 8;
                    }
                    if edge == Edge::Up {
                        s.down = None;
                        s.tail = owned;
                    }
                }
                (None, _) => {
                    require(
                        out == if s.tail || s.authorized {
                            Route::Suppress
                        } else {
                            Route::Native
                        },
                        "unmatched edge escaped or was misrouted",
                    )?;
                    if s.tail {
                        witness |= 16;
                    }
                }
            }
        }
    }
    Ok(witness)
}

#[test]
fn single_physical_press() -> Result<(), String> {
    let mut events: Vec<_> = (0..16).map(Event::Open).collect();
    events.push(Event::Lose);
    for origin in [
        SOURCE,
        Binding {
            device: 2,
            epoch: 1,
        },
        Binding {
            device: 1,
            epoch: 2,
        },
    ] {
        for edge in [Edge::Down, Edge::Repeat, Edge::Up] {
            events.push(Event::Edge(origin, edge));
        }
    }
    let start = State {
        panel: Panel::new(SOURCE),
        authorized: false,
        down: None,
        tail: false,
    };
    verified(
        "press",
        explore(start, &events, invariant, step)?,
        events.len(),
        31,
    )
}
