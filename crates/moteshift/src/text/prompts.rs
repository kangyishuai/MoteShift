//! Literal, single-pass local templates. No environment, shell or file reads.
use crate::{
    config::{Preferences, Prompt},
    storage::Result,
};
use serde::Deserialize;
use serde_json::{Value, json};
use std::collections::BTreeMap;

const STALE: &str = "模板、顺序或操作已变化，请重新选择";
const LENGTH: &str = "展开后的提示词最多 16 KiB，请缩短内容";
const LIMIT: usize = 16384;
enum Part<'a> {
    Text(&'a str),
    Slot(&'a str),
}
fn parse(source: &str) -> Result<Vec<Part<'_>>> {
    if source.trim().is_empty() || source.len() > 8192 || source.contains('\0') {
        return Err("提示词正文不能为空或超过 8 KiB");
    }
    let mut rest = source;
    let mut parts = Vec::new();
    while let Some((left, body)) = rest.split_once("{{") {
        let (key, tail) = body.split_once("}}").ok_or("模板变量缺少结束符")?;
        let name = key.trim();
        if left.contains("}}") || !matches!(name, "text" | "project" | "selection") {
            return Err("只支持 text、project 和 selection 变量，请检查花括号");
        }
        parts.push(Part::Text(left));
        parts.push(Part::Slot(name));
        rest = tail;
    }
    if rest.contains("}}") {
        return Err("模板变量缺少开始符");
    }
    parts.push(Part::Text(rest));
    Ok(parts)
}

/// Distinct fields, in order of first appearance. Resolves no data.
pub fn fields(source: &str) -> Result<Vec<&str>> {
    let mut names = Vec::new();
    for part in parse(source)? {
        if let Part::Slot(name) = part
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    Ok(names)
}

/// Expand explicitly supplied fields once. Unknown, extra, empty and
/// unresolved fields fail. Inserted text is never interpreted again.
pub fn render(source: &str, values: &BTreeMap<String, String>) -> Result<String> {
    let mut output = String::new();
    let mut used = Vec::new();
    for part in parse(source)? {
        let segment = match part {
            Part::Text(text) => text,
            Part::Slot(name) => {
                if !used.contains(&name) {
                    used.push(name);
                }
                values
                    .get(name)
                    .filter(|v| !v.trim().is_empty() && !v.contains('\0') && v.len() <= LIMIT)
                    .ok_or("请补全需要的变量，每项最多 16 KiB")?
            }
        };
        if output.len() + segment.len() > LIMIT {
            return Err(LENGTH);
        }
        output.push_str(segment);
    }
    if used.len() != values.len() {
        return Err("请只填写模板使用的变量");
    }
    Ok(output)
}

/// Preview formatting with fixed examples only. The current draft, selected
/// text, project and history are not available to this function.
pub fn sample(source: &str) -> Result<Value> {
    let names = fields(source)?;
    let mut vars = BTreeMap::new();
    for key in &names {
        let text = match *key {
            "text" => "确认修改范围，再说明验证方法。",
            "project" => "示例项目",
            "selection" => "保留路径 src/main.rs 和参数 --dry-run。",
            _ => return Err(STALE),
        };
        vars.insert(key.to_string(), text.to_owned());
    }
    let mut short = false;
    let body = match render(source, &vars) {
        Ok(v) => v,
        Err(LENGTH) => {
            short = true;
            for (key, v) in &mut vars {
                *v = match key.as_str() {
                    "text" => "T",
                    "project" => "P",
                    _ => "S",
                }
                .to_owned();
            }
            render(source, &vars)?
        }
        Err(e) => return Err(e),
    };
    Ok(json!({"source":source,"fields":names,"values":vars,"body":body,"short":short}))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, tag = "kind", rename_all = "snake_case")]
enum Edit {
    Create {
        item: Prompt,
    },
    Update {
        index: usize,
        original: Prompt,
        item: Prompt,
    },
    Duplicate {
        index: usize,
        original: Prompt,
        item: Prompt,
    },
    Remove {
        index: usize,
        original: Prompt,
    },
    First {
        index: usize,
        original: Prompt,
    },
    Workflow {
        index: usize,
        original: Prompt,
    },
}

fn same(p: &Preferences, index: usize, old: &Prompt) -> Result<()> {
    if p.prompts.get(index) != Some(old) {
        return Err(STALE);
    }
    Ok(())
}

/// Reviewed change to one ordered collection or a detached copy for W12.
pub struct Plan {
    before: Vec<Prompt>,
    custom: String,
    workflow: String,
    after: Vec<Prompt>,
    next_custom: String,
    proof: Value,
}
impl Plan {
    /// Exact local edit and affected positions. No service address or key.
    pub fn proof(&self) -> &Value {
        &self.proof
    }
    /// Refuse a stale collection, a changed W12, or an invalid combination.
    pub fn apply(&self, p: &Preferences) -> Result<Preferences> {
        if self.before != p.prompts || self.custom != p.custom_prompt || self.workflow != p.workflow
        {
            return Err(STALE);
        }
        let mut next = p.clone();
        next.prompts.clone_from(&self.after);
        next.custom_prompt.clone_from(&self.next_custom);
        next.validate()?;
        Ok(next)
    }
}

/// Plan a single local template change. Invalid legacy templates remain
/// removable or editable. A static template can be copied to W12 without
/// changing the default workflow or creating a live link.
pub fn plan(p: &Preferences, edit: &Value) -> Result<Plan> {
    let action: Edit = serde_json::from_value(edit.clone()).map_err(|_| STALE)?;
    let mut next = p.clone();
    let mut workflow = Value::Null;
    let mut names = Vec::new();
    match action {
        Edit::Create { item } => {
            names = fields(&item.text)?.into_iter().map(str::to_owned).collect();
            next.prompts.push(item);
        }
        Edit::Update {
            index,
            original,
            item,
        } => {
            same(p, index, &original)?;
            names = fields(&item.text)?.into_iter().map(str::to_owned).collect();
            next.prompts[index] = item;
        }
        Edit::Duplicate {
            index,
            original,
            item,
        } => {
            same(p, index, &original)?;
            names = fields(&item.text)?.into_iter().map(str::to_owned).collect();
            next.prompts.push(item);
        }
        Edit::Remove { index, original } => {
            same(p, index, &original)?;
            next.prompts.remove(index);
        }
        Edit::First { index, original } => {
            same(p, index, &original)?;
            let v = next.prompts.remove(index);
            next.prompts.insert(0, v);
        }
        Edit::Workflow { index, original } => {
            same(p, index, &original)?;
            if !fields(&original.text)?.is_empty() || original.text.len() > 4096 {
                return Err("W12 只接受不含变量、最多 4 KiB 的固定整理要求");
            }
            next.custom_prompt = original.text;
            let full = super::instruction("W12", &next.custom_prompt).ok_or(STALE)?;
            workflow = json!({"before":p.custom_prompt,"after":next.custom_prompt,"instruction":full,"active":p.workflow=="W12"});
        }
    }
    next.validate()?;
    if next == *p {
        return Err("没有需要保存的变化");
    }
    Ok(Plan {
        proof: json!({"edit":edit,"fields":names,"before":p.prompts.len(),"after":next.prompts.len(),"workflow":workflow}),
        before: p.prompts.clone(),
        custom: p.custom_prompt.clone(),
        workflow: p.workflow.clone(),
        after: next.prompts,
        next_custom: next.custom_prompt,
    })
}
#[cfg(test)]
mod tests;
