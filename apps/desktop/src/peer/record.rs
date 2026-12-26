//! Keep a reviewed system record tied to this host. The UI sees only
//! a fresh, unguessable lookup ID and public card information. The digest
//! is local and ephemeral; never present it as a certificate fingerprint.
use super::*;
use ring::digest::{self, Digest, SHA256};
use zeroize::Zeroizing;

// Keychain supports add-only. On Windows the last check precedes CredWrite,
// which can replace a record created by an external writer in that gap.
#[cfg(target_os = "macos")]
const CREATE_PAIR: &str = "vaultAdd";
#[cfg(not(target_os = "macos"))]
const CREATE_PAIR: &str = "vaultSet";
const READ_FIRST: &str = "请先检查本机保存的配对记录";
const RECHECK: &str = "未核实原配对记录，本次没有更改。请重新检查本机。";

pub(super) struct Record {
    id: String,
    pub(super) form: String,
    content: Digest,
}
impl Record {
    fn new(raw: &str) -> Result<Self> {
        Ok(Self {
            id: token()?,
            form: token()?,
            content: digest::digest(&SHA256, raw.as_bytes()),
        })
    }
    fn unchanged(&self, raw: &str) -> bool {
        self.content.as_ref() == digest::digest(&SHA256, raw.as_bytes()).as_ref()
    }
    pub(super) fn same_as(&self, other: &Record) -> bool {
        self.content.as_ref() == other.content.as_ref()
    }
}

pub(super) enum Change<'a> {
    Save(&'a str),
    Remove(&'a Value),
}

// A failed or ambiguous read is not an empty slot. Keep raw material out
// of the page, public review, errors and readback IDs.
fn parse(mut item: Value) -> Result<Option<Zeroizing<String>>> {
    if item == json!({"missing":true}) {
        return Ok(None);
    }
    let single = item.as_object().is_some_and(|o| o.len() == 1);
    let Some(Value::String(raw)) = item.get_mut("value").map(Value::take) else {
        return Err(READ_FIRST);
    };
    let raw = Zeroizing::new(raw);
    if !single || raw.is_empty() {
        return Err(READ_FIRST);
    }
    Ok(Some(raw))
}

fn public_review(id: &str, cards: Option<(&link::Card, &link::Card)>) -> Result<Value> {
    let Some((mine, other)) = cards else {
        return Ok(json!({"id":id,"mine":null,"other":null}));
    };
    let card =
        |v: &link::Card| -> Result<Value> { Ok(json!({"name":v.name(),"print":v.fingerprint()?})) };
    Ok(json!({"id":id,"mine":card(mine)?,"other":card(other)?}))
}

impl Peer {
    pub(super) fn record_id(&self) -> Option<&str> {
        self.record
            .as_ref()
            .filter(|_| self.idle_for_removal() && self.checked == self.pair.is_some())
            .map(|entry| entry.id.as_str())
    }

    pub(super) fn removal_review(&self) -> Result<Value> {
        let id = self.record_id().ok_or(READ_FIRST)?;
        public_review(
            id,
            self.pair.as_ref().map(|pair| (pair.local(), pair.peer())),
        )
    }

    pub(super) fn restore_pair(&mut self, item: Value) -> Result<()> {
        self.pair = None;
        self.record = None;
        self.checked = false;
        let Some(raw) = parse(item)? else {
            self.pair_unconfirmed = false;
            self.status = "本机尚未配对";
            self.checked = true;
            return Ok(());
        };
        // A stored string that cannot be decoded is a separate user choice.
        // A permission error or malformed system response is never removable.
        self.record = Some(Record::new(&raw)?);
        self.pair_unconfirmed = false;
        self.status = "本机有配对记录，但无法辨认。请先检查版本与系统权限。";
        self.pair = Some(Pair::from_vault(&raw)?);
        self.status = "已恢复配对，接收权限仍然关闭";
        self.checked = true;
        Ok(())
    }

    // Re-read after the review and before the single write. An OS vault may
    // prompt, so recheck the foreground and clock again after it returns.
    // This narrows the external race; the vault has no cross-call transaction.
    pub(super) fn change_record(
        &mut self,
        change: Change<'_>,
        deadline: Instant,
        mut call: impl FnMut(Value) -> Result<Value>,
        eligible: impl Fn() -> bool,
    ) -> Result<()> {
        if !self.idle_for_removal()
            || !eligible()
            || Instant::now() >= deadline
            || self.entered != self.cancel.epoch()
        {
            return Err(CHANGED);
        }
        let next = match change {
            Change::Save(data)
                if self.checked
                    && self.pair.is_none()
                    && self.record.is_none()
                    && !data.is_empty() =>
            {
                Some(Record::new(data)?)
            }
            Change::Remove(proof) if self.removal_review()? == *proof => None,
            _ => return Err(READ_FIRST),
        };
        let read = call(json!({"type":"vaultGet","slot":Pair::slot()})).and_then(parse);
        let valid = match (&self.record, read) {
            (Some(was), Ok(Some(current))) => was.unchanged(&current),
            (None, Ok(None)) => true,
            _ => false,
        };
        if !valid {
            self.stop(true);
            self.status = RECHECK;
            return Err(RECHECK);
        }
        if !eligible()
            || !self
                .cancel
                .commit_record(self.entered, deadline, Instant::now)
        {
            return Err(CHANGED);
        }
        self.stop(matches!(change, Change::Remove(_)));
        self.pair_write(|| {
            call(match change {
                Change::Save(value) => {
                    json!({"type":CREATE_PAIR,"slot":Pair::slot(),"value":value})
                }
                Change::Remove(_) => json!({"type":"vaultForget","slot":Pair::slot()}),
            })
        })?;
        self.record = next;
        Ok(())
    }
}

// No real system record or network operation. The closures below are the
// same pre-read and single handoff used by the desktop adapter.
#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    fn deadline() -> Instant {
        Instant::now() + Duration::from_secs(10)
    }
    const OLD: &str = "unrecognized, first synthetic version";
    const OTHER: &str = "unrecognized, replacement synthetic version";
    fn damaged() -> Result<(Peer, Value)> {
        let mut p = Peer::default();
        assert!(p.restore_pair(json!({"value":OLD})).is_err());
        let proof = p.removal_review()?;
        Ok((p, proof))
    }

    #[test]
    fn review_shows_only_names_and_the_two_correct_public_fingerprints() -> Result<()> {
        let own = Identity::create("同名")?.public();
        let peer = Identity::create("同名")?.public();
        let id = token()?;
        let preview = public_review(&id, Some((&own, &peer)))?;
        assert_eq!(
            preview,
            json!({"id":id,"mine":{"name":"同名","print":own.fingerprint()?},
            "other":{"name":"同名","print":peer.fingerprint()?}})
        );
        assert_ne!(preview, public_review(&id, Some((&peer, &own)))?);
        assert_ne!(preview, public_review(&token()?, Some((&own, &peer)))?);
        Ok(())
    }

    #[test]
    fn only_a_specific_returned_record_exposes_removal() -> Result<()> {
        let mut p = Peer::default();
        assert!(p.removal_review().is_err());
        for read in [
            json!({"missing":true}),
            json!({"value":""}),
            json!({"value":false}),
            json!({"missing":true,"value":OLD}),
            Value::Null,
        ] {
            let _ = p.restore_pair(read);
            assert!(p.removal_review().is_err() && p.state()["recordId"].is_null());
        }
        let (mut p, first) = damaged()?;
        assert_eq!(first["id"], p.state()["recordId"]);
        assert!(first["mine"].is_null() && first["other"].is_null());
        assert!(!p.state().to_string().contains(OLD) && !first.to_string().contains(OLD));
        assert!(p.restore_pair(json!({"value":OLD})).is_err());
        let second = p.removal_review()?;
        assert_ne!(first["id"], second["id"]);
        for proof in [
            first,
            json!({"id":second["id"]}),
            json!({"id":second["id"],"mine":null,"other":"wrong"}),
        ] {
            assert!(
                p.change_record(
                    Change::Remove(&proof),
                    deadline(),
                    |_| panic!("mismatched selection"),
                    || true
                )
                .is_err()
            );
        }
        assert_eq!(second, p.removal_review()?);
        p.stop(true);
        assert!(p.removal_review().is_err());
        Ok(())
    }

    #[test]
    fn failed_refresh_retires_the_old_record_and_remembered_addresses() -> Result<()> {
        for response in [
            Err("refused"),
            Ok(json!({"value":OTHER})),
            Ok(json!({"missing":true})),
        ] {
            let (mut p, proof) = damaged()?;
            p.local = Some(Ipv4Addr::LOCALHOST);
            p.remote = Some(Ipv4Addr::new(127, 0, 0, 2));
            let _ = p.refresh_record(|| response, || true);
            assert!(p.local.is_none() && p.remote.is_none());
            assert!(
                p.change_record(
                    Change::Remove(&proof),
                    deadline(),
                    |_| panic!("retired review"),
                    || true
                )
                .is_err()
            );
        }
        Ok(())
    }

    #[test]
    fn unreadable_records_do_not_bypass_the_post_read_foreground_check() {
        for interrupt in [false, true] {
            let mut p = Peer::default();
            let authority = p.cancel.clone();
            let err = p.refresh_record(
                || {
                    if interrupt {
                        authority.revoke();
                    }
                    Ok(json!({"value":OLD}))
                },
                || interrupt,
            );
            assert!(err.is_err() && p.record_id().is_none() && p.record.is_none());
            assert!(p.removal_review().is_err());
        }
    }

    #[test]
    fn removal_requires_the_same_value_after_the_review() -> Result<()> {
        for reply in [
            Ok(json!({"value":OTHER})),
            Ok(json!({"missing":true})),
            Err("unavailable"),
            Ok(json!({"missing":false,"value":OLD})),
            Ok(json!({"value":null})),
            Ok(json!({"value":OLD})),
        ] {
            let (mut p, proof) = damaged()?;
            let success = reply == Ok(json!({"value":OLD}));
            let mut seen = Vec::new();
            let outcome = p.change_record(
                Change::Remove(&proof),
                deadline(),
                |op| {
                    assert_eq!(op["slot"], Pair::slot());
                    let kind = op["type"].as_str().ok_or(CHANGED)?;
                    seen.push(kind.to_owned());
                    if kind == "vaultGet" {
                        return reply.clone();
                    }
                    assert_eq!(op, json!({"type":"vaultForget","slot":Pair::slot()}));
                    Ok(json!({"ok":true}))
                },
                || true,
            );
            assert_eq!(outcome.is_ok(), success);
            assert_eq!(
                seen.join(","),
                if success {
                    "vaultGet,vaultForget"
                } else {
                    "vaultGet"
                }
            );
            assert!(p.removal_review().is_err() && p.pair.is_none());
            assert_eq!(p.checked, success);
        }
        Ok(())
    }

    #[test]
    fn a_new_pair_never_overwrites_an_observed_record_or_ambiguous_read() -> Result<()> {
        for reply in [
            Ok(json!({"value":OTHER})),
            Err("unavailable"),
            Ok(json!({})),
            Ok(json!({"missing":true})),
        ] {
            let mut p = Peer::default();
            p.restore_pair(json!({"missing":true}))?;
            p.local = Some(Ipv4Addr::LOCALHOST);
            let create = reply == Ok(json!({"missing":true}));
            let mut count = 0;
            let result = p.change_record(
                Change::Save(OLD),
                deadline(),
                |op| {
                    count += 1;
                    assert_eq!(op["slot"], Pair::slot());
                    if op["type"] == "vaultGet" {
                        return reply.clone();
                    }
                    #[cfg(target_os = "macos")]
                    assert_eq!(op["type"], "vaultAdd");
                    #[cfg(not(target_os = "macos"))]
                    assert_eq!(op["type"], "vaultSet");
                    assert_eq!(op["value"], OLD);
                    Ok(json!({"ok":true}))
                },
                || true,
            );
            assert_eq!(result.is_ok(), create);
            assert_eq!(count, if create { 2 } else { 1 });
            assert_eq!(p.checked, create);
            if create {
                assert_eq!(p.local, Some(Ipv4Addr::LOCALHOST));
                assert!(p.record.as_ref().is_some_and(|r| r.unchanged(OLD)));
            }
        }
        Ok(())
    }

    #[test]
    fn neither_write_survives_cancellation_during_the_read() -> Result<()> {
        for save in [true, false] {
            for interrupt in [true, false] {
                let (mut p, proof) = damaged()?;
                if save {
                    p.restore_pair(json!({"missing":true}))?;
                }
                let change = if save {
                    Change::Save(OLD)
                } else {
                    Change::Remove(&proof)
                };
                let stop = p.cancel.clone();
                let live = Cell::new(true);
                let mut reads = 0;
                let result = p.change_record(
                    change,
                    deadline(),
                    |request| {
                        assert_eq!(request["type"], "vaultGet");
                        reads += 1;
                        if interrupt {
                            stop.revoke();
                        } else {
                            live.set(false);
                        }
                        if save {
                            Ok(json!({"missing":true}))
                        } else {
                            Ok(json!({"value":OLD}))
                        }
                    },
                    || live.get(),
                );
                assert!(result.is_err() && !p.pair_unconfirmed);
                assert_eq!(reads, 1);
            }
        }
        Ok(())
    }

    #[test]
    fn lost_remove_reply_cannot_be_replayed_even_with_the_original_token() -> Result<()> {
        let (mut p, proof) = damaged()?;
        let mut written = 0;
        let result = p.change_record(
            Change::Remove(&proof),
            deadline(),
            |request| {
                if request["type"] == "vaultGet" {
                    return Ok(json!({"value":OLD}));
                }
                written += 1;
                Err("not observed")
            },
            || true,
        );
        assert!(result.is_err() && p.pair_unconfirmed && p.record_id().is_none());
        assert_eq!(written, 1);
        p.entered = p.cancel.epoch();
        assert!(
            p.change_record(
                Change::Remove(&proof),
                deadline(),
                |_| panic!("no replay"),
                || true
            )
            .is_err()
        );
        p.restore_pair(json!({"missing":true}))?;
        assert!(p.checked && !p.pair_unconfirmed && p.record_id().is_none());
        Ok(())
    }
}
