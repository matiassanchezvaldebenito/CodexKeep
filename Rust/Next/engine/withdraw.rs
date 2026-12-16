//! Never replay a withdrawal. Absence of a client ID in recent history is
//! not proof of non-delivery: only a user may decide to recover that draft.
use crate::{
    reader::{Reader, Result},
    sync::{Owner, Profile},
};
use serde_json::{json, Value};
use std::collections::HashSet;

#[derive(Clone, PartialEq, Debug)]
pub struct Target {
    pub thread: String,
    pub client: String,
    pub queued: Option<String>,
}

#[derive(PartialEq, Debug)]
pub enum Outcome {
    Removed,
    Absent,
    Queued,
    Uncertain,
}

trait Rpc {
    fn identity(&mut self) -> Result<Owner>;
    fn call(&mut self, method: &str, params: Value) -> Result<Value>;
}
impl Rpc for Reader {
    fn identity(&mut self) -> Result<Owner> {
        Reader::identity(self)
    }
    fn call(&mut self, method: &str, params: Value) -> Result<Value> {
        self.withdrawal_call(method, params)
    }
}

pub fn check(rpc: &mut Reader, profile: &Profile, target: &Target, delete: bool) -> Outcome {
    run(rpc, profile, target, delete).unwrap_or(Outcome::Uncertain)
}

const INVALID: &str = "No se pudo verificar el envío";
const MAX_PAGES: usize = 8;

fn identifier(value: &Value) -> Result<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.trim() == *s)
        .ok_or(INVALID)
}

fn validate_scope(value: &Value, target: &Target) -> Result<()> {
    if !value.is_object()
        || !value["error"].is_null()
        || value
            .get("threadId")
            .is_some_and(|id| id.as_str() != Some(target.thread.as_str()))
    {
        return Err(INVALID);
    }
    Ok(())
}

// Inspect every page even after a match: another row may reuse either ID.
fn queue(rpc: &mut impl Rpc, target: &Target) -> Result<Option<String>> {
    let mut seen = HashSet::new();
    let mut clients = HashSet::new();
    let mut cursors = HashSet::new();
    let mut cursor = None::<String>;
    let mut found = None;
    for _ in 0..MAX_PAGES {
        let page = rpc.call(
            "thread/queue/list",
            json!({"threadId":target.thread,"cursor":cursor}),
        )?;
        validate_scope(&page, target)?;
        for row in page["data"].as_array().ok_or(INVALID)? {
            validate_scope(row, target)?;
            let id = identifier(&row["id"])?;
            let client = identifier(&row["clientUserMessageId"])?;
            if !seen.insert(id.to_owned()) || !clients.insert(client.to_owned()) {
                return Err(INVALID);
            }
            let ours = client == target.client;
            if target
                .queued
                .as_deref()
                .is_some_and(|expected| (id == expected) != ours)
            {
                return Err(INVALID);
            }
            if ours {
                found = Some(id.to_owned());
            }
        }
        if page["nextCursor"].is_null() {
            return Ok(found);
        }
        let next = identifier(&page["nextCursor"])?;
        if !cursors.insert(next.to_owned()) {
            return Err(INVALID);
        }
        cursor = Some(next.to_owned());
    }
    Err(INVALID)
}

fn recent(rpc: &mut impl Rpc, target: &Target) -> Result<()> {
    let page = rpc.call(
        "thread/turns/list",
        json!({
            "threadId":target.thread, "limit":4, "itemsView":"full", "sortDirection":"desc"
        }),
    )?;
    validate_scope(&page, target)?;
    if !page["nextCursor"].is_null() {
        identifier(&page["nextCursor"])?;
    }
    let mut seen = HashSet::new();
    for turn in page["data"].as_array().ok_or(INVALID)? {
        validate_scope(turn, target)?;
        if !seen.insert(identifier(&turn["id"])?) || seen.len() > 4 {
            return Err(INVALID);
        }
        let client = &turn["clientTurnId"];
        if !client.is_null() && identifier(client)? == target.client {
            return Err(INVALID);
        }
        for item in turn["items"].as_array().ok_or(INVALID)? {
            if identifier(&item["type"])? == "userMessage" {
                validate_scope(item, target)?;
                let client = &item["clientId"];
                if !client.is_null() && identifier(client)? == target.client {
                    return Err(INVALID);
                }
            }
        }
    }
    Ok(())
}

fn run(rpc: &mut impl Rpc, profile: &Profile, target: &Target, delete: bool) -> Result<Outcome> {
    let owner = profile.owner.as_ref().ok_or(INVALID)?;
    if owner.0.trim().is_empty()
        || owner.1.trim().is_empty()
        || target.thread.trim().is_empty()
        || target.client.trim().is_empty()
        || target.queued.as_ref().is_some_and(|q| q.trim().is_empty())
        || !profile.ids.contains(&target.thread)
        || &rpc.identity()? != owner
    {
        return Err(INVALID);
    }
    let read = rpc.call(
        "thread/read",
        json!({"threadId":target.thread,"includeTurns":false}),
    )?;
    validate_scope(&read, target)?;
    if identifier(&read["thread"]["id"])? != target.thread {
        return Err(INVALID);
    }
    let found = queue(rpc, target)?;
    recent(rpc, target)?;
    if &rpc.identity()? != owner {
        return Err(INVALID);
    }
    let Some(id) = found else {
        return Ok(Outcome::Absent);
    };
    if !delete {
        return Ok(Outcome::Queued);
    }
    let reply = rpc.call(
        "thread/queue/delete",
        json!({
            "threadId":target.thread,"queuedSubmissionId":id
        }),
    )?;
    validate_scope(&reply, target)?;
    if reply["deleted"] != true
        || reply
            .get("queuedSubmissionId")
            .is_some_and(|q| q.as_str() != Some(id.as_str()))
        || &rpc.identity()? != owner
    {
        return Err(INVALID);
    }
    Ok(Outcome::Removed)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    struct Fake {
        replies: VecDeque<Value>,
        calls: Vec<(String, Value)>,
        identity_checks: usize,
        changed_at: Option<usize>,
    }
    impl Rpc for Fake {
        fn identity(&mut self) -> Result<Owner> {
            self.identity_checks += 1;
            let workspace = if self.changed_at == Some(self.identity_checks) {
                "other"
            } else {
                "space"
            };
            Ok(("user".into(), workspace.into()))
        }
        fn call(&mut self, method: &str, params: Value) -> Result<Value> {
            self.calls.push((method.to_owned(), params));
            self.replies.pop_front().ok_or("offline")
        }
    }
    fn row() -> Value {
        json!({"id":"queued","clientUserMessageId":"client"})
    }
    fn fixture() -> (Fake, Profile, Target) {
        let rpc = Fake {
            replies: [
                json!({"thread":{"id":"thread"}}),
                json!({"data":[row()]}),
                json!({"data":[{"id":"old","items":[]}],"nextCursor":"older"}),
                json!({"deleted":true}),
            ]
            .into(),
            calls: vec![],
            identity_checks: 0,
            changed_at: None,
        };
        let profile = Profile {
            owner: Some(("user".into(), "space".into())),
            home: None,
            ids: vec!["thread".into()],
        };
        let target = Target {
            thread: "thread".into(),
            client: "client".into(),
            queued: Some("queued".into()),
        };
        (rpc, profile, target)
    }
    fn outcome(r: &mut Fake, p: &Profile, t: &Target, delete: bool) -> Outcome {
        run(r, p, t, delete).unwrap_or(Outcome::Uncertain)
    }
    fn deletes(r: &Fake) -> usize {
        r.calls
            .iter()
            .filter(|(m, _)| m == "thread/queue/delete")
            .count()
    }

    #[test]
    #[ignore = "read-only inspection of a dedicated inactive test thread"]
    fn inspect_test_queue_without_changes() -> Result<()> {
        let exe = std::env::var_os("KEEP_TEST_CODEX").ok_or("KEEP_TEST_CODEX")?;
        let thread = std::env::var("KEEP_TEST_THREAD").map_err(|_| "KEEP_TEST_THREAD")?;
        let mut reader = Reader::open(std::path::Path::new(&exe))?;
        let profile = Profile {
            home: None,
            owner: Some(reader.identity()?),
            ids: vec![thread.clone()],
        };
        crate::sync::validate(std::slice::from_ref(&profile))?;
        let target = Target {
            thread,
            client: "codexkeep-synthetic-absent".into(),
            queued: None,
        };
        if check(&mut reader, &profile, &target, false) != Outcome::Absent {
            return Err("No se confirmó la consulta de la cola de ensayo.");
        }
        Ok(())
    }

    #[test]
    fn nullable_turn_error_does_not_block_inspection() {
        let (mut r, p, t) = fixture();
        r.replies[2] =
            json!({"data":[{"id":"prior","status":"completed","error":null,"items":[]}]});
        assert_eq!(outcome(&mut r, &p, &t, false), Outcome::Queued);
        assert_eq!(deletes(&r), 0);
    }
    #[test]
    fn complete_page_walk_and_explicit_delete() {
        let (mut r, p, t) = fixture();
        r.replies.insert(
            1,
            json!({"data":[{"id":"q","clientUserMessageId":"unrelated"}],"nextCursor":"second"}),
        );
        assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Removed);
        assert_eq!(r.calls[2].1["cursor"], "second");
        assert_eq!(r.calls[3].1["limit"], 4);
        assert_eq!(
            r.calls[4].1,
            json!({"threadId":"thread","queuedSubmissionId":"queued"})
        );
        assert_eq!(deletes(&r), 1);
    }

    #[test]
    fn checks_never_submit_and_absence_never_deletes() {
        let (mut r, p, mut t) = fixture();
        t.queued = None;
        assert_eq!(outcome(&mut r, &p, &t, false), Outcome::Queued);
        assert_eq!(deletes(&r), 0);
        let (mut found, _, _) = fixture();
        assert_eq!(outcome(&mut found, &p, &t, true), Outcome::Removed);
        assert_eq!(deletes(&found), 1);
        let (mut r, p, t) = fixture();
        r.replies[1] = json!({"data":[]});
        assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Absent);
        assert_eq!(deletes(&r), 0);
    }

    #[test]
    fn conflicting_rows_bad_scope_and_malformed_pages_prevent_delete() {
        for page in [
            json!({"data":[{"id":"other","clientUserMessageId":"client"}]}),
            json!({"data":[{"id":"queued","clientUserMessageId":"other"}]}),
            json!({"data":[{"id":"queued"}]}),
            json!({"data":[row(),row()]}),
            json!({"data":[row()],"threadId":"wrong"}),
            json!({"data":[row()],"nextCursor":false}),
            json!({"data":{}}),
        ] {
            let (mut r, p, t) = fixture();
            r.replies[1] = page;
            assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
            assert_eq!(deletes(&r), 0);
        }
        let (mut r, p, t) = fixture();
        r.replies
            .insert(1, json!({"data":[row()],"nextCursor":"more"}));
        assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
        assert_eq!(deletes(&r), 0);
    }

    #[test]
    fn never_assume_an_incomplete_queue_is_empty() {
        for repeated in [false, true] {
            let (mut r, p, t) = fixture();
            for n in 0..MAX_PAGES {
                let cursor = if repeated {
                    "same".to_owned()
                } else {
                    n.to_string()
                };
                r.replies.insert(1, json!({"data":[],"nextCursor":cursor}));
            }
            assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
            assert_eq!(r.calls.len(), 1 + if repeated { 2 } else { MAX_PAGES });
            assert_eq!(deletes(&r), 0);
        }
    }

    #[test]
    fn wrong_owner_or_thread_and_started_turns_are_not_withdrawn() {
        for stage in [1, 2] {
            let (mut r, p, t) = fixture();
            r.changed_at = Some(stage);
            assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
            assert_eq!(deletes(&r), 0);
        }
        let (mut r, p, t) = fixture();
        r.replies[0] = json!({"thread":{"id":"wrong"}});
        assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
        assert_eq!(deletes(&r), 0);
        for turn in [
            json!({"id":"new","clientTurnId":"client","items":[]}),
            json!({"id":"new","items":[{"type":"userMessage","clientId":"client"}]}),
            json!({"id":"new","items":null}),
        ] {
            let (mut r, p, t) = fixture();
            r.replies[2] = json!({"data":[turn]});
            assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
            assert_eq!(deletes(&r), 0);
        }
    }

    #[test]
    fn never_retry_a_failed_racing_or_ambiguous_deletion() {
        for result in [
            None,
            Some(json!({"deleted":false})),
            Some(json!({"deleted":"true"})),
        ] {
            let (mut r, p, t) = fixture();
            r.replies.pop_back();
            r.replies.extend(result);
            assert_eq!(outcome(&mut r, &p, &t, true), Outcome::Uncertain);
            assert_eq!(deletes(&r), 1);
        }
    }
}
