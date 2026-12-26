//! Test-only exhaustive transition checker. The programs under test are the
//! actual Rust policies. Ghost state records observations independently.
mod conversations;
mod drafts;
mod handoff;
mod meter;
mod peer;
mod practice;
mod presses;
mod release;
mod standby;
mod voice;

use std::{
    collections::{HashSet, VecDeque},
    fmt::Debug,
    hash::Hash,
    sync::Arc,
};

type Checks = Result<u32, &'static str>;
fn require(ok: bool, reason: &'static str) -> Result<(), &'static str> {
    if ok { Ok(()) } else { Err(reason) }
}

#[derive(Debug)]
struct Evidence {
    states: usize,
    edges: usize,
    depth: usize,
    witnesses: u32,
}

fn explore<S: Clone + Eq + Hash, E: Copy + Debug>(
    start: S,
    events: &[E],
    invariant: impl Fn(&S) -> Result<(), &'static str>,
    transition: impl Fn(&mut S, E) -> Checks,
) -> Result<Evidence, String> {
    invariant(&start).map_err(|e| format!("initial invariant: {e}"))?;
    let root = Arc::new(start);
    let mut seen = HashSet::from([root.clone()]);
    let mut queue = VecDeque::from([(root, Vec::<E>::new())]);
    let mut edges = 0;
    let mut depth = 0;
    let mut witnesses = 0;
    while let Some((state, path)) = queue.pop_front() {
        depth = depth.max(path.len());
        for event in events {
            let mut next = (*state).clone();
            let witness = transition(&mut next, *event)
                .and_then(|flag| invariant(&next).map(|_| flag))
                .map_err(|error| format!("counterexample {path:?} -> {event:?}: {error}"))?;
            witnesses |= witness;
            edges += 1;
            let node = Arc::new(next);
            // Hash is only an index. HashSet also compares the entire actual
            // state and ghost fields, including queue contents and timestamps.
            if seen.insert(node.clone()) {
                if seen.len() > 100_000 {
                    return Err("incomplete exploration: state cap exceeded".into());
                }
                let mut steps = path.clone();
                steps.push(*event);
                queue.push_back((node, steps));
            }
        }
    }
    Ok(Evidence {
        states: seen.len(),
        edges,
        depth,
        witnesses,
    })
}

fn verified(name: &str, facts: Evidence, alphabet: usize, required: u32) -> Result<(), String> {
    if facts.states < 2
        || facts.edges != facts.states * alphabet
        || facts.witnesses & required != required
    {
        return Err(format!("{name}: coverage missing {facts:?}"));
    }
    println!(
        "contract {name} states={} transitions={} alphabet={} shortest_path_max={} witnesses={:#x}",
        facts.states, facts.edges, alphabet, facts.depth, facts.witnesses
    );
    Ok(())
}

#[test]
fn injected_duplicate_is_reported_with_a_shortest_trace() {
    let result = explore(
        false,
        &["up", "down"],
        |_| Ok(()),
        |held, edge| {
            require(!*held || edge != "down", "second action")?;
            *held = edge == "down";
            Ok(1)
        },
    );
    assert_eq!(
        result.err().as_deref(),
        Some(r#"counterexample ["down"] -> "down": second action"#)
    );
}
