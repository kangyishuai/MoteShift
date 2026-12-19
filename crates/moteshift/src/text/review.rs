//! Bounded, deterministic review of changed clauses. The adapter still
//! requires an exact original range, edit revision and explicit confirmation.
use serde::Serialize;

const TYPES: [(&str, &str); 5] = [
    ("quantity", "数字或版本"),
    ("technical", "路径、参数或代码"),
    ("negative", "否定词"),
    ("term", "Git / JIT 请核对"),
    ("invisible", "不可见字符"),
];

/// The first changed example in one category. The UI displays full texts
/// separately. A matching pair of labels does not establish equivalence.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Change {
    /// Stable identifier used for explicit acknowledgements.
    pub kind: &'static str,
    /// Human-readable category.
    pub label: &'static str,
    /// Sample from the original, absent for an addition.
    pub before: Option<Sample>,
    /// Sample from the proposed result, absent for a removal.
    pub after: Option<Sample>,
}

/// Plain text, always escaped for the actual display surface.
#[derive(Debug, Serialize, PartialEq, Eq)]
pub struct Sample {
    /// One-based clause number within the selected text only.
    pub part: usize,
    /// Bounded excerpt around the first difference.
    pub text: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Piece<'a> {
    part: usize,
    body: &'a str,
}

fn invisible(c: char) -> bool {
    matches!(c, '\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{202a}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
        || (c.is_control() && !matches!(c, '\n' | '\r' | '\t'))
}

// Keep code spans intact, even when they cross lines or contain separators.
fn pieces(text: &str) -> Vec<Piece<'_>> {
    let mut parts = Vec::new();
    let mut begin = 0;
    let mut fence = None;
    let mut it = text.char_indices().peekable();
    while let Some((offset, c)) = it.next() {
        if c == '`' || c == '~' {
            let mut n = 1;
            while it.next_if(|(_, mark)| *mark == c).is_some() {
                n += 1;
            }
            if c == '`' || n >= 3 {
                if fence == Some((c, n)) {
                    fence = None;
                } else if fence.is_none() {
                    fence = Some((c, n));
                }
            }
            continue;
        }
        if fence.is_none() && matches!(c, '\n' | '\r' | '。' | '！' | '？' | '，' | '；' | '、')
        {
            let body = &text[begin..offset];
            if !body.trim_matches([' ', '\t']).is_empty() {
                parts.push(Piece {
                    part: parts.len() + 1,
                    body,
                });
            }
            begin = offset + c.len_utf8();
        }
    }
    let body = &text[begin..];
    if !body.trim_matches([' ', '\t']).is_empty() {
        parts.push(Piece {
            part: parts.len() + 1,
            body,
        });
    }
    parts
}

fn english_negation(word: &str) -> bool {
    [
        "not", "never", "no", "none", "nor", "cannot", "without", "neither", "unless", "avoid",
        "except", "forbid",
    ]
    .iter()
    .any(|keyword| word.eq_ignore_ascii_case(keyword))
        || word
            .get(word.len().saturating_sub(3)..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("n't"))
        || word
            .get(word.len().saturating_sub(5)..)
            .is_some_and(|tail| tail.eq_ignore_ascii_case("n’t"))
}

fn markers(s: &str, mut mark: impl FnMut(usize, usize, usize)) {
    if s.starts_with([' ', '\t']) || s.contains("~~~") {
        mark(1, 0, 0);
    }
    let digit = |v: char| v.is_numeric() || "零〇一二三四五六七八九十百千万亿两".contains(v);
    let mut number = None;
    let mut last = ' ';
    let mut word_start = None;
    for (i, c) in s.char_indices().chain(std::iter::once((s.len(), ' '))) {
        let tail = &s[i..];
        let end = i + c.len_utf8();
        let sign = "−-+负正￥¥$±".contains(c) && tail[end - i..].starts_with(digit);
        let decimal = ".,点:".contains(c) && digit(last) && tail[end - i..].starts_with(digit);
        if digit(c) || sign || decimal || number.is_some() && "％%‰元年月日秒时分天".contains(c)
        {
            number.get_or_insert(i);
        } else if let Some(begin) = number.take() {
            mark(0, begin, i);
        }
        if invisible(c) {
            mark(4, i, end);
        }
        if "/\\`_={}[]<>$|&*#()".contains(c)
            || last == '-' && (c == '-' || c.is_ascii_alphabetic())
            || last == '+' && c == '+'
            || last.is_ascii_alphanumeric()
                && c == '.'
                && tail[1..].starts_with(|v: char| v.is_ascii_alphabetic())
            || last.is_ascii_lowercase() && c.is_ascii_uppercase()
        {
            mark(1, i, end);
        }
        if "不没勿莫禁否无未甭".contains(c)
            || c == '别' && !"特分区性辨级类告差鉴个识".contains(last)
            || tail.starts_with("拒绝")
            || tail.starts_with("取消")
            || tail.starts_with("避免")
            || tail.starts_with("阻止")
        {
            mark(2, i, end);
        }
        if c == '!'
            && tail[1..].starts_with(|v: char| {
                v.is_ascii_alphabetic() || matches!(v, '_' | '(' | '!' | '=')
            })
        {
            mark(1, i, end);
            mark(2, i, end);
        }
        if c.is_ascii_alphanumeric() || matches!(c, '\'' | '’' | '_') {
            word_start.get_or_insert(i);
        } else if let Some(begin) = word_start.take() {
            let word = s[begin..i].trim_matches(['\'', '’']);
            if english_negation(word) {
                mark(2, begin, i);
            }
            if word.eq_ignore_ascii_case("git") || word.eq_ignore_ascii_case("jit") {
                mark(3, begin, i);
            }
        }
        last = c;
    }
}

fn features(s: &str) -> [bool; TYPES.len()] {
    let mut values = [false; TYPES.len()];
    markers(s, |kind, _, _| values[kind] = true);
    values
}

fn evidence(s: &str, kind: usize) -> Vec<(usize, &str)> {
    let mut items = Vec::new();
    markers(s, |group, begin, end| {
        if group == kind {
            items.push((begin, &s[begin..end]));
        }
    });
    items
}

// An unrelated edit at the beginning of a long sentence must not hide
// a changed amount or negation hundreds of characters later.
fn focus(kind: usize, a: &str, b: &str) -> (usize, usize) {
    let left = evidence(a, kind);
    let right = evidence(b, kind);
    let diff = left
        .iter()
        .zip(&right)
        .take_while(|(x, y)| x.1 == y.1)
        .count();
    let changed = diff != left.len() || diff != right.len();
    let common = a
        .char_indices()
        .zip(b.chars())
        .find_map(|((i, c), other)| (c != other).then_some(i))
        .unwrap_or(a.len().min(b.len()));
    let index = |src: &str, marks: &[(usize, &str)]| {
        if marks.is_empty() {
            return 0;
        }
        let byte = if changed {
            marks[diff.min(marks.len() - 1)].0
        } else if kind == 1 {
            common
        } else {
            marks
                .iter()
                .min_by_key(|(i, _)| i.abs_diff(common))
                .map_or(0, |m| m.0)
        };
        src[..byte].chars().count()
    };
    (index(a, &left), index(b, &right))
}

fn signatures(s: &str) -> [Vec<Piece<'_>>; TYPES.len()] {
    let mut sets: [Vec<Piece<'_>>; TYPES.len()] = Default::default();
    for piece in pieces(s) {
        for (group, keep) in sets.iter_mut().zip(features(piece.body)) {
            if keep {
                group.push(piece);
            }
        }
    }
    sets
}

fn excerpt(piece: Piece<'_>, offset: usize) -> Sample {
    let skip = offset.saturating_sub(16);
    let mut input = piece.body.chars().skip(skip);
    let mut text = String::new();
    if skip != 0 {
        text.push('…');
    }
    text.extend(input.by_ref().take(44));
    if input.next().is_some() {
        text.push('…');
    }
    Sample {
        part: piece.part,
        text,
    }
}

/// Compare ordered contexts, preserving signs and code boundaries. This is
/// a conservative warning, not semantic verification. Inputs are local only.
pub fn changes(original: &str, proposed: &str) -> Vec<Change> {
    if original == proposed {
        return Vec::new();
    }
    let before = signatures(original);
    let after = signatures(proposed);
    TYPES
        .into_iter()
        .zip(before)
        .zip(after)
        .enumerate()
        .filter_map(|(category, (((kind, label), a), b))| {
            let index = a
                .iter()
                .zip(&b)
                .take_while(|(left, right)| left == right)
                .count();
            let left = a.get(index).copied();
            let right = b.get(index).copied();
            if left.is_none() && right.is_none() {
                return None;
            }
            let (first, second) = focus(
                category,
                left.map_or("", |p| p.body),
                right.map_or("", |p| p.body),
            );
            Some(Change {
                kind,
                label,
                before: left.map(|p| excerpt(p, first)),
                after: right.map(|p| excerpt(p, second)),
            })
        })
        .collect()
}

/// Summarize a proposal or flag sensitive contents of a first transcription.
pub fn risks(original: &str, edited: &str) -> Vec<&'static str> {
    if original.is_empty() {
        return TYPES
            .into_iter()
            .zip(features(edited))
            .filter_map(|((_, label), seen)| seen.then_some(label))
            .collect();
    }
    changes(original, edited)
        .into_iter()
        .map(|row| row.label)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn signs_versions_units_values_and_order_are_material() {
        for (a, b) in [
            ("设为 −0.05%", "设为 0.05%"),
            ("余款 0.10 元", "余款 0.10 万元"),
            ("二十元", "十二元"),
            ("提交 v1.12.3", "提交 v1.2.3"),
            ("A 给 2 万，B 给 1 万", "B 给 2 万，A 给 1 万"),
            ("只用三小时", "只用三分钟"),
            ("not before March", "not after March"),
        ] {
            assert!(!changes(a, b).is_empty(), "{a}");
        }
    }
    #[test]
    fn both_language_negations_include_their_context() {
        for (a, b) in [
            ("Don't publish, test", "Publish, don't test"),
            ("Don’t delete. Upload.", "Delete. Don’t upload."),
            ("NO upload", "upload"),
            ("先别提交", "先提交"),
            ("没有授权", "已授权"),
            ("请拒绝发布", "请允许发布"),
            ("return !enabled", "return enabled"),
            ("切勿发送", "请发送"),
            ("不可发布，先核对", "先核对，不可发布"),
        ] {
            assert!(risks(a, b).contains(&"否定词"), "{a}");
        }
        for a in [
            "knot",
            "notation",
            "notebook",
            "digital",
            "digit",
            "legitimate",
            "特别说明",
        ] {
            assert!(risks(a, "ok").is_empty(), "{a}");
        }
    }
    #[test]
    fn code_across_lines_paths_and_hidden_characters_are_visible() {
        for (a, b) in [
            (
                "运行 \u{60}if yes then save\u{60}",
                "运行 \u{60}if no then save\u{60}",
            ),
            ("~~~\ncollect\nsave\n~~~", "~~~\ncollect\ndelete\n~~~"),
            (r"C:\app\safe.txt", r"C:\app\other.txt"),
            ("用 --color always", "用 --color never"),
            ("x != y", "x == y"),
            ("使用 getValue", "使用 setValue"),
            ("api_key", "api_secret"),
            ("if ok:\n    save = true", "if ok:\nsave = true"),
            ("调用 save()", "调用 delete()"),
            ("配置 app.ini", "配置 prod.ini"),
        ] {
            assert!(risks(a, b).contains(&"路径、参数或代码"), "{a}");
        }
        for c in ['\u{200b}', '\u{2069}', '\u{feff}', '\u{202e}'] {
            assert!(risks("abc", &format!("ab{c}c")).contains(&"不可见字符"));
        }
    }
    #[test]
    fn bounded_examples_cover_the_difference_and_exclude_other_clauses() {
        let prefix = "🌲".repeat(3050);
        let original = format!("旁白。{prefix}参数 -0.01，之后");
        let edited = format!("旁白。{prefix}参数 0.01，后来");
        let list = changes(&original, &edited);
        assert_eq!(list.len(), 1);
        let Some(sample) = list[0].before.as_ref() else {
            panic!("before")
        };
        assert!(sample.text.contains("-0.01") && sample.text.starts_with('…'));
        assert_eq!(sample.part, 2);
        assert!(sample.text.chars().count() <= 46 && !sample.text.contains("旁白"));
        assert!(changes(&original, &original).is_empty());
        assert!(changes("请核对 Git。另有说明", "请核对 Git。其他说明").is_empty());
        assert_eq!(changes("确认", "确认 ５％")[0].before, None);
        assert_eq!(changes("确认 ５％", "确认")[0].after, None);
    }

    #[test]
    fn samples_find_each_kind_even_with_an_earlier_unrelated_change() {
        let intro = "例".repeat(300);
        let src = format!("先核对1人{intro}余额−0.05%");
        let dst = format!("再核对1人{intro}余额0.05%");
        let review = changes(&src, &dst);
        assert!(
            review[0]
                .before
                .as_ref()
                .is_some_and(|p| p.text.contains("−0.05%"))
        );
        assert!(
            review[0]
                .after
                .as_ref()
                .is_some_and(|p| p.text.contains("0.05%"))
        );
        let left = format!("请{intro}禁止发布 100 元");
        let right = format!("现请{intro}允许发布 1000 元");
        let list = changes(&left, &right);
        assert_eq!(list.len(), 2);
        assert!(
            list[0]
                .after
                .as_ref()
                .is_some_and(|s| s.text.contains("1000"))
        );
        assert!(
            list[1]
                .before
                .as_ref()
                .is_some_and(|s| s.text.contains("禁止"))
        );
    }
}
