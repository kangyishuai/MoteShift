//! Bind an exact UTF-16 textarea range to its original host editor revision.
//! Unselected text is never included in the model request.
use crate::session::Session;
use moteshift::storage::Result;
use serde_json::{Value, json};
use std::ops::Range;

const STALE: &str = "编辑器、选区或文字发生变化，请重新选择";
#[derive(Clone, PartialEq, Eq)]
pub struct Scope {
    bytes: Range<usize>,
    start: usize,
    end: usize,
    edit: u64,
    view: u64,
    revision: u64,
    selected: bool,
}

// Recompute the exact ordered categories on the current host value. A
// cached display label or a general confirmation does not cover a change.
pub fn require_review(original: &str, proposed: &str, checked: &Value) -> Result<()> {
    let changes = moteshift::text::changes(original, proposed);
    let expected = changes.iter().map(|item| item.kind).collect::<Vec<_>>();
    if *checked != json!(expected) {
        return Err("请逐项核对当前文字的关键变化");
    }
    Ok(())
}

fn normalized(source: &str) -> String {
    source.replace("\r\n", "\n").replace('\r', "\n")
}
fn position(source: &str, offset: usize) -> Option<usize> {
    let mut units = 0;
    let mut iter = source.char_indices().peekable();
    while let Some((idx, c)) = iter.next() {
        if units == offset {
            return Some(idx);
        }
        units += c.len_utf16();
        if units > offset {
            return None;
        }
        if c == '\r' && iter.peek().is_some_and(|(_, c)| *c == '\n') {
            iter.next();
        }
    }
    (units == offset).then_some(source.len())
}
impl Scope {
    pub fn read(s: &Session, request: &Value) -> Result<Self> {
        Self::bounded(s, request, 16384)
    }
    pub fn local(s: &Session, request: &Value) -> Result<Self> {
        Self::bounded(s, request, 65536)
    }
    fn bounded(s: &Session, request: &Value, limit: usize) -> Result<Self> {
        let edit = request["edit"]
            .as_str()
            .and_then(|v| v.parse::<u64>().ok())
            .ok_or(STALE)?;
        if edit != s.edit || request["revision"] != s.revision || s.view == 0 {
            return Err(STALE);
        }
        let selected = request["selected"].as_bool().ok_or(STALE)?;
        let parse = |k: &str| {
            request[k]
                .as_u64()
                .and_then(|n| usize::try_from(n).ok())
                .ok_or(STALE)
        };
        let (start, end) = (parse("start")?, parse("end")?);
        let bytes =
            position(&s.scratch, start).ok_or(STALE)?..position(&s.scratch, end).ok_or(STALE)?;
        if bytes.is_empty() || (!selected && (start != 0 || bytes.end != s.scratch.len())) {
            return Err(STALE);
        }
        let text = s.scratch.get(bytes.clone()).ok_or(STALE)?;
        if text.trim().is_empty() || text.len() > limit || normalized(text) != request["text"] {
            return Err("文字为空、选区超过处理上限或预览不一致");
        }
        Ok(Self {
            bytes,
            start,
            end,
            edit,
            view: s.view,
            revision: s.revision,
            selected,
        })
    }

    pub fn fragment<'a>(&self, s: &'a Session) -> Result<&'a str> {
        if self.view != s.view || self.edit != s.edit || self.revision != s.revision {
            return Err(STALE);
        }
        s.scratch.get(self.bytes.clone()).ok_or(STALE)
    }
    pub fn correct(&self, s: &Session, terms: &[moteshift::config::Term]) -> Result<String> {
        self.fragment(s)?;
        moteshift::text::replace_range(&s.scratch, self.bytes.clone(), terms)
    }
    pub fn selected_range(&self) -> Option<(usize, usize)> {
        self.selected.then_some((self.start, self.end))
    }
    pub fn replace(&self, s: &Session, expected: &str, replacement: &str) -> Result<String> {
        if self.fragment(s)? != expected {
            return Err(STALE);
        }
        // Textareas collapse CRLF. A newly joined pair across an edit
        // boundary would make the restored DOM offset touch a neighbour.
        let prefix = &s.scratch[..self.bytes.start];
        let suffix = &s.scratch[self.bytes.end..];
        if self.selected
            && (replacement.is_empty()
                || prefix.ends_with('\r') && replacement.starts_with('\n')
                || replacement.ends_with('\r') && suffix.starts_with('\n'))
        {
            return Err("修改会改变选区边界，请连同相邻换行一起重新选择");
        }
        let mut next = s.scratch.clone();
        next.replace_range(self.bytes.clone(), replacement);
        if next.len() > 65536 || replacement.contains('\0') {
            return Err("草稿超过长度限制");
        }
        Ok(next)
    }
    pub fn summary(&self) -> Value {
        json!({"start":self.start,"end":self.end,"selected":self.selected,"edit":self.edit.to_string(),"revision":self.revision})
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use moteshift::storage::{Store, local_ref};
    #[test]
    fn emoji_boundary_inside_a_surrogate_pair_fails_closed() {
        assert!(position("a🌳b", 2).is_none());
        assert_eq!(position("a🌳b", 3), Some(5));
    }
    #[test]
    fn emojis_and_newlines_use_dom_offsets_without_changing_neighbors() -> Result<()> {
        let path = std::env::temp_dir().join(format!("ms-selection-{}", local_ref()?));
        let mut s = Session::new(Store::open(&path)?, true)?;
        let whole = "preface🌲\r\n不要改 Git\r\nprivate suffix";
        s.replace_draft(whole.into(), false)?;
        let mut r = json!({"edit":s.edit.to_string(),"revision":s.revision,"start":10,"end":17,
            "selected":true,"text":"不要改 Git"});
        let scope = Scope::read(&s, &r)?;
        assert_eq!(scope.fragment(&s)?, "不要改 Git");
        assert_eq!(
            scope.replace(&s, "不要改 Git", "请保留 Git")?,
            "preface🌲\r\n请保留 Git\r\nprivate suffix"
        );
        r["start"] = json!(8);
        assert!(Scope::read(&s, &r).is_err());
        r["start"] = json!(10);
        r["selected"] = json!(false);
        assert!(Scope::read(&s, &r).is_err());
        for (source, start, word) in [("前\rX私密", 2, "\nY"), ("前X\n私密", 1, "Y\r")] {
            s.replace_draft(source.into(), false)?;
            let request = json!({"text":"X","edit":s.edit.to_string(),"revision":s.revision,"selected":true,"start":start,"end":start+1});
            let part = Scope::read(&s, &request)?;
            assert!(part.replace(&s, "X", word).is_err());
            assert!(part.replace(&s, "X", "Y\r\nZ").is_ok());
        }
        s.replace_draft("user typing".into(), false)?;
        s.replace_draft(whole.into(), false)?;
        assert!(scope.replace(&s, "不要改 Git", "obsolete").is_err());
        drop(s);
        std::fs::remove_dir_all(path).map_err(|_| "cleanup")
    }

    #[test]
    fn every_small_dom_edit_retains_exact_neighbors_or_is_rejected() -> Result<()> {
        let dir = std::env::temp_dir().join(format!("mote-utf-{}", local_ref()?));
        let mut s = Session::new(Store::open(&dir)?, true)?;
        let symbols = ['A', '汉', '🌲', '\n', '\r'];
        let (mut accepted, mut rejected) = (0, 0);
        for n in 1..=4 {
            for mut code in 0..symbols.len().pow(n) {
                let raw: String = (0..n)
                    .map(|_| {
                        let c = symbols[code % symbols.len()];
                        code /= symbols.len();
                        c
                    })
                    .collect();
                s.replace_draft(raw.clone(), false)?;
                let value: Vec<_> = normalized(&raw).encode_utf16().collect();
                for start in 0..value.len() {
                    for end in start + 1..=value.len() {
                        let Ok(visible) = String::from_utf16(&value[start..end]) else {
                            continue;
                        };
                        if visible.trim().is_empty() {
                            continue;
                        }
                        let r = json!({"edit":s.edit.to_string(),"revision":s.revision,"selected":true,"start":start,"end":end,"text":visible});
                        let scope = Scope::read(&s, &r)?;
                        let original = scope.fragment(&s)?;
                        let prefix = String::from_utf16(&value[..start]).map_err(|_| STALE)?;
                        let suffix = String::from_utf16(&value[end..]).map_err(|_| STALE)?;
                        for insert in ["X", "词", "🌴", "\r", "\n", "\r\n", "\nY", "Q\r", "💬\n句"]
                        {
                            let expected = format!("{prefix}{}{suffix}", normalized(insert));
                            let mut unguarded = raw.clone();
                            unguarded.replace_range(scope.bytes.clone(), insert);
                            match scope.replace(&s, original, insert) {
                                Ok(out) => {
                                    assert_eq!(normalized(&out), expected);
                                    assert_eq!(out, unguarded);
                                    accepted += 1;
                                }
                                Err(_) => {
                                    assert_ne!(normalized(&unguarded), expected);
                                    rejected += 1;
                                }
                            }
                        }
                    }
                }
            }
        }
        assert_eq!((accepted, rejected), (45_972, 2_196));
        drop(s);
        std::fs::remove_dir_all(dir).map_err(|_| "cleanup")
    }
}
