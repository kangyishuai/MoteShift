//! Conservative comparisons for visible labels. A display match may
//! reject a choice, but must never select a recipient or rewrite a label.

/// Known controls, invisible modifiers and filler characters are not
/// suitable evidence for distinguishing two offered names.
pub fn hidden(c: char) -> bool {
    use icu_properties::{
        CodePointMapData, CodePointSetData,
        props::{DefaultIgnorableCodePoint, GeneralCategory},
    };
    c.is_control()
        || matches!(c, '\u{2028}' | '\u{2029}' | '\u{fffd}')
        || CodePointSetData::new::<DefaultIgnorableCodePoint>().contains(c)
        || CodePointMapData::<GeneralCategory>::new().get(c) == GeneralCategory::Format
}

/// Compare before filtering any rows. Different encoded spellings and
/// hidden characters cannot make an ambiguous option appear unique.
pub fn comparison(value: &str) -> String {
    let visible: String = value.chars().filter(|c| !hidden(*c)).collect();
    icu_normalizer::ComposingNormalizer::new_nfkc()
        .normalize(&visible)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}

/// Return the comparison key of an allowed short, user-provided name.
/// Keep the original name for display, review and transport.
pub(crate) fn alias(text: &str, limit: usize) -> Option<String> {
    if text.is_empty()
        || text.len() > limit
        || text.chars().count() > 24
        || text.trim() != text
        || text.contains("  ")
        || !text.chars().all(|c| {
            !hidden(c)
                && (c.is_alphanumeric()
                    || matches!(c, ' ' | '-' | '_' | '·' | '(' | ')' | '（' | '）'))
        })
    {
        return None;
    }
    let key = comparison(text);
    (!key.is_empty() && !key.chars().any(hidden)).then_some(key)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn invisible_modifiers_never_make_a_unique_option() {
        for ch in [
            '\u{ad}',
            '\u{34f}',
            '\u{600}',
            '\u{115f}',
            '\u{2067}',
            '\u{3164}',
            '\u{fe00}',
            '\u{ffa0}',
            '\u{1bca0}',
            '\u{1d173}',
            '\u{e0123}',
            '\u{fffd}',
        ] {
            let name = format!("P{ch}lan");
            assert!(hidden(ch));
            assert!(alias(&name, 72).is_none());
            assert_eq!(comparison(&name), comparison("Ｐｌａｎ"));
        }
        assert_eq!(comparison("Cafe\u{301}"), comparison("CAFÉ"));
        assert_eq!(comparison("   项目\u{3000} 12"), "项目 12");
        assert_ne!(comparison("项目 1"), comparison("项目 2"));
    }
}
