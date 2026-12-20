//! Foreground navigation only. The assistant picker has a separate type
//! from clipboard, pointer and peer targets. Labels never authorize a task.
use super::*;

fn provider_hosts(provider: &str) -> &'static [&'static str] {
    match provider {
        "codex" => &["com.openai.codex", "codex"],
        "claude" => &["com.anthropic.claudefordesktop", "claude", "claude code"],
        "dsh" => &["com.deepseek.dsh", "deepseek harness"],
        "opencode" => &["com.opencode.desktop", "ai.opencode.desktop", "opencode"],
        "antigravity" => &[
            "com.google.antigravity",
            "com.google.antigravity.ide",
            "antigravity",
        ],
        _ => &[],
    }
}
pub(crate) fn assistant_alias(value: &str) -> bool {
    let name = value.trim().to_lowercase();
    ["codex", "claude", "dsh", "opencode", "antigravity"]
        .iter()
        .any(|k| provider_hosts(k).contains(&name.as_str()))
}
pub(crate) fn blocked(value: &str, private: &[String]) -> bool {
    private.iter().any(|s| {
        let lower = s.trim().trim_end_matches(['\\', '/']).to_lowercase();
        let basename = lower.rsplit(['\\', '/']).next().unwrap_or_default();
        let stem = basename
            .strip_suffix(".exe")
            .or_else(|| basename.strip_suffix(".app"))
            .unwrap_or(basename);
        stem == value || basename == value || lower == value
    })
}
pub(crate) fn eligible_provider(provider: &str, private: &[String]) -> bool {
    let hosts = provider_hosts(provider);
    !hosts.is_empty() && !hosts.iter().any(|h| blocked(h, private))
}
// Reject controls rather than presenting two indistinguishable choices.
// Collapse the same characters for comparison so their visible twin is
// retired as well. No attempt to certify every font or homoglyph.
pub(crate) fn hidden(c: char) -> bool {
    c.is_control()
        || matches!(c,
        '\u{ad}'|'\u{34f}'|'\u{61c}'|'\u{115f}'|'\u{1160}'|'\u{17b4}'|'\u{17b5}'|
        '\u{180b}'..='\u{180f}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|
        '\u{2060}'..='\u{206f}'|'\u{3164}'|'\u{fe00}'..='\u{fe0f}'|'\u{feff}'|
        '\u{ffa0}'|'\u{fffd}'|'\u{e0000}'..='\u{e0fff}')
}
pub(crate) fn display_key(row: &Value) -> (String, String) {
    let clean = |k: &str| {
        let s: String = row[k]
            .as_str()
            .unwrap_or("")
            .chars()
            .filter(|c| !hidden(*c))
            .collect();
        // Collapse all compatibility-equivalent labels before excluding
        // any candidate. Filtering a pair first would leave a third twin.
        let normalized = icu_normalizer::ComposingNormalizer::new_nfkc().normalize(&s);
        normalized
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ")
            .to_lowercase()
    };
    (clean("app"), clean("title"))
}
fn candidate(row: &Value, provider: &str, private: &[String], mac: bool) -> Option<&'static str> {
    let bundle = row["bundle"].as_str()?.to_lowercase();
    let app = row["app"].as_str()?.to_lowercase();
    let title = row["title"].as_str()?;
    if row["exact"] != true
        || row["hidden"] != false
        || !eligible_provider(provider, private)
        || blocked(&bundle, private)
        || blocked(&app, private)
        || (!mac && bundle != app)
        || [bundle.as_str(), app.as_str(), title, row["id"].as_str()?]
            .iter()
            .any(|s| s.trim().is_empty() || s.len() > 480 || s.chars().any(hidden))
    {
        return None;
    }
    let desktop = provider_hosts(provider)
        .iter()
        .any(|h| h.contains('.') == mac && *h == bundle);
    if desktop {
        return Some("assistant");
    }
    match (mac, bundle.as_str()) {
        (true, "com.apple.terminal" | "com.googlecode.iterm2" | "com.mitchellh.ghostty")
        | (false, "windowsterminal" | "wezterm-gui") => Some("terminal"),
        (true, "com.microsoft.vscode" | "com.microsoft.vscodeinsiders")
        | (false, "code" | "code - insiders") => Some("editor"),
        _ => None,
    }
}

pub(crate) struct Choices(Inventory);
pub(crate) struct Selected {
    _handles: HostHandles,
    permit: WindowPermit<String>,
    row: Value,
    label: Value,
}

fn presentation(id: &str, row: &Value, kind: &str) -> Value {
    json!({"id":id,"app":row["app"],"title":row["title"],"kind":kind})
}

impl Choices {
    pub(crate) fn query(s: &Session, provider: &str) -> Result<Self> {
        let private = &s.preferences.private_apps;
        if !foreground(s) || !eligible_provider(provider, private) {
            return Err(CHANGED);
        }
        let blocked = private.iter().map(|s| s.trim()).collect::<Vec<_>>();
        let raw = s.call(json!({"type":"peerWindows","private":blocked}))?;
        Self::filter(&raw, provider, private, cfg!(target_os = "macos"), true)
    }
    fn filter(
        list: &Value,
        provider: &str,
        private: &[String],
        mac: bool,
        native: bool,
    ) -> Result<Self> {
        let mut seen = BTreeSet::new();
        let mut collisions = BTreeSet::new();
        if let Some(rows) = list["items"].as_array().filter(|v| v.len() < 150) {
            for row in rows {
                let key = display_key(row);
                if !seen.insert(key.clone()) {
                    collisions.insert(key);
                }
            }
        }
        let mut source = Inventory::filtered(list, native, |row| {
            !collisions.contains(&display_key(row))
                && candidate(row, provider, private, mac).is_some()
        })?;
        for record in source.candidates.values_mut() {
            record["kind"] = json!(candidate(record, provider, private, mac).ok_or(CHANGED)?);
        }
        Ok(Self(source))
    }
    pub(crate) fn rows(&self) -> Vec<Value> {
        let mut rows = self
            .0
            .candidates
            .iter()
            .filter_map(|(id, row)| Some(presentation(id, row, row["kind"].as_str()?)))
            .collect::<Vec<_>>();
        rows.sort_by_cached_key(|r| {
            (
                normalized(&r["kind"]),
                normalized(&r["app"]),
                normalized(&r["title"]),
            )
        });
        rows
    }
    fn choose(self, choice: &Value, check_window: impl FnOnce(&Value) -> bool) -> Result<Selected> {
        let id = choice["id"].as_str().ok_or(CHANGED)?;
        let row = self.0.candidates.get(id).ok_or(CHANGED)?;
        let label = presentation(id, row, row["kind"].as_str().ok_or(CHANGED)?);
        if label != *choice || self.0.until <= Instant::now() || !check_window(row) {
            return Err(CHANGED);
        }
        let mut permit = WindowPermit::offer(vec![id.to_string()]).ok_or(CHANGED)?;
        if !permit.reserve(id.into()) {
            return Err(CHANGED);
        }
        Ok(Selected {
            _handles: self.0.handles,
            permit,
            row: row.clone(),
            label,
        })
    }
    pub(crate) fn select(self, s: &Session, provider: &str, choice: &Value) -> Result<Selected> {
        self.choose(choice, |row| {
            foreground(s)
                && candidate(
                    row,
                    provider,
                    &s.preferences.private_apps,
                    cfg!(target_os = "macos"),
                )
                .is_some()
                && apply_native(s, row, None)
        })
    }
    #[cfg(test)]
    pub(crate) fn example() -> Result<Self> {
        Self::filter(
            &json!({"items":[{
                "id":"hidden-os-id","exact":true,"hidden":false,"app":"Terminal",
                "bundle":"com.apple.terminal","title":"Example editor"
            }]}),
            "claude",
            &[],
            true,
            false,
        )
    }
    #[cfg(test)]
    pub(crate) fn simulate(self, choice: &Value) -> Result<Selected> {
        self.choose(choice, |_| true)
    }
}

impl Selected {
    pub(crate) fn label(&self) -> &Value {
        &self.label
    }
    fn consume(mut self, choice: &Value, dispatch: impl FnOnce(&Value) -> bool) -> bool {
        let accepted = self.permit.take(self.label == *choice);
        accepted.is_some_and(|id| choice["id"] == id && dispatch(&self.row))
    }
    #[cfg(test)]
    pub(crate) fn simulate_focus(
        self,
        choice: &Value,
        dispatch: impl FnOnce(&Value) -> bool,
    ) -> bool {
        self.consume(choice, dispatch)
    }
    pub(crate) fn focus(
        self,
        s: &Session,
        provider: &str,
        choice: &Value,
        within: impl FnOnce() -> bool + 'static,
    ) -> bool {
        self.consume(choice, |row| {
            foreground(s)
                && candidate(
                    row,
                    provider,
                    &s.preferences.private_apps,
                    cfg!(target_os = "macos"),
                )
                .is_some()
                && apply_native(s, row, Some(Box::new(within)))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn row(bundle: &str, title: &str, mac: bool) -> Value {
        json!({"id":"os-private-ref","exact":true,"hidden":false,"app":if mac{"Local"}else{bundle},"bundle":bundle,"title":title})
    }
    #[test]
    fn five_assistants_stay_separate_on_both_platforms_and_never_enable_pointer() {
        for (provider, mac, win) in [
            ("codex", "com.openai.codex", "Codex"),
            ("claude", "com.anthropic.claudefordesktop", "Claude"),
            ("antigravity", "com.google.antigravity", "Antigravity"),
            ("opencode", "ai.opencode.desktop", "OpenCode"),
            ("dsh", "com.deepseek.dsh", "DeepSeek Harness"),
        ] {
            for (apple, name) in [(true, mac), (false, win)] {
                let r = row(name, "demo", apple);
                assert_eq!(candidate(&r, provider, &[], apple), Some("assistant"));
                assert!(!eligible(&r, &[]));
                assert!(!crate::pointer::eligible(&r, &[]));
                assert!(candidate(&r, provider, &[format!("{win}.exe")], apple).is_none());
                for other in [
                    "codex",
                    "claude",
                    "dsh",
                    "opencode",
                    "antigravity",
                    "external",
                ] {
                    assert_eq!(
                        candidate(&r, other, &[], apple).is_some(),
                        provider == other
                    );
                }
            }
        }
    }

    #[test]
    fn all_assistant_aliases_and_terminated_private_paths_stay_out_of_pointer_control() {
        for provider in ["codex", "claude", "dsh", "opencode", "antigravity"] {
            for alias in provider_hosts(provider) {
                assert!(assistant_alias(alias));
                for mac in [true, false] {
                    let v = row(alias, "Window", mac);
                    assert!(!crate::pointer::eligible(&v, &[]), "{alias}");
                }
            }
        }
        for path in [
            "/Applications/Editor.app/",
            r"C:\Apps\Editor.exe\",
            " Editor.EXE/ ",
        ] {
            let v = row("Editor", "Window", false);
            assert!(!crate::pointer::eligible(&v, &[path.into()]));
            assert!(blocked("editor", &[path.into()]));
        }
    }

    #[test]
    fn equivalent_windows_are_removed_before_filtering_a_duplicate_pair() {
        let mut items = json!({"items":[row("WindowsTerminal","Café",false),row("WindowsTerminal","Café",false),
            row("WindowsTerminal","Cafe\u{301}",false)]});
        items["items"][1]["id"] = json!("b");
        items["items"][2]["id"] = json!("c");
        assert!(Choices::filter(&items, "codex", &[], false, false).is_err());
        let raw = items["items"].as_array();
        assert!(raw.is_some_and(|rows| {
            rows.iter()
                .all(|r| display_key(r) == ("windowsterminal".into(), "café".into()))
        }));
    }
    #[test]
    fn hidden_format_controls_also_retire_the_visible_twin() {
        for c in [
            '\u{ad}', '\u{61c}', '\u{2060}', '\u{200c}', '\u{feff}', '\u{34f}',
        ] {
            let one = row("WindowsTerminal", "Work", false);
            let mut two = row("WindowsTerminal", &format!("Wo{c}rk"), false);
            two["id"] = json!("other");
            assert!(
                Choices::filter(&json!({"items":[one,two]}), "claude", &[], false, false).is_err()
            );
        }
    }
    #[test]
    fn private_ambiguous_or_invisible_titles_never_reach_the_list() -> Result<()> {
        let host = "com.apple.terminal";
        let first = row(host, " Sample", true);
        let mut second = row(host, "sAmPle ", true);
        second["id"] = json!("other");
        let list = json!({"items":[first,second,row("com.microsoft.VSCode","visible",true)]});
        let choices = Choices::filter(&list, "claude", &[], true, false)?;
        let picked = choices.rows();
        assert_eq!(picked.len(), 1);
        assert_eq!(picked[0]["title"], "visible");
        assert_eq!(picked[0]["kind"], "editor");
        for word in ["os-private-ref", "other", "com.microsoft.VSCode", "Sample"] {
            assert!(!json!(picked).to_string().contains(word));
        }
        assert!(
            Choices::filter(
                &list,
                "claude",
                &["com.microsoft.vscode".into()],
                true,
                false
            )
            .is_err()
        );
        for name in ["", " \n", "a\u{2066}b", "\u{feff}quiet", "a\u{202e}b"] {
            assert!(candidate(&row(host, name, true), "claude", &[], true).is_none());
        }
        assert!(
            candidate(
                &row("WindowsTerminal", "one", false),
                "claude",
                &["Claude.app".into()],
                false
            )
            .is_none()
        );
        assert!(candidate(&row("WindowsTerminal", "one", false), "claude", &[], false).is_some());
        assert!(candidate(&row("mstsc", "one", false), "claude", &[], false).is_none());
        let mut hidden = row(host, "one", true);
        hidden["hidden"] = json!(true);
        assert!(candidate(&hidden, "claude", &[], true).is_none());
        Ok(())
    }
    #[test]
    fn only_the_reviewed_reference_can_be_consumed_and_native_denial_has_no_fallback() -> Result<()>
    {
        for field in ["id", "app", "title", "kind", "alias"] {
            let list = Choices::example()?;
            let choice = list.rows().remove(0);
            let mut other = choice.clone();
            other[field] = json!("other");
            let picked = list.simulate(&choice)?;
            assert!(!picked.consume(&other, |_| panic!("choice changed")));
        }
        let list = Choices::example()?;
        let choice = list.rows().remove(0);
        assert!(list.choose(&choice, |_| false).is_err());
        let list = Choices::example()?;
        let choice = list.rows().remove(0);
        let picked = list.simulate(&choice)?;
        let mut count = 0;
        assert!(!picked.consume(&choice, |row| {
            count += 1;
            assert_eq!(row["id"], "hidden-os-id");
            false
        }));
        assert_eq!(count, 1);
        Ok(())
    }
}
