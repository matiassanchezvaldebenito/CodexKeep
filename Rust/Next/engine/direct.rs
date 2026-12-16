//! Opt-in only. Use a dedicated App Server connection for ONE persisted Request.
//! Never reconnect, replay, start a new thread or fall back to the Desktop queue.
//! The adapter must keep its response/event pump running during call(), including
//! before turn/start returns. Buffer early events and match thread + turn + epoch.
//! Route approvals to the user, never accept a permission on their behalf.
//! Drop the dedicated connection on any unsuccessful start, including a rejected
//! resume (another writer). Uncertain requires manual reconciliation, not a retry.
//! On Started keep the connection until a confirmed terminal event, then release
//! and drop it. An interrupt acknowledgement is NOT a terminal event.

use crate::{
    outbox::Request,
    reader::Result,
    sync::{Owner, Profile},
};
use serde_json::{json, Value};

pub trait Rpc {
    /// Unique per child lifetime, never reused after disconnect or account change.
    fn connection_id(&self) -> u64;
    fn identity(&mut self) -> Result<Owner>;
    /// One request, one correlated result. No retries or reconnects.
    fn call(&mut self, method: &str, params: Value) -> Result<Value>;
}

pub enum Start {
    Started(Active),
    NotSent,
    WrongOwner,
    Uncertain,
}

// A client cannot construct or clone a token for another writer's turn.
pub struct Active {
    owner: Owner,
    epoch: u64,
    thread: String,
    client: String,
    turn: String,
    initially_finished: bool,
    interrupt_requested: bool,
}

impl Active {
    pub fn initially_finished(&self) -> bool {
        self.initially_finished
    }
    pub fn interrupt_attempted(&self) -> bool {
        self.interrupt_requested
    }
    pub fn thread(&self) -> &str {
        &self.thread
    }
    pub fn turn(&self) -> &str {
        &self.turn
    }
    pub fn client(&self) -> &str {
        &self.client
    }
}

fn verified(rpc: &mut impl Rpc, epoch: u64, owner: &Owner) -> bool {
    rpc.connection_id() == epoch
        && rpc.identity().as_ref() == Ok(owner)
        && rpc.connection_id() == epoch
}

fn same_thread(reply: &Value, thread: &str) -> bool {
    let t = &reply["thread"];
    reply.get("error").is_none()
        && t["id"] == thread
        && t["ephemeral"] == false
        && t["parentThreadId"].is_null()
        && t["attachedToThreadId"].is_null()
}

fn queue_clear(rpc: &mut impl Rpc, id: &str) -> bool {
    rpc.call("thread/queue/list", json!({"threadId":id}))
        .is_ok_and(|v| {
            v.get("error").is_none()
                && v["nextCursor"].is_null()
                && v["data"].as_array().is_some_and(Vec::is_empty)
        })
}

fn can_start(rpc: &mut impl Rpc, req: &Request) -> bool {
    if !queue_clear(rpc, &req.thread) {
        return false;
    }
    let Ok(page) = rpc.call(
        "thread/turns/list",
        json!({
            "threadId":req.thread, "itemsView":"full", "sortDirection":"desc", "limit":4
        }),
    ) else {
        return false;
    };
    let Some(turns) = page["data"].as_array() else {
        return false;
    };
    if page.get("error").is_some()
        || turns.iter().any(|t| {
            t["clientTurnId"] == req.client
                || t["items"].as_array().is_none_or(|items| {
                    items
                        .iter()
                        .any(|i| i["type"] == "userMessage" && i["clientId"] == req.client)
                })
        })
    {
        return false;
    }
    if let Some(expected) = &req.follow_up_to {
        return !expected.is_empty()
            && turns
                .first()
                .is_some_and(|t| t["id"] == expected.as_str() && t["status"] == "completed");
    }
    match turns.first() {
        None => page["nextCursor"].is_null(),
        Some(t) => match t["status"].as_str() {
            Some("completed" | "failed") => true,
            Some("interrupted") => !t["completedAt"].is_null(),
            _ => false,
        },
    }
}

pub fn start(rpc: &mut impl Rpc, profile: &Profile, req: &Request) -> Start {
    let epoch = rpc.connection_id();
    if profile.owner.as_ref() != Some(&req.owner)
        || req.owner.0.trim().is_empty()
        || req.owner.1.trim().is_empty()
        || !profile.ids.contains(&req.thread)
        || !verified(rpc, epoch, &req.owner)
    {
        return Start::WrongOwner;
    }
    if !req.direct
        || req.thread.trim().is_empty()
        || req.client.trim().is_empty()
        || (req.text.trim().is_empty() && req.files.is_empty())
        || crate::attachments::validate(&req.files).is_err()
    {
        return Start::NotSent;
    }
    let id = &req.thread;
    let Ok(read) = rpc.call("thread/read", json!({"threadId":id,"includeTurns":false})) else {
        return Start::NotSent;
    };
    // "notLoaded" is local to this server. Only a successful resume obtains
    // a writer. A refusal is never an invitation to force ownership.
    if !same_thread(&read, id)
        || !matches!(
            read["thread"]["status"]["type"].as_str(),
            Some("idle" | "notLoaded")
        )
        || !queue_clear(rpc, id)
    {
        return Start::NotSent;
    }
    if !verified(rpc, epoch, &req.owner) {
        return Start::WrongOwner;
    }
    let Ok(resumed) = rpc.call("thread/resume", json!({"threadId":id,"excludeTurns":true})) else {
        return Start::NotSent;
    };
    if !same_thread(&resumed, id) || resumed["thread"]["status"]["type"] != "idle" {
        // Do not unsubscribe an unverified thread. Caller drops the dedicated child.
        return Start::NotSent;
    }
    let outcome = submit(rpc, epoch, req, &resumed);
    if matches!(outcome, Start::NotSent) && verified(rpc, epoch, &req.owner) {
        let _ = unsubscribe(rpc, id);
    }
    outcome
}

fn submit(rpc: &mut impl Rpc, epoch: u64, req: &Request, resumed: &Value) -> Start {
    if !verified(rpc, epoch, &req.owner) {
        return Start::WrongOwner;
    }
    // Overrides can affect subsequent turns. Never change the existing policy.
    let sandbox = &resumed["sandbox"];
    if resumed["approvalsReviewer"] != "user"
        || !matches!(
            resumed["approvalPolicy"].as_str(),
            Some("untrusted" | "on-request")
        )
        || !matches!(
            sandbox["type"].as_str(),
            Some("readOnly" | "workspaceWrite")
        )
        || sandbox
            .get("networkAccess")
            .is_some_and(|v| v.as_bool() != Some(false))
    {
        return Start::NotSent;
    }
    let mut params = req.params();
    if crate::clipboard_files::expand(&mut params["input"]).is_err()
        || !can_start(rpc, req)
        || crate::attachments::validate(&req.files).is_err()
    {
        return Start::NotSent;
    }
    if !verified(rpc, epoch, &req.owner) {
        return Start::WrongOwner;
    }
    // From here every ambiguous response must leave the durable pending intact.
    let Ok(reply) = rpc.call("turn/start", params) else {
        return Start::Uncertain;
    };
    let turn = &reply["turn"];
    let Some(id) = turn["id"].as_str().filter(|v| !v.trim().is_empty()) else {
        return Start::Uncertain;
    };
    if reply.get("error").is_some()
        || reply
            .get("threadId")
            .is_some_and(|t| t.as_str() != Some(req.thread.as_str()))
        || turn
            .get("threadId")
            .is_some_and(|t| t.as_str() != Some(req.thread.as_str()))
        || (!turn["clientTurnId"].is_null() && turn["clientTurnId"] != req.client)
        || turn["items"].as_array().is_none_or(|items| {
            items.iter().any(|i| {
                i["type"] == "userMessage"
                    && !i["clientId"].is_null()
                    && i["clientId"] != req.client
            })
        })
        || !matches!(
            turn["status"].as_str(),
            Some("inProgress" | "completed" | "failed" | "interrupted")
        )
        || !verified(rpc, epoch, &req.owner)
    {
        return Start::Uncertain;
    }
    Start::Started(Active {
        owner: req.owner.clone(),
        epoch,
        thread: req.thread.clone(),
        client: req.client.clone(),
        turn: id.into(),
        initially_finished: terminal_status(turn) == Ok(true),
        interrupt_requested: false,
    })
}

const UNKNOWN: &str = "No se confirmó el estado del turno directo";

fn terminal_status(turn: &Value) -> Result<bool> {
    let end = &turn["completedAt"];
    if !end.is_null() && !end.as_i64().is_some_and(|n| n >= 0) {
        return Err(UNKNOWN);
    }
    match turn["status"].as_str() {
        Some("completed" | "failed") => Ok(true),
        Some("interrupted") if !end.is_null() => Ok(true),
        Some("inProgress") if end.is_null() => Ok(false),
        _ => Err(UNKNOWN),
    }
}

/// Single fallback sample. The caller schedules it (every 15 s) and bounds
/// consecutive failures. This never fetches message bodies or changes a turn.
pub fn finished(rpc: &mut impl Rpc, active: &Active) -> Result<bool> {
    if active.initially_finished() {
        return Ok(true);
    }
    if !verified(rpc, active.epoch, &active.owner) {
        return Err(UNKNOWN);
    }
    let page = rpc.call(
        "thread/turns/list",
        json!({
            "threadId":active.thread, "limit":4, "sortDirection":"desc", "itemsView":"notLoaded"
        }),
    )?;
    if !verified(rpc, active.epoch, &active.owner)
        || page.get("error").is_some()
        || page
            .get("threadId")
            .is_some_and(|id| id.as_str() != Some(active.thread()))
    {
        return Err(UNKNOWN);
    }
    let turns = page["data"].as_array().ok_or(UNKNOWN)?;
    if turns.len() > 4 {
        return Err(UNKNOWN);
    }
    let mut matched = None;
    for t in turns {
        let id = t["id"]
            .as_str()
            .filter(|s| !s.trim().is_empty())
            .ok_or(UNKNOWN)?;
        let client = &t["clientTurnId"];
        if t.get("threadId")
            .is_some_and(|v| v.as_str() != Some(active.thread()))
            || !t["items"].as_array().is_some_and(Vec::is_empty)
            || (!client.is_null() && !client.is_string())
        {
            return Err(UNKNOWN);
        }
        if id != active.turn() {
            if client == active.client() {
                return Err(UNKNOWN);
            }
            continue;
        }
        if matched.is_some() || (!client.is_null() && client != active.client()) {
            return Err(UNKNOWN);
        }
        matched = Some(terminal_status(t)?);
    }
    matched.ok_or(UNKNOWN)
}

pub fn interrupt(rpc: &mut impl Rpc, profile: &Profile, active: &mut Active) -> Result<()> {
    const ERROR: &str = "No se confirmó la interrupción del turno directo";
    if active.initially_finished
        || active.interrupt_requested
        || profile.owner.as_ref() != Some(&active.owner)
        || !profile.ids.contains(&active.thread)
        || !verified(rpc, active.epoch, &active.owner)
    {
        return Err(ERROR);
    }
    let read = rpc.call(
        "thread/read",
        json!({"threadId":active.thread,"includeTurns":false}),
    )?;
    if !same_thread(&read, &active.thread)
        || read["thread"]["status"]["type"] != "active"
        || !verified(rpc, active.epoch, &active.owner)
    {
        return Err(ERROR);
    }
    active.interrupt_requested = true;
    let reply = rpc.call(
        "turn/interrupt",
        json!({"threadId":active.thread,"turnId":active.turn}),
    )?;
    if !reply.is_object()
        || reply.get("error").is_some()
        || !verified(rpc, active.epoch, &active.owner)
    {
        return Err(ERROR);
    }
    Ok(())
}

fn unsubscribe(rpc: &mut impl Rpc, id: &str) -> Result<()> {
    let result = rpc.call("thread/unsubscribe", json!({"threadId":id}))?;
    if !matches!(
        result["status"].as_str(),
        Some("unsubscribed" | "notLoaded" | "notSubscribed")
    ) {
        return Err("No se confirmó la liberación del hilo");
    }
    Ok(())
}

/// Only after a confirmed terminal status. Unsubscribe can precede actual writer
/// release, so dispose the dedicated child before handing this thread back.
pub fn release(rpc: &mut impl Rpc, active: Active) -> Result<()> {
    if !verified(rpc, active.epoch, &active.owner) {
        return Err("Cambió la sesión");
    }
    unsubscribe(rpc, &active.thread)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fake {
        epoch: u64,
        owner: Owner,
        status: &'static str,
        resume: Result<Value>,
        turn: Result<Value>,
        queue: Value,
        latest: Value,
        calls: Vec<(String, Value)>,
    }
    impl Rpc for Fake {
        fn connection_id(&self) -> u64 {
            self.epoch
        }
        fn identity(&mut self) -> Result<Owner> {
            Ok(self.owner.clone())
        }
        fn call(&mut self, method: &str, params: Value) -> Result<Value> {
            assert_eq!(params["threadId"], "thread");
            for key in [
                "approvalPolicy",
                "approvalsReviewer",
                "sandbox",
                "sandboxPolicy",
                "config",
            ] {
                assert!(params.get(key).is_none());
            }
            self.calls.push((method.into(), params));
            match method {
                "thread/read" => Ok(
                    json!({"thread":{"id":"thread","ephemeral":false,"status":{"type":self.status}}}),
                ),
                "thread/queue/list" => Ok(self.queue.clone()),
                "thread/turns/list" => Ok(self.latest.clone()),
                "thread/resume" => self.resume.clone(),
                "turn/start" => self.turn.clone(),
                "turn/interrupt" => Ok(json!({})),
                "thread/unsubscribe" => Ok(json!({"status":"unsubscribed"})),
                _ => panic!("unexpected RPC"),
            }
        }
    }
    impl Fake {
        fn count(&self, method: &str) -> usize {
            self.calls.iter().filter(|(m, _)| m == method).count()
        }
    }
    fn fixture() -> (Fake, Profile, Request) {
        let owner: Owner = ("user".into(), "space".into());
        let rpc = Fake {
            epoch: 1,
            owner: owner.clone(),
            status: "notLoaded",
            resume: Ok(json!({
                "thread":{"id":"thread","ephemeral":false,"status":{"type":"idle"}},
                "approvalPolicy":"on-request","approvalsReviewer":"user",
                "sandbox":{"type":"workspaceWrite","networkAccess":false}
            })),
            turn: Ok(
                json!({"turn":{"id":"turn","items":[],"status":"inProgress","clientTurnId":"client"}}),
            ),
            queue: json!({"data":[]}),
            latest: json!({"data":[]}),
            calls: vec![],
        };
        let profile = Profile {
            home: None,
            ids: vec!["thread".into()],
            owner: Some(owner.clone()),
        };
        let req = Request {
            direct: true,
            thread: "thread".into(),
            client: "client".into(),
            text: "hello".into(),
            files: vec![],
            owner,
            follow_up_to: None,
        };
        (rpc, profile, req)
    }

    #[test]
    fn terminal_start_needs_no_poll_or_interrupt() {
        for status in ["completed", "failed", "interrupted"] {
            let (mut r, p, q) = fixture();
            r.turn = Ok(json!({"turn":{"id":"turn","status":status,"items":[],"completedAt":42}}));
            let Start::Started(mut active) = start(&mut r, &p, &q) else {
                panic!()
            };
            assert!(active.initially_finished());
            let count = r.calls.len();
            assert_eq!(finished(&mut r, &active), Ok(true));
            assert!(interrupt(&mut r, &p, &mut active).is_err());
            assert!(!active.interrupt_attempted());
            assert_eq!(r.calls.len(), count);
        }
    }

    #[test]
    fn fallback_matches_exact_turn_and_keeps_missing_or_ambiguous_status_unknown() {
        let (mut r, p, q) = fixture();
        let Start::Started(active) = start(&mut r, &p, &q) else {
            panic!()
        };
        assert!(!active.initially_finished());
        let mut t = json!({"id":"turn","items":[],"status":"inProgress","clientTurnId":"client"});
        r.latest = json!({"data":[t]});
        assert_eq!(finished(&mut r, &active), Ok(false));
        assert_eq!(r.calls.last().unwrap().1["itemsView"], "notLoaded");
        t["status"] = json!("interrupted");
        r.latest = json!({"data":[t]});
        assert!(finished(&mut r, &active).is_err());
        t["completedAt"] = json!(42);
        let other = json!({"id":"other","items":[],"status":"inProgress"});
        r.latest = json!({"data":[other,t]});
        assert_eq!(finished(&mut r, &active), Ok(true));
        for bad in [
            json!({"data":[other]}),
            json!({"data":[t,t]}),
            json!({"data":[t,{"id":"other","items":[],"clientTurnId":"client","status":"completed"}]}),
            json!({"data":[{"id":"turn","items":[],"clientTurnId":"wrong","status":"completed"}]}),
            json!({"data":[{"id":"turn","items":[],"status":"unknown"}]}),
            json!({"data":[{"id":"turn","items":[],"status":"inProgress","completedAt":42}]}),
            json!({"threadId":"wrong","data":[t]}),
        ] {
            r.latest = bad;
            assert!(finished(&mut r, &active).is_err());
        }
        r.latest = json!({"data":[t]});
        r.epoch += 1;
        assert!(finished(&mut r, &active).is_err());
        assert_eq!(r.count("turn/start"), 1);
    }

    #[test]
    fn only_the_confirmed_direct_turn_can_be_interrupted_once() {
        let (mut r, p, q) = fixture();
        let Start::Started(mut active) = start(&mut r, &p, &q) else {
            panic!()
        };
        assert_eq!(
            (active.thread(), active.turn(), active.client()),
            ("thread", "turn", "client")
        );
        assert_eq!(r.calls.last().unwrap().1, q.params());
        r.status = "active";
        assert!(!active.interrupt_attempted());
        interrupt(&mut r, &p, &mut active).unwrap();
        assert!(active.interrupt_attempted());
        assert_eq!(
            r.calls.last().unwrap().1,
            json!({"threadId":"thread","turnId":"turn"})
        );
        assert!(interrupt(&mut r, &p, &mut active).is_err());
        assert_eq!(r.count("turn/interrupt"), 1);
        r.status = "idle";
        release(&mut r, active).unwrap();
        assert_eq!(r.count("thread/unsubscribe"), 1);
    }

    #[test]
    fn wrong_account_busy_thread_or_external_writer_never_start() {
        let (mut r, p, q) = fixture();
        r.owner.1 = "other".into();
        assert!(matches!(start(&mut r, &p, &q), Start::WrongOwner));
        assert!(r.calls.is_empty());
        r.owner = q.owner.clone();
        r.status = "active";
        assert!(matches!(start(&mut r, &p, &q), Start::NotSent));
        r.status = "idle";
        r.queue = json!({"data":[{"id":"external"}]});
        assert!(matches!(start(&mut r, &p, &q), Start::NotSent));
        assert_eq!(r.count("thread/resume"), 0);
        r.queue = json!({"data":[]});
        r.resume = Err("already has an active writer");
        assert!(matches!(start(&mut r, &p, &q), Start::NotSent));
        assert_eq!(r.count("thread/resume"), 1);
        assert_eq!(r.count("thread/unsubscribe"), 0);
        assert_eq!(r.count("turn/start"), 0);
    }

    #[test]
    fn incompatible_inherited_controls_release_without_start() {
        for (field, value) in [
            ("approvalPolicy", json!("never")),
            ("approvalsReviewer", json!("auto_review")),
            ("approvalsReviewer", Value::Null),
            ("sandbox", json!({"type":"dangerFullAccess"})),
            ("sandbox", json!({"type":"externalSandbox"})),
            ("sandbox", json!({"type":"readOnly","networkAccess":true})),
        ] {
            let (mut r, p, q) = fixture();
            r.resume.as_mut().unwrap()[field] = value;
            assert!(matches!(start(&mut r, &p, &q), Start::NotSent));
            assert_eq!(r.count("turn/start"), 0);
            assert_eq!(r.count("thread/unsubscribe"), 1);
        }
    }

    #[test]
    fn ambiguous_response_never_replays_or_adopts_another_turn() {
        for reply in [
            Err("disconnected"),
            Ok(json!({"turn":{"status":"inProgress","items":[]}})),
            Ok(
                json!({"turn":{"id":"turn","status":"inProgress","items":[],"clientTurnId":"other"}}),
            ),
        ] {
            let (mut r, p, q) = fixture();
            r.turn = reply;
            assert!(matches!(start(&mut r, &p, &q), Start::Uncertain));
            assert_eq!(r.count("turn/start"), 1);
            assert_eq!(r.count("thread/unsubscribe"), 0);
        }
    }

    #[test]
    fn follow_up_requires_a_matching_completed_predecessor() {
        for (id, status, allowed) in [
            ("a", "completed", true),
            ("b", "completed", false),
            ("a", "inProgress", false),
        ] {
            let (mut r, p, mut q) = fixture();
            q.follow_up_to = Some("a".into());
            r.latest = json!({"data":[{"id":id,"status":status,"items":[]}]});
            assert_eq!(matches!(start(&mut r, &p, &q), Start::Started(_)), allowed);
        }
    }

    #[test]
    fn switched_identity_or_replaced_connection_cannot_interrupt() {
        let (mut r, p, q) = fixture();
        let Start::Started(mut active) = start(&mut r, &p, &q) else {
            panic!()
        };
        r.status = "active";
        r.owner.0 = "other".into();
        assert!(interrupt(&mut r, &p, &mut active).is_err());
        r.owner = q.owner.clone();
        r.epoch += 1;
        assert!(interrupt(&mut r, &p, &mut active).is_err());
        assert!(release(&mut r, active).is_err());
        assert_eq!(r.count("turn/interrupt"), 0);
        assert_eq!(r.count("thread/unsubscribe"), 0);
    }
}
