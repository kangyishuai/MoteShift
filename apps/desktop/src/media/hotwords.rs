//! Optional one-take vocabulary. A general checkbox or a previously
//! approved list is never permission for another recording or retry.
use super::*;
use moteshift::{config::Fields, services::check_terms};

const STALE: &str = "本次热词或目标已变化，请重新选择热词";
const HOLD: Duration = Duration::from_secs(60);

pub(super) struct Review {
    token: String,
    view: u64,
    revision: u64,
    destination: u64,
    generation: u64,
    permit: Arc<Permit>,
    until: Instant,
    snapshot: Value,
}
impl Review {
    fn valid(&self, s: &Session, destination: u64) -> bool {
        self.view == s.view
            && self.revision == s.revision
            && self.destination == destination
            && s.inventory.unchanged(self.generation)
            && !s.private_context()
            && !self.permit.stopped()
            && Instant::now() < self.until
    }
}
impl Drop for Review {
    fn drop(&mut self) {
        self.permit.stop();
    }
}

pub(super) fn take_key(r: &Value) -> Value {
    json!({"type":r["type"],"job":r["job"],"attempt":r["attempt"],"revision":r["revision"],
        "service":r["service"],"destination":r["destination"],"input":r["input"],"inputName":r["inputName"],
        "list":r["list"],"tap":r["tap"]})
}

fn words(s: &Session, service: &Service, ids: &Value) -> Result<Vec<String>> {
    let indices = ids
        .as_array()
        .filter(|a| (1..=100).contains(&a.len()))
        .ok_or("请选 1 至 100 个热词")?;
    let p = &s.preferences;
    let entries = p.dictionaries.get(&p.dictionary).ok_or(STALE)?;
    let mut prior = None;
    let mut selected = Vec::with_capacity(indices.len());
    for raw in indices {
        let index = raw
            .as_u64()
            .and_then(|n| usize::try_from(n).ok())
            .ok_or(STALE)?;
        if prior.is_some_and(|v| v >= index) {
            return Err(STALE);
        }
        let source = &entries.get(index).ok_or(STALE)?.source;
        selected.push(source.clone());
        prior = Some(index);
    }
    let fields = service
        .mapping
        .clone()
        .unwrap_or_else(|| Fields::standard("asr"));
    fields.check("asr")?;
    check_terms(&fields, &selected)?;
    Ok(selected)
}

impl Media {
    pub(super) fn words_deadline(&self) -> Option<Instant> {
        self.word_review.as_ref().map(|v| v.until)
    }
    pub(super) fn expire_words(&mut self, s: &Session) {
        let dest = self.destination_number();
        self.word_review.take_if(|v| !v.valid(s, dest));
    }
    pub(super) fn forget_service_words(&mut self, id: &str) {
        self.word_review
            .take_if(|p| p.snapshot["service"]["id"] == id);
    }
    pub(super) fn valid_words(&self, s: &Session, token: &Value, take: &Value) -> bool {
        self.word_review.as_ref().is_some_and(|p| {
            token == &p.token
                && p.snapshot["take"] == take_key(take)
                && p.valid(s, self.destination_number())
        })
    }
    pub fn drop_words(&mut self, r: &Value) {
        self.word_review.take_if(|p| p.token == r["token"]);
    }
    pub fn review_words(&mut self, s: &Session, r: &Value) -> Result<Value> {
        Self::require_front(s)?;
        self.prepare_words(s, r)
    }
    pub(super) fn prepare_words(&mut self, s: &Session, r: &Value) -> Result<Value> {
        self.word_review = None;
        let take = &r["take"];
        let dest = self.destination_number();
        if s.private_context()
            || self.capture.is_some()
            || r["project"] != s.preferences.dictionary
            || take["revision"] != s.revision
            || s.store.settings()?.0 != s.revision
            || take["destination"].as_str().and_then(|v| v.parse().ok()) != Some(dest)
            || !matches!(
                take["type"].as_str(),
                Some("voice_start" | "voice_retake" | "voice_retry")
            )
        {
            return Err(STALE);
        }
        let service = self.audio_service(s, take)?;
        let selected = words(s, &service, &r["indices"])?;
        let size = selected.join(",").len();
        let field = service
            .mapping
            .as_ref()
            .map_or("hotwords", |m| m.hints.as_str());
        let snapshot = json!({"take":take_key(take),"service":service,"project":s.preferences.dictionary,
            "words":selected,"indices":r["indices"],"bytes":size,"field":field});
        let token = format!("{:016x}{:016x}", local_ref()?, local_ref()?);
        let grant = Review {
            permit: self
                .gate
                .arm_review(self.entered, &token, "@hotwords", &service.id),
            view: s.view,
            revision: s.revision,
            generation: s.inventory.stamp(),
            destination: dest,
            until: Instant::now() + HOLD,
            token,
            snapshot,
        };
        if !grant.valid(s, dest) {
            return Err(STALE);
        }
        let answer = json!({"token":grant.token,"review":grant.snapshot,"remaining":60000});
        self.word_review = Some(grant);
        Ok(answer)
    }
    pub(super) fn audio_target(
        &mut self,
        s: &Session,
        r: &Value,
    ) -> Result<(Service, Vec<String>)> {
        if r["terms"] != true {
            if r.get("terms").is_some_and(|v| v != false) || r.get("wordReview").is_some() {
                return Err(STALE);
            }
            self.word_review = None;
            return Ok((self.audio_service(s, r)?, vec![]));
        }
        let approved = &r["wordReview"];
        let pending = self
            .word_review
            .take_if(|h| approved["token"] == h.token)
            .ok_or(STALE)?;
        let service = self.audio_service(s, r)?;
        let preview = &pending.snapshot;
        if r["confirmed"] != true
            || approved["review"] != *preview
            || preview["take"] != take_key(r)
            || preview["service"] != json!(service)
            || preview["project"] != s.preferences.dictionary
            || !pending.valid(s, self.destination_number())
            || s.store.settings()?.0 != s.revision
        {
            return Err(STALE);
        }
        let selected = words(s, &service, &preview["indices"])?;
        if json!(selected) != preview["words"] || !pending.valid(s, self.destination_number()) {
            return Err(STALE);
        }
        Ok((service, selected))
    }
}

#[cfg(test)]
mod tests;
