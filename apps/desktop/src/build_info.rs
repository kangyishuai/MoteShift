//! Display the source selected by the development packager. This is not
//! authentication and must not participate in permissions or update ordering.
use serde_json::{Value, json};

fn source(tag: Option<&str>) -> Option<&str> {
    tag.filter(|s| {
        let raw = if let Some(local) = s.strip_prefix("local-") {
            if local.len() != 12 {
                return false;
            }
            local
        } else {
            if !matches!(s.len(), 40 | 64) {
                return false;
            }
            *s
        };
        raw.bytes()
            .all(|b| b.is_ascii_digit() || matches!(b, b'a'..=b'f'))
    })
}

pub(crate) fn current() -> Value {
    json!({
        "source": source(option_env!("MOTESHIFT_BUILD_SOURCE")),
        "platform": std::env::consts::OS,
        "arch": std::env::consts::ARCH,
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
    })
}

pub(crate) fn check(expected: &str) -> Result<(), &'static str> {
    if expected.len() <= 256
        && serde_json::from_str::<Value>(expected).is_ok_and(|v| v == current())
    {
        Ok(())
    } else {
        Err("开发包与预期的源码、平台或构建模式不符")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_ids_are_distinct_from_full_lowercase_object_ids() {
        assert_eq!(source(None), None);
        let local = "local-0123456789ab";
        assert_eq!(source(Some(local)), Some(local));
        for bad in [
            "local-",
            "local-0123456789abc",
            "local-0123456789aZ",
            "local-0123456789a",
        ] {
            assert_eq!(source(Some(bad)), None);
        }
        for n in [40, 64] {
            let commit = "a".repeat(n);
            assert_eq!(source(Some(&commit)), Some(commit.as_str()));
        }
        for bad in [
            "a".repeat(12),
            "f".repeat(41),
            "F".repeat(40),
            "g".repeat(40),
            "a".repeat(39) + "\n",
            "键".repeat(20),
            "a".repeat(65),
        ] {
            assert_eq!(source(Some(&bad)), None);
        }
    }

    #[test]
    fn packaging_checks_the_entire_running_identity() {
        let stamp = current();
        assert_eq!(check(&stamp.to_string()), Ok(()));
        for field in ["source", "profile", "platform", "arch", "unexpected"] {
            let mut wrong = stamp.clone();
            wrong[field] = json!("different");
            assert!(check(&wrong.to_string()).is_err());
        }
        for malformed in ["null", "{}", "[]", ""] {
            assert!(check(malformed).is_err());
        }
    }
}
