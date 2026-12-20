//! Explicit single-project edits and local substitution examples. Neither
//! editing nor testing a list grants permission to use it on a service.
use super::*;
use crate::{config::Preferences, storage::Result};
use serde::Deserialize;
use serde_json::{Value, json};

const CHANGED: &str = "词表、项目或行已变化，请重新核对";
const LIMIT: &str = "每个项目最多 500 条，请减少要加入的内容";
const INVALID: &str = "请核对名称、词条或批量文本格式";

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Edit {
    New {
        name: String,
    },
    Copy {
        name: String,
    },
    Rename {
        name: String,
    },
    Delete {},
    Select {},
    Add {
        term: Term,
    },
    Update {
        index: usize,
        previous: Term,
        term: Term,
    },
    Remove {
        index: usize,
        previous: Term,
    },
    First {
        index: usize,
        previous: Term,
    },
    Append {
        lines: String,
    },
}

fn clean(s: &str) -> bool {
    !s.chars().any(|c|c.is_control()||matches!(c,'\u{ad}'|'\u{61c}'|'\u{180e}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}'))
}
fn term_error(row: &Term) -> Option<&'static str> {
    if row.source.trim().is_empty() || row.source.trim() != row.source {
        Some("原词不能为空或有首尾空白")
    } else if !clean(&row.source) || !clean(&row.replacement) {
        Some("请移除控制字符或隐藏的文本方向标记")
    } else if row.source.len() > 120 || row.replacement.len() > 180 {
        Some("原词最多 120 字节，替换文字最多 180 字节")
    } else if !row.replacement.is_empty() && row.replacement.trim().is_empty() {
        Some("替换文字不能只有空白。只作热词时留空即可")
    } else {
        None
    }
}
fn unique(name: &str, p: &Preferences) -> bool {
    !name.trim().is_empty()
        && name.trim() == name
        && clean(name)
        && name.len() <= 90
        && !p.dictionaries.contains_key(name)
}
fn line_issue(line: usize, why: &str) -> Value {
    json!({"issue":{"line":line,"message":why}})
}

fn append_rows(current: &mut Vec<Term>, text: &str) -> std::result::Result<Vec<Term>, Value> {
    if text.len() > 65536 {
        return Err(line_issue(0, "一次最多粘贴 64 KiB"));
    }
    let mut add = Vec::new();
    for (zero, raw) in text.lines().enumerate() {
        let line = raw.trim();
        if line.is_empty() {
            continue;
        }
        if current.len() + add.len() >= 500 {
            return Err(line_issue(zero + 1, LIMIT));
        }
        let (source, replacement) = match line.split_once("=>") {
            Some((_, after)) if after.trim().is_empty() => {
                return Err(line_issue(zero + 1, "请填写替换文字。只作热词时请去掉箭头"));
            }
            Some((before, after)) => (before.trim(), after.trim()),
            None => (line, ""),
        };
        let row = Term {
            source: source.into(),
            replacement: replacement.into(),
        };
        if let Some(why) = term_error(&row) {
            return Err(line_issue(zero + 1, why));
        }
        if current.iter().chain(&add).any(|v| v.source == source) {
            return Err(line_issue(zero + 1, "原词重复，未覆盖现有词条"));
        }
        add.push(row);
    }
    if add.is_empty() {
        return Err(line_issue(0, "请至少填写一个词条"));
    }
    current.extend(add.iter().cloned());
    Ok(add)
}

/// One checked configuration transition. Only the affected fields reach the
/// preview. A complete checked configuration is produced at save time.
pub struct Plan {
    source: String,
    before: Vec<Term>,
    remove_source: bool,
    next: Option<String>,
    terms: Vec<Term>,
    active: String,
    review: Value,
}
impl Plan {
    /// Review the exact changed entries and their impact on the active list.
    pub fn preview(&self) -> &Value {
        &self.review
    }
    /// The desktop binds the plan to the original revision and applies
    /// this transformation using compare-and-set at the storage boundary.
    pub fn apply(&self, p: &Preferences) -> Result<Preferences> {
        if p.dictionaries.get(&self.source) != Some(&self.before)
            || self.review["used"] != p.dictionary
        {
            return Err(CHANGED);
        }
        let mut result = p.clone();
        if self.remove_source {
            result.dictionaries.remove(&self.source);
        }
        if let Some(name) = &self.next {
            if name != &self.source && result.dictionaries.contains_key(name) {
                return Err(CHANGED);
            }
            result.dictionaries.insert(name.clone(), self.terms.clone());
        }
        result.dictionary = self.active.clone();
        result.validate()?;
        if result == *p {
            return Err("词表没有变化");
        }
        Ok(result)
    }
}

/// Return either a checked edit or a local line issue. No partial append is
/// committed on error. Literal arrows are preserved in the single-row editor.
pub fn prepare(
    p: &Preferences,
    source: &str,
    command: &Value,
) -> Result<std::result::Result<Plan, Value>> {
    let intent: Edit = serde_json::from_value(command.clone()).map_err(|_| INVALID)?;
    let original = p.dictionaries.get(source).ok_or(CHANGED)?;
    let mut active = p.dictionary.clone();
    let mut terms = original.clone();
    let mut next = Some(source.to_string());
    let mut affected = Vec::new();
    let mut old = None;
    let mut from = None;
    let matched = |index: usize, prior: &Term| {
        if original.get(index) == Some(prior) {
            Ok(())
        } else {
            Err(CHANGED)
        }
    };
    let remove_source = matches!(intent, Edit::Delete {} | Edit::Rename { .. });
    match intent {
        Edit::New { ref name } | Edit::Copy { ref name } | Edit::Rename { ref name } => {
            if !unique(name, p) {
                return Err("请填写不同的项目名，最多 90 字节，不含首尾空白或控制字符");
            }
            next = Some(name.clone());
            if matches!(intent, Edit::New { .. }) {
                terms.clear();
            }
            if matches!(intent, Edit::Rename { .. }) && active == source {
                active = name.clone();
            }
        }
        Edit::Select {} => active = source.to_owned(),
        Edit::Delete {} => {
            if source == active || p.dictionaries.len() <= 1 {
                return Err("请先启用另一个词表，再删除此项目");
            }
            terms.clear();
            next = None;
        }
        Edit::Add { term } => {
            if let Some(why) = term_error(&term) {
                return Err(why);
            }
            if terms.len() >= 500 {
                return Err(LIMIT);
            }
            terms.push(term.clone());
            affected.push(term);
        }
        Edit::Update {
            index,
            previous,
            term,
        } => {
            matched(index, &previous)?;
            if let Some(why) = term_error(&term) {
                return Err(why);
            }
            terms[index] = term.clone();
            old = Some(previous);
            from = Some(index);
            affected.push(term);
        }
        Edit::Remove { index, previous } => {
            matched(index, &previous)?;
            terms.remove(index);
            old = Some(previous);
            from = Some(index);
        }
        Edit::First { index, previous } => {
            matched(index, &previous)?;
            terms.remove(index);
            terms.insert(0, previous.clone());
            affected.push(previous);
            from = Some(index);
        }
        Edit::Append { lines } => match append_rows(&mut terms, &lines) {
            Ok(rows) => affected = rows,
            Err(issue) => return Ok(Err(issue)),
        },
    }
    let review = json!({"kind":command["kind"],"source":source,"name":next,"used":p.dictionary,"active":active,
        "before":original.len(),"after":terms.len(),"from":from,"old":old,"rows":affected});
    let plan = Plan {
        source: source.to_string(),
        before: original.clone(),
        remove_source,
        next,
        terms,
        active,
        review,
    };
    plan.apply(p)?;
    Ok(Ok(plan))
}

/// Test only the supplied text against one saved project with production
/// replacement rules. No session draft, history or processing route is used.
pub fn test_phrase(p: &Preferences, project: &str, sample: &str) -> Result<Value> {
    let terms = p.dictionaries.get(project).ok_or(CHANGED)?;
    if sample.trim().is_empty() || sample.contains('\0') || sample.len() > 16384 {
        return Err("请输入 1 至 16384 字节的示例，不要粘贴敏感内容");
    }
    let output = replace(sample, terms)?;
    Ok(json!({"project":project,"text":output,"changes":changes(sample,&output)}))
}

#[cfg(test)]
mod tests;
