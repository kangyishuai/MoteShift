//! Compare two read-only observations without giving the UI a usable device
//! identity. Names and default formats may still be sensitive; display once.
use serde_json::{Value, json};
use std::collections::{BTreeMap, BTreeSet};

pub(crate) const LIMIT: usize = 64;

#[derive(PartialEq, Eq)]
pub(crate) struct Endpoint {
    pub id: String,
    pub name: Option<String>,
    pub kind: &'static str,
    pub format: Option<(u32, u16, String)>,
}

pub(crate) type Devices = std::result::Result<Vec<Endpoint>, &'static str>;

// Drivers may block even while only reading metadata. Check cancellation
// before requesting another item and between every separate device call.
pub(crate) fn collect<T>(
    mut iter: impl Iterator<Item = T>,
    live: &impl Fn() -> bool,
    identity: impl Fn(&T) -> Option<String>,
    description: impl Fn(&T) -> (Option<String>, &'static str),
    default_format: impl Fn(&T) -> Option<(u32, u16, String)>,
) -> Devices {
    let mut items = Vec::new();
    while live() {
        let Some(d) = iter.next() else {
            return Ok(items);
        };
        if items.len() >= LIMIT {
            return Err("limit");
        }
        if !live() {
            break;
        }
        let id = identity(&d).ok_or("incomplete")?;
        if !live() {
            break;
        }
        let (name, kind) = description(&d);
        if !live() {
            break;
        }
        let format = default_format(&d);
        items.push(Endpoint {
            id,
            name,
            kind,
            format,
        });
    }
    Err("cancel")
}

fn visible(name: &str) -> bool {
    let name = name.trim();
    !name.is_empty() && name.chars().count()<=128 &&
        !name.contains("://")&&!name.starts_with(['/', '\\'])&&!name.contains(":\\")&&
        name.chars().all(|c|!c.is_control()&&!matches!(c,
            '\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}

fn label(d: &Endpoint) -> Option<&str> {
    d.name
        .as_deref()
        .filter(|v| visible(v) && v.trim() != d.id)
        .map(str::trim)
}
fn key(name: &str) -> String {
    name.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn compare(a: Devices, b: Devices) -> std::result::Result<Vec<Value>, &'static str> {
    let (mut a, mut b) = (a?, b?);
    for side in [&mut a, &mut b] {
        if side.len() > LIMIT {
            return Err("limit");
        }
        let mut seen = BTreeSet::new();
        for d in side.iter() {
            if d.id.is_empty() || d.id.len() > 4096 || !seen.insert(d.id.as_str()) {
                return Err("incomplete");
            }
        }
        side.sort_by(|a, b| a.id.cmp(&b.id));
    }
    if a != b {
        return Err("changed");
    }
    let mut names = BTreeMap::new();
    for n in b.iter().filter_map(label) {
        *names.entry(key(n)).or_insert(0) += 1;
    }
    let mut rows: Vec<Value> = b
        .iter()
        .map(|d| {
            let name = label(d);
            let repeated = name.is_some_and(|n| names.get(&key(n)).is_some_and(|&v| v > 1));
            let format = d.format.as_ref().and_then(|(hz, channels, sample)| {
                ((1000..=768000).contains(hz)
                    && (1..=256).contains(channels)
                    && !sample.is_empty()
                    && sample.len() <= 16
                    && sample.bytes().all(|b| b.is_ascii_alphanumeric()))
                .then(|| json!({"hz":hz,"channels":channels,"sample":sample}))
            });
            json!({"name":name,"repeated":repeated,"kind":d.kind,"format":format})
        })
        .collect();
    rows.sort_by(|a, b| a["name"].as_str().cmp(&b["name"].as_str()));
    Ok(rows)
}

fn group(first: Devices, second: Devices) -> Value {
    match compare(first, second) {
        Ok(rows) if rows.is_empty() => json!({"status":"empty"}),
        Ok(rows) => json!({"status":"visible","items":rows}),
        Err("changed") => json!({"status":"changed"}),
        Err("limit") => json!({"status":"limit"}),
        Err("skipped") => json!({"status":"skipped"}),
        Err(_) => json!({"status":"incomplete"}),
    }
}

/// Each direction is checked independently. No raw library errors are copied
/// to the display. Retiring the grant discards both observations.
pub(crate) fn inspect(
    include_input: bool,
    mut current: impl FnMut() -> bool,
    mut enumerate: impl FnMut(bool) -> Devices,
) -> Option<Value> {
    let mut read = |input| {
        if !current() {
            return None;
        }
        if input && !include_input {
            return Some(Err("skipped"));
        }
        Some(enumerate(input))
    };
    let (in_a, out_a) = (read(true)?, read(false)?);
    let (in_b, out_b) = (read(true)?, read(false)?);
    if !current() {
        return None;
    }
    Some(json!({"inputs":group(in_a,in_b),"outputs":group(out_a,out_b)}))
}

#[cfg(test)]
mod tests {
    use super::*;
    fn demo(id: &str, name: &str) -> Endpoint {
        Endpoint {
            id: id.into(),
            name: Some(name.into()),
            kind: "other",
            format: Some((48000, 2, "I16".into())),
        }
    }
    #[test]
    fn ids_are_private_and_order_alone_does_not_change_a_result() {
        let before = vec![
            demo("private-key-1", "USB Audio"),
            demo("private-key-2", "usb  audio"),
        ];
        let after = vec![
            demo("private-key-2", "usb  audio"),
            demo("private-key-1", "USB Audio"),
        ];
        let v = group(Ok(before), Ok(after));
        assert_eq!(v["status"], "visible");
        assert_eq!(
            v["items"][0]["format"],
            json!({"hz":48000,"channels":2,"sample":"I16"})
        );
        assert_eq!(v["items"][0]["repeated"], true);
        assert_eq!(v["items"][1]["repeated"], true);
        assert!(!v.to_string().contains("private-key"));
    }
    #[test]
    fn replacement_rename_and_partial_information_are_distinct_from_empty() {
        let old = || Ok(vec![demo("private", "USB")]);
        for mut next in [
            demo("other", "USB"),
            demo("private", "Headset"),
            demo("private", "USB"),
        ] {
            if next.id == "private" && next.name.as_deref() == Some("USB") {
                next.format = None;
            }
            assert_eq!(group(old(), Ok(vec![next])), json!({"status":"changed"}));
        }
        let changed = Endpoint {
            format: Some((48000, 2, "F32".into())),
            ..demo("private", "USB")
        };
        assert_eq!(group(old(), Ok(vec![changed])), json!({"status":"changed"}));
        assert_eq!(group(Ok(vec![]), Ok(vec![])), json!({"status":"empty"}));
        assert_eq!(
            group(Err("private error"), old()),
            json!({"status":"incomplete"})
        );
        let duplicate = || Ok(vec![demo("same", "A"), demo("same", "B")]);
        assert_eq!(
            group(duplicate(), duplicate()),
            json!({"status":"incomplete"})
        );
        let too_many = || Ok((0..=LIMIT).map(|n| demo(&n.to_string(), "USB")).collect());
        assert_eq!(group(too_many(), too_many()), json!({"status":"limit"}));
    }
    #[test]
    fn cancel_during_any_driver_query_prevents_the_next_call() {
        use std::cell::Cell;
        for cancel_after in 0..=4 {
            let calls = Cell::new(0);
            let enter = || calls.set(calls.get() + 1);
            let devices = std::iter::from_fn(|| {
                enter();
                Some("synthetic")
            });
            let result = collect(
                devices,
                &|| calls.get() < cancel_after,
                |_| {
                    enter();
                    Some("id".into())
                },
                |_| {
                    enter();
                    (None, "other")
                },
                |_| {
                    enter();
                    None
                },
            );
            assert!(result.is_err());
            assert_eq!(calls.get(), cancel_after);
        }
    }
    #[test]
    fn no_one_sided_read_can_claim_freshness() {
        for stop_at in 0..=4 {
            let mut calls = 0;
            let mut attempts = 0;
            let data = inspect(
                true,
                || {
                    attempts += 1;
                    attempts <= stop_at
                },
                |_| {
                    calls += 1;
                    Ok(vec![demo("id", "label")])
                },
            );
            assert!(data.is_none());
            assert_eq!(calls, stop_at);
        }
        let mut inputs = vec![];
        let data = inspect(
            false,
            || true,
            |input| {
                inputs.push(input);
                Ok(vec![demo("id", "label")])
            },
        );
        assert_eq!(inputs, vec![false, false]);
        assert!(data.is_some_and(
            |v| v["inputs"]["status"] == "skipped" && v["outputs"]["status"] == "visible"
        ));
    }
    #[test]
    fn unprintable_labels_and_unknown_formats_have_no_default_substitute() {
        for name in [
            "",
            " ",
            "secret\u{202e}name",
            "secret\nname",
            "private-id",
            r"C:\private\file",
            "/private/name",
            "http://local",
        ] {
            let sample = || {
                Ok(vec![Endpoint {
                    format: Some((0, 0, "bad".into())),
                    ..demo("private-id", name)
                }])
            };
            let v = group(sample(), sample());
            assert_eq!(v["items"][0]["name"], Value::Null);
            assert_eq!(v["items"][0]["format"], Value::Null);
            assert!(!v.to_string().contains("private"));
        }
    }
}
