//! Only the session-specific GET. A form can request permission or
//! credentials. We expose labels for local comparison, never a reply API.
use super::*;
use serde_json::Value;

const UNAVAILABLE: &str = "无法明确核对这些问题，请在 OpenCode 中查看";
const MAX_BYTES: u64 = 128 * 1024;

/// No host field values, keys, request IDs, metadata, directory, or credentials.
/// Selection stays in the foreground view, not in this transport object.
#[derive(Serialize)]
pub struct Forms {
    fingerprint: String,
    groups: Vec<Group>,
    omitted: usize,
}
impl Forms {
    /// Displayable questions and number of whole forms withheld.
    pub fn counts(&self) -> (usize, usize) {
        (
            self.groups.iter().map(|g| g.fields.len()).sum(),
            self.omitted,
        )
    }
}
#[derive(Serialize)]
struct Group {
    title: String,
    fields: Vec<Field>,
}
#[derive(Serialize)]
struct Field {
    title: String,
    description: Option<String>,
    required: bool,
    custom: bool,
    multi: bool,
    min: usize,
    max: usize,
    choices: Vec<ChoiceLabel>,
}
#[derive(Serialize)]
struct ChoiceLabel {
    label: String,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct OptionWire {
    value: String,
    label: String,
    description: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
struct FieldWire {
    key: String,
    title: String,
    description: Option<String>,
    #[serde(rename = "type")]
    kind: String,
    #[serde(default)]
    hidden: bool,
    #[serde(default)]
    required: bool,
    #[serde(default)]
    custom: bool,
    min_items: Option<usize>,
    max_items: Option<usize>,
    options: Vec<OptionWire>,
}

fn visible(s: &str, limit: usize) -> bool {
    !s.is_empty() && s==s.trim() && s.chars().count()<=limit && !s.chars().any(|c|{
        c.is_control() || matches!(c,'\u{00ad}'|'\u{061c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')
    })
}
// Rendered labels collapse runs of whitespace. Do not present two
// indistinguishable answers, even when their wire values differ.
fn display_key(s: &str) -> String {
    s.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_lowercase()
}
fn caption(s: &Option<String>) -> bool {
    s.as_ref().is_none_or(|v| visible(v, 240))
}

impl FieldWire {
    fn display(self) -> Option<Field> {
        if self.hidden
            || !visible(&self.title, 120)
            || !caption(&self.description)
            || !(1..=12).contains(&self.options.len())
        {
            return None;
        }
        let multi = match self.kind.as_str() {
            "string" if self.min_items.is_none() && self.max_items.is_none() => false,
            "multiselect" => true,
            _ => return None,
        };
        let min = self.min_items.unwrap_or(0).max(usize::from(self.required));
        let max = self
            .max_items
            .unwrap_or(if multi { self.options.len() } else { 1 });
        if max == 0 || max > self.options.len() || min > max {
            return None;
        }
        let mut seen = BTreeSet::new();
        let mut values = BTreeSet::new();
        let mut choices = Vec::new();
        for o in self.options {
            if !visible(&o.label, 100)
                || !visible(&o.value, 256)
                || !caption(&o.description)
                || !seen.insert(display_key(&o.label))
                || !values.insert(o.value)
            {
                return None;
            }
            choices.push(ChoiceLabel {
                label: o.label,
                description: o.description,
            });
        }
        Some(Field {
            title: self.title,
            description: self.description,
            required: self.required,
            custom: self.custom,
            multi,
            min,
            max,
            choices,
        })
    }
}

fn group(mut raw: Value) -> Option<Group> {
    let map = raw.as_object_mut()?;
    if map.keys().any(|k| {
        !matches!(
            k.as_str(),
            "id" | "sessionID" | "title" | "fields" | "metadata"
        )
    }) || map
        .get("metadata")
        .is_some_and(|v| !v.as_object().is_some_and(|m| m.is_empty()))
    {
        return None;
    }
    let title = map.remove("title")?.as_str()?.to_string();
    if !visible(&title, 120) {
        return None;
    }
    let rows: Vec<FieldWire> = serde_json::from_value(map.remove("fields")?).ok()?;
    if !(1..=6).contains(&rows.len()) {
        return None;
    }
    let mut keys = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut fields = Vec::new();
    for row in rows {
        if !visible(&row.key, 120)
            || !keys.insert(row.key.clone())
            || !titles.insert(display_key(&row.title))
        {
            return None;
        }
        fields.push(row.display()?);
    }
    Some(Group { title, fields })
}

fn extract(bytes: &[u8], reference: &str, scope: &str) -> Result<Forms> {
    let mut envelope = crate::response::parse(bytes).ok_or(UNAVAILABLE)?;
    let map = envelope
        .as_object_mut()
        .filter(|v| v.len() == 1)
        .ok_or(UNAVAILABLE)?;
    let Some(Value::Array(rows)) = map.remove("data") else {
        return Err(UNAVAILABLE);
    };
    if rows.len() > 8 {
        return Err(UNAVAILABLE);
    }
    let mut ids = BTreeSet::new();
    let mut titles = BTreeSet::new();
    let mut groups = vec![];
    let mut omitted = 0;
    let mut total = 0;
    for item in rows {
        let id = item["id"].as_str().ok_or(UNAVAILABLE)?;
        if !id.strip_prefix("frm_").is_some_and(|s| token(s, false))
            || !ids.insert(id.to_owned())
            || item["sessionID"] != reference
        {
            return Err(CHANGED);
        }
        let Some(form) = group(item) else {
            omitted += 1;
            continue;
        };
        total += form.fields.len();
        if total > 12 || !titles.insert(display_key(&form.title)) {
            return Err(UNAVAILABLE);
        }
        groups.push(form);
    }
    let fingerprint = format!(
        "{}-{}",
        scope.get(..8).ok_or(CHANGED)?,
        scope.get(32..40).ok_or(CHANGED)?
    );
    Ok(Forms {
        fingerprint,
        groups,
        omitted,
    })
}

/// Explicitly query pending form labels for one task. The session endpoint
/// returns data without a location. Verify the project and directory before
/// and after on one connection. No retry, history, reply or approval.
pub fn read_forms(
    db: &Store,
    task: &Task,
    service: &Service,
    revision: u64,
    password: Option<&str>,
    gate: &Gate,
) -> Result<Forms> {
    let pin = db.task_scope(task)?;
    let check = || {
        if !gate.valid() {
            return Err(CANCEL);
        }
        let (rev, config) = db.settings()?;
        if rev != revision || !config.services.contains(service) || db.task_scope(task)? != pin {
            return Err(CHANGED);
        }
        Ok(())
    };
    check()?;
    let client = Instance::from_task(service, task, pin.as_deref())?;
    let (scope, _) = client.session(pin.as_deref(), password, gate)?;
    check()?;
    let bytes = client.read(
        &format!("/api/session/{}/form", client.reference),
        password,
        gate,
        MAX_BYTES,
    )?;
    let result = extract(&bytes, &client.reference, &scope)?;
    drop(bytes);
    check()?;
    client.session(Some(&scope), password, gate)?;
    check()?;
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn duplicate_fields_are_not_overwritable() {
        let response=br#"{"data":[{"id":"frm_a","sessionID":"ses_other","session\u0049D":"ses_1","fields":[]}]}"#;
        assert!(extract(response, "ses_1", &digest("salt")).is_err());
    }
}

#[cfg(test)]
mod filtering {
    use super::*;
    use serde_json::json;

    #[test]
    fn rendered_titles_also_have_unambiguous_names() {
        let a = json!({"type":"string","key":"one","title":"Choose a color","options":[{"value":"v","label":"Blue"}]});
        let b = json!({"type":"string","key":"two","title":"Choose  A color","options":[{"value":"v2","label":"Red"}]});
        assert!(group(json!({"title":"Test","fields":[a,b]})).is_none());
        let bytes = json!({"data":[
            {"id":"frm_a","sessionID":"ses_1","title":"New   group","fields":[a]},
            {"id":"frm_b","sessionID":"ses_1","title":"new group","fields":[b]}
        ]});
        assert!(extract(bytes.to_string().as_bytes(), "ses_1", &digest("salt")).is_err());
    }
    #[test]
    fn reject_whole_form_for_conditional_external_secret_default_or_ambiguous_choices() {
        for blocked in [
            json!({"hidden":true}),
            json!({"when":[]}),
            json!({"type":"external","url":"https://invalid.example"}),
            json!({"default":"a"}),
            json!({"format":"email"}),
            json!({"type":"password"}),
            json!({"type":"string","pattern":"."}),
            json!({"title":"fake\u{202e}text"}),
            json!({"options":[]}),
            json!({"type":"multiselect","minItems":2,"maxItems":1}),
            json!({"options":[{"value":"a","label":"Yes"},{"value":"b","label":"yes"}]}),
            json!({"options":[{"value":"a","label":"Allow once"},{"value":"b","label":"allow  ONCE"}]}),
            json!({"options":[{"value":"a","label":"Yes"},{"value":"a","label":"No"}]}),
        ] {
            let mut value = json!({"title":"Q","type":"string","options":[{"value":"a","label":"First"}],"key":"fixture"});
            if let (Some(m), Value::Object(v)) = (value.as_object_mut(), blocked) {
                m.extend(v);
            }
            assert!(group(json!({"title":"Form","fields":[value]})).is_none());
        }
        assert!(group(json!({"title":"Test","metadata":{"tool":"unknown"},"fields":[{"title":"Q","type":"string","key":"x","options":[{"value":"1","label":"Yes"}]}]})).is_none());
    }
}
