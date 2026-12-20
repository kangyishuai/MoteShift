//! Read-only workflow rehearsal. All samples and replacement rules are
//! built in. No source text, vault, transport or session handle is an input.
use crate::{
    config::{Preferences, Term},
    services::rewrite_body,
    storage::Result,
    text,
};
use serde_json::{Value, json};

/// Keep the twelve public workflow numbers stable across upgrades.
pub const IDS: [&str; 12] = [
    "W01", "W02", "W03", "W04", "W05", "W06", "W07", "W08", "W09", "W10", "W11", "W12",
];

/// Does this choice have a processing stage after the original transcript?
/// A missing custom prompt must be completed before selecting that stage.
pub fn selectable(id: &str, p: &Preferences) -> bool {
    IDS.contains(&id) && (id != "W12" || !p.custom_prompt.trim().is_empty())
}

fn sample(id: &str) -> Result<(&'static str, &'static str)> {
    match id {
        "W01" => Ok((
            "明天九点再看，今天先别发。",
            "保留原话。只要听写结果时，到草稿就可以停下。",
        )),
        "W02" => Ok((
            "打开轻摇，核对侧边烂。",
            "按明确的词表规则替换。先看改动，原文仍可保留。",
        )),
        "W03" => Ok((
            "这个，嗯，保持原来的超时，先不要改 30 秒。",
            "减少口头语，检查否定、单位和数字有没有变化。",
        )),
        "W04" => Ok((
            "检查启动慢的原因，只记录耗时，不改配置。",
            "分成目标、限制和验收。没说的条件留待确认，不执行任务。",
        )),
        "W05" => Ok((
            "在 rust 里检查轻摇。保留 `rust --version` 和 src/rust/main.rs。",
            "按项目词表校对。保留代码和路径，缩写不确定时请手动检查。",
        )),
        "W06" => Ok((
            "跟大家说一下，周五前不需要提交。",
            "整理为书面语，不补写收件人、金额和时间。",
        )),
        "W07" => Ok((
            "我们再等等，等测试通过后再合并，仅限桌面端。",
            "压缩重复内容，复查范围和前提。",
        )),
        "W08" => Ok((
            "请不要在发布前更新 API v2。",
            "把中文正文译成英文，核对项目名和版本。",
        )),
        "W09" => Ok((
            "Keep the sample_rate field unchanged.",
            "把英文正文译成中文，核对变量名。",
        )),
        "W10" => Ok((
            "先检查配置，然后运行 `cargo test`，记录结果。",
            "分标题和列表。重点核对代码、参数和换行。",
        )),
        "W11" => Ok((
            "周五由小林整理清单。其他事情下次再定。",
            "只提取明确的待办、时间和负责人。不会新建外部任务。",
        )),
        "W12" => Ok((
            "这是一段用于核对处理步骤的示例。",
            "使用设置里保存的自定义要求，只处理另行确认的文字。",
        )),
        _ => Err("未知的听写流程"),
    }
}
fn demonstration(id: &str) -> Vec<Term> {
    let pairs = match id {
        "W02" => [("轻摇", "轻遥"), ("侧边烂", "侧边栏")],
        "W05" => [("rust", "Rust"), ("轻摇", "轻遥")],
        _ => return vec![],
    };
    pairs
        .into_iter()
        .map(|(from, to)| Term {
            source: from.into(),
            replacement: to.into(),
        })
        .collect()
}

/// Return a real local example or the exact request a configured model would
/// receive for a fixed example. No result is fabricated for a model stage.
pub fn preview(id: &str, p: &Preferences) -> Result<Value> {
    let (source, goal) = sample(id)?;
    let terms = demonstration(id);
    let mut item = json!({"id":id,"source":source,"goal":goal,"selectable":selectable(id,p)});
    if id == "W01" {
        item["kind"] = json!("raw");
        item["result"] = json!(source);
    } else if !terms.is_empty() {
        let result = text::replace(source, &terms)?;
        item["kind"] = json!("local");
        item["terms"] = json!(terms);
        item["result"] = json!(result);
        item["changes"] = json!(text::changes(source, &result));
    } else {
        item["kind"] = json!("model");
        let Some(instruction) = text::instruction(id, &p.custom_prompt) else {
            item["status"] = json!("prompt");
            return Ok(item);
        };
        item["instruction"] = json!(instruction);
        if id != "W12" {
            item["requirement"] = json!(text::requirement(id, ""));
        }
        let selected = p
            .selected
            .get("llm")
            .and_then(|key| p.services.iter().find(|s| s.id == *key && s.kind == "llm"));
        let Some(service) = selected else {
            item["status"] = json!("missing");
            return Ok(item);
        };
        item["service"] = json!(service.id);
        if service.transfer_url(p.boundary).is_err() {
            item["status"] = json!("blocked");
            return Ok(item);
        }
        match rewrite_body(service, source, &instruction) {
            Ok(body) => {
                item["status"] = json!("configured");
                item["request"] = json!(body);
            }
            Err(_) => {
                item["status"] = json!("invalid");
            }
        }
    }
    Ok(item)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn configured() -> Preferences {
        let mut p = Preferences {
            custom_prompt: "仅保留两句。".into(),
            ..Default::default()
        };
        let mut s = p.services[0].clone();
        s.id = "local-tidy".into();
        s.kind = "llm".into();
        s.url = "http://127.0.0.1:4099/v1/chat/completions".into();
        s.model = "sample".into();
        p.selected.insert("llm".into(), s.id.clone());
        p.services.push(s);
        p
    }
    #[test]
    fn all_twelve_are_local_examples_and_a_preview_never_becomes_a_submission() -> Result<()> {
        let mut p = configured();
        p.dictionaries.get_mut("默认").ok_or("fixture")?.push(Term {
            source: "轻摇".into(),
            replacement: "private-word".into(),
        });
        p.validate()?;
        let prior = p.clone();
        let mut models = 0;
        for id in IDS {
            let value = preview(id, &p)?;
            assert!(value["selectable"] == true && value["id"] == id);
            assert!(!value.to_string().contains("private-word"));
            assert!(!value.to_string().contains("127.0.0.1"));
            if id != "W12" {
                assert!(!value.to_string().contains("仅保留两句"));
            }
            match id {
                "W01" => assert_eq!(value["result"], value["source"]),
                "W02" => assert_eq!(value["result"], "打开轻遥，核对侧边栏。"),
                "W05" => assert_eq!(
                    value["result"],
                    "在 Rust 里检查轻遥。保留 `rust --version` 和 src/rust/main.rs。"
                ),
                _ => {
                    models += 1;
                    let request = value["request"].as_str().ok_or("missing dry request")?;
                    assert_eq!(
                        request,
                        rewrite_body(
                            &p.services[1],
                            value["source"].as_str().ok_or("missing source")?,
                            &text::instruction(id, &p.custom_prompt).ok_or("missing prompt")?
                        )?
                    );
                    assert!(value["result"].is_null());
                }
            }
        }
        assert_eq!(models, 9);
        assert_eq!(p, prior);
        Ok(())
    }
    #[test]
    fn unavailable_steps_remain_preview_only_with_no_invented_model_reply() -> Result<()> {
        let mut p = Preferences::default();
        assert!(preview("W13", &p).is_err() && !selectable("W12", &p));
        assert_eq!(preview("W12", &p)?["status"], "prompt");
        assert_eq!(preview("W03", &p)?["status"], "missing");
        p = configured();
        p.services[1].model.clear();
        assert_eq!(preview("W03", &p)?["status"], "invalid");
        p.services[1].model = "demo".into();
        p.services[1].url = "https://example.invalid/api".into();
        p.services[1].boundary = crate::config::Boundary::Cloud;
        let blocked = preview("W03", &p)?;
        assert_eq!(blocked["status"], "blocked");
        assert!(blocked.get("request").is_none());
        Ok(())
    }
}
