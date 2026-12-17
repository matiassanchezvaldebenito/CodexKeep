//! One explicit submission per durable pending entry. Only polling may be retried.
use crate::{
    reader::{Reader, Result},
    sync::{Owner, Profile},
};
use serde_json::{json, Value};
use std::collections::HashMap;

#[link(name = "ole32")]
extern "system" {
    fn CoCreateGuid(guid: *mut [u32; 4]) -> i32;
}
fn uuid() -> Result<String> {
    let mut g = [0u32; 4];
    if unsafe { CoCreateGuid(&mut g) } != 0 {
        return Err("identificador de envío");
    }
    let [a, b, c, d] = g;
    Ok(format!(
        "{a:08x}-{:04x}-{:04x}-{:04x}-{:04x}{:08x}",
        b & 65535,
        b >> 16,
        c.swap_bytes() >> 16,
        c.swap_bytes() & 65535,
        d.swap_bytes()
    ))
}
#[derive(Clone, PartialEq, Default)]
pub struct Turn {
    id: String,
    agents: Vec<String>,
    visible_reply: bool,
    status: String,
    client: Option<String>,
    input: Option<std::sync::Arc<Value>>,
}
// A preview is only appended until this item first appears in authoritative
// history. Never duplicate an agent message or infer delivery from streamed text.
pub fn preview_allowed(history: &[Turn], p: &Value, item: &str) -> bool {
    let Some(turn) = p["turnId"].as_str() else {
        return false;
    };
    if item.is_empty() || turn.is_empty() || p["hold"] == true || p["direct"] != true {
        return false;
    }
    let Some(latest) = history.first() else {
        return p["after"].is_null();
    };
    if latest.id != turn {
        return p["after"] == latest.id;
    }
    latest.status == "inProgress"
        && latest
            .client
            .as_ref()
            .is_none_or(|client| p["client"] == *client)
        && latest.agents.iter().all(|id| !id.is_empty() && id != item)
}

impl Turn {
    pub fn completed_reply(&self) -> Option<&str> {
        (self.visible_reply && self.status == "completed" && !self.id.is_empty())
            .then_some(self.id.as_str())
    }
}

pub type History = HashMap<String, Vec<Turn>>;
pub fn turns(data: &Value) -> Vec<Turn> {
    data["data"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|t| {
            let id = t["id"].as_str()?.to_owned();
            let user = t["items"]
                .as_array()?
                .iter()
                .find(|i| i["type"] == "userMessage");
            let client = user
                .and_then(|u| u["clientId"].as_str())
                .or_else(|| t["clientTurnId"].as_str())
                .map(str::to_owned);
            // Never retain an inline image or a partial projection of a message.
            // A strong identifier needs no content fallback. Share the remaining
            // small inputs between the reader, snapshots and receipt checks.
            let input = user
                .filter(|_| client.is_none())
                .map(|u| &u["content"])
                .filter(|content| {
                    content.as_array().is_some_and(|parts| {
                        !parts.is_empty()
                            && parts.iter().all(|part| {
                                matches!(part["type"].as_str(), Some("text" | "localImage"))
                            })
                    })
                })
                .map(|content| {
                    let mut value = content.clone();
                    // Codex may echo empty editor spans, even when none were sent.
                    for part in value.as_array_mut().unwrap() {
                        if part["type"] == "text" {
                            for key in ["text_elements", "textElements"] {
                                if part[key].as_array().is_some_and(Vec::is_empty) {
                                    part.as_object_mut().unwrap().remove(key);
                                }
                            }
                        }
                    }
                    std::sync::Arc::new(value)
                });
            let agents = t["items"]
                .as_array()?
                .iter()
                .filter(|i| i["type"] == "agentMessage")
                .map(|i| i["id"].as_str().unwrap_or_default().to_owned())
                .collect();
            let visible_reply = t["items"].as_array()?.iter().any(|item| {
                item["type"] == "agentMessage"
                    && crate::stream::visible(item)
                    && item["text"].as_str().is_some_and(|s| !s.trim().is_empty())
            });
            Some(Turn {
                agents,
                visible_reply,
                id,
                client,
                input,
                // Desktop reads may show an unfinished turn as interrupted.
                status: if t["status"] == "interrupted" && t["completedAt"].is_null() {
                    "inProgress".into()
                } else {
                    t["status"].as_str().unwrap_or_default().to_owned()
                },
            })
        })
        .collect()
}
#[cfg(test)]
pub fn pending(text: &str, history: &[Turn]) -> Result<Value> {
    pending_with_files(text, &[], history)
}

pub fn pending_with_files(text: &str, files: &[String], history: &[Turn]) -> Result<Value> {
    if text.trim().is_empty() && files.is_empty() {
        return Err("vacío");
    }
    let mut pending = json!({"text":text,"client":uuid()?,"after":history.first().map(|t|t.id.as_str()),"accepted":false});
    if !files.is_empty() {
        pending["files"] = json!(files);
    }
    Ok(pending)
}
#[derive(PartialEq, Debug)]
pub enum Receipt {
    Waiting,
    Completed,
    Recover,
    Review,
}
// A direct turn is never inferred from matching text, a queue ID or timing.
// Conflicting strong identifiers need review rather than automatic follow-up.
fn direct_receipt(p: &Value, history: &[Turn], client: &str) -> Receipt {
    let id = p["turnId"].as_str().filter(|v| !v.trim().is_empty());
    let mut found = None;
    for (idx, turn) in history.iter().enumerate() {
        let same_id = Some(turn.id.as_str()) == id;
        let same_client = turn.client.as_deref() == Some(client);
        if !same_id && !same_client {
            continue;
        }
        if found.is_some()
            || turn.id.is_empty()
            || p["after"] == turn.id
            || (id.is_some() && !same_id)
            || (turn.client.is_some() && !same_client)
        {
            return Receipt::Review;
        }
        found = Some(idx);
    }
    match found {
        Some(idx) => terminal(&history[idx], idx),
        None if id.is_some()
            && history.first().is_some_and(|first| {
                p["after"] != first.id && terminal(first, 0) != Receipt::Waiting
            }) =>
        {
            Receipt::Review
        }
        None => Receipt::Waiting,
    }
}
fn terminal(turn: &Turn, idx: usize) -> Receipt {
    match turn.status.as_str() {
        "completed" if idx == 0 => Receipt::Completed,
        "completed" | "interrupted" | "failed" | "cancelled" => Receipt::Recover,
        _ => Receipt::Waiting,
    }
}
pub fn receipt(p: &Value, history: &[Turn]) -> Receipt {
    let Some(client) = p["client"].as_str() else {
        return Receipt::Waiting;
    };
    if p["direct"] == true {
        if client.trim().is_empty() {
            return Receipt::Review;
        }
        return direct_receipt(p, history, client);
    }
    let mut matched = history
        .iter()
        .position(|t| t.client.as_deref() == Some(client));
    // Without an ID, only a unique, complete match after the saved boundary
    // can confirm delivery. An image is not proof of the original local path.
    if matched.is_none() && p["accepted"] == true {
        if let (Some(text), Some(end)) = (
            p["text"].as_str(),
            history
                .iter()
                .position(|t| Some(t.id.as_str()) == p["after"].as_str()),
        ) {
            let files: Vec<String> = match p.get("files") {
                None => vec![],
                Some(value) => match serde_json::from_value(value.clone()) {
                    Ok(files) => files,
                    Err(_) => return Receipt::Waiting,
                },
            };
            let expected = crate::attachments::input(text, &files);
            let mut hits = history[..end]
                .iter()
                .enumerate()
                .filter(|(_, t)| t.client.is_none() && t.input.as_deref() == Some(&expected));
            matched = hits.next().map(|(i, _)| i);
            if hits.next().is_some() {
                return Receipt::Review;
            }
        }
    }
    let Some(idx) = matched else {
        // The first turn has no prior boundary. A converted image also loses
        // its local path. Never release a queued message on ambiguous evidence.
        if p["accepted"] == true
            && history.first().is_some_and(|t| {
                Some(t.id.as_str()) != p["after"].as_str()
                    && t.client.is_none()
                    && matches!(
                        t.status.as_str(),
                        "completed" | "interrupted" | "failed" | "cancelled"
                    )
            })
        {
            return Receipt::Review;
        }
        return Receipt::Waiting;
    };
    terminal(&history[idx], idx)
}
#[cfg(test)]
fn delivered(p: &Value, history: &[Turn]) -> bool {
    receipt(p, history) == Receipt::Completed
}
pub struct Request {
    pub direct: bool,
    pub follow_up_to: Option<String>,
    pub thread: String,
    pub owner: Owner,
    pub text: String,
    pub files: Vec<String>,
    pub client: String,
}
pub enum Command {
    Submit(u64, Request),
    CheckQueue(u64, crate::withdraw::Target, bool),
    Open(String),
    More(String),
    SetThreads(Vec<String>, std::collections::HashSet<String>),
    Search(u64, String, std::sync::Weak<()>),
    Select(u64, String),
    Metadata(String),
    Create(u64, u64, std::path::PathBuf),
    Stop,
}
#[derive(Clone, PartialEq)]
pub enum State {
    NotSent,
    Accepted(String),
    Started(String),
    Uncertain,
    WrongOwner,
}
pub fn open_desktop(p: &Profile, thread: &str, rpc: &mut Reader) -> bool {
    // The Windows URI targets the default desktop only. Never cross custom homes.
    if p.home.is_some()
        || std::env::var_os("CODEX_HOME").is_some()
        || !p.ids.iter().any(|id| id == thread)
        || p.owner.is_none()
        || rpc.identity().ok() != p.owner
    {
        return false;
    }
    #[link(name = "shell32")]
    extern "system" {
        fn ShellExecuteW(
            h: isize,
            op: *const u16,
            file: *const u16,
            params: *const u16,
            dir: *const u16,
            show: i32,
        ) -> isize;
    }
    let url: Vec<_> = format!("codex://threads/{thread}\0")
        .encode_utf16()
        .collect();
    let null = std::ptr::null();
    unsafe { ShellExecuteW(0, null, url.as_ptr(), null, null, 1) > 32 }
}
impl Request {
    pub fn params(&self) -> Value {
        json!({"threadId":self.thread,"clientUserMessageId":self.client,"input":crate::attachments::input(&self.text, &self.files)})
    }
    pub fn submit(&self, profile: &Profile, rpc: &mut Reader) -> State {
        if self.direct {
            return State::NotSent;
        }
        if profile.owner.as_ref() != Some(&self.owner) || !profile.ids.contains(&self.thread) {
            return State::WrongOwner;
        }
        // Never silently open a different account in Desktop.
        if rpc.identity().as_ref() != Ok(&self.owner) {
            return State::WrongOwner;
        }
        if !rpc.same_thread(&self.thread) {
            return State::NotSent;
        }
        if crate::attachments::validate(&self.files).is_err() {
            return State::NotSent;
        }
        let mut params = self.params();
        if crate::clipboard_files::expand(&mut params["input"]).is_err() {
            return State::NotSent;
        }
        if rpc.identity().as_ref() != Ok(&self.owner) {
            return State::WrongOwner;
        }
        if let Some(expected) = &self.follow_up_to {
            if !rpc.queue_empty(&self.thread) || !rpc.latest_completed(&self.thread, expected) {
                return State::NotSent;
            }
            if rpc.identity().as_ref() != Ok(&self.owner) {
                return State::WrongOwner;
            }
        }
        match rpc.enqueue(params) {
            Ok(v)
                if v["queuedSubmission"]["id"]
                    .as_str()
                    .is_some_and(|s| !s.is_empty()) =>
            {
                if rpc.still_queued(&self.thread, &self.client) {
                    open_desktop(profile, &self.thread, rpc);
                }
                State::Accepted(v["queuedSubmission"]["id"].as_str().unwrap().into())
            }
            _ => State::Uncertain,
        }
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn row(id: &str) -> Turn {
        Turn {
            agents: vec![],
            visible_reply: false,
            id: id.into(),
            status: "completed".into(),
            client: None,
            input: Some(std::sync::Arc::new(crate::attachments::input("same", &[]))),
        }
    }
    #[test]
    fn direct_receipts_need_one_consistent_id_and_a_terminal_turn() {
        let mut p = json!({"direct":true,"client":"client","after":"old","text":"same","accepted":true,"queueId":"new"});
        let history = [row("new"), row("old")];
        assert_ne!(receipt(&p, &history), Receipt::Completed);
        let mut identified = row("new");
        identified.client = Some("client".into());
        assert_eq!(
            receipt(&p, std::slice::from_ref(&identified)),
            Receipt::Completed
        );
        assert_eq!(
            receipt(&p, &[identified.clone(), identified.clone()]),
            Receipt::Review
        );
        p["turnId"] = json!("new");
        assert_eq!(receipt(&p, &history), Receipt::Completed);
        assert_eq!(receipt(&p, &[row("other"), row("new")]), Receipt::Recover);
        assert_eq!(receipt(&p, &[row("old")]), Receipt::Waiting);
        assert_eq!(receipt(&p, &[row("other"), row("old")]), Receipt::Review);
        identified.client = Some("wrong".into());
        assert_eq!(receipt(&p, &[identified]), Receipt::Review);
        let mut terminal = row("new");
        for status in ["interrupted", "cancelled", "failed"] {
            terminal.status = status.into();
            assert_eq!(
                receipt(&p, std::slice::from_ref(&terminal)),
                Receipt::Recover
            );
        }
        terminal.status = "inProgress".into();
        assert_eq!(receipt(&p, &[terminal]), Receipt::Waiting);
    }
    #[test]
    fn attachment_receipts_require_the_entire_ordered_input() {
        let files = vec![r"C:\demo\a.png".to_owned(), r"C:\demo\b.png".to_owned()];
        assert!(pending("", &[]).is_err());
        assert!(pending("text", &[]).unwrap().get("files").is_none());
        let mut p = pending_with_files("", &files, &[row("old")]).unwrap();
        assert_eq!(p["files"], json!(files));
        let request = Request {
            direct: false,
            follow_up_to: None,
            owner: ("user".into(), "workspace".into()),
            thread: "thread".into(),
            text: String::new(),
            files: files.clone(),
            client: p["client"].as_str().unwrap().into(),
        };
        let expected = crate::attachments::input("", &files);
        assert_eq!(request.params()["input"], expected);
        let observed = |input: &Value| {
            turns(&json!({"data":[
                {"id":"new","status":"completed","items":[{"type":"userMessage","content":input}]},
                {"id":"old","status":"completed","items":[]}
            ]}))
        };
        assert_eq!(receipt(&p, &observed(&expected)), Receipt::Waiting);
        p["accepted"] = json!(true);
        assert_eq!(receipt(&p, &observed(&expected)), Receipt::Completed);
        for wrong in [
            crate::attachments::input("", &files[..1]),
            crate::attachments::input("", &[files[1].clone(), files[0].clone()]),
            crate::attachments::input("extra", &files),
        ] {
            assert_eq!(receipt(&p, &observed(&wrong)), Receipt::Review);
        }
    }

    #[test]
    fn inline_image_needs_a_strong_receipt_and_is_not_retained() {
        let mut p = pending_with_files("same", &[r"C:\demo\a.png".into()], &[row("old")]).unwrap();
        p["accepted"] = json!(true);
        let mut page = json!({"data":[
            {"id":"new","status":"completed","items":[{"type":"userMessage","content":[
                {"type":"text","text":"same"},{"type":"image","url":"data:image/png;base64,AA=="}
            ]}]},
            {"id":"old","status":"completed","items":[]}
        ]});
        let history = turns(&page);
        assert!(history[0].input.is_none());
        assert_eq!(receipt(&p, &history), Receipt::Review);
        assert_eq!(receipt(&p, &[row("new"), row("old")]), Receipt::Review);
        page["data"][0]["items"][0]["clientId"] = p["client"].clone();
        assert_eq!(receipt(&p, &turns(&page)), Receipt::Completed);
    }

    #[test]
    fn first_turn_without_identifier_requires_review() {
        let mut p = pending("same", &[]).unwrap();
        p["accepted"] = json!(true);
        assert_eq!(receipt(&p, &[row("new")]), Receipt::Review);
        p["after"] = json!("old");
        let rows = turns(&json!({"data":[
            {"id":"new","status":"completed","items":[{"type":"userMessage","content":[{"type":"text","text":"same","text_elements":[]}]}]},
            {"id":"old","status":"completed","items":[]}
        ]}));
        assert_eq!(receipt(&p, &rows), Receipt::Completed);
    }

    #[test]
    fn guard_boundary() {
        let mut p = pending("same", &[row("old")]).unwrap();
        assert!(!delivered(&p, &[row("new"), row("old")]));
        p["accepted"] = json!(true);
        assert!(!delivered(&p, &[row("old")]));
        assert!(!delivered(&p, &[row("new")]));
        assert!(delivered(&p, &[row("new"), row("old")]));
        assert_eq!(
            receipt(&p, &[row("2"), row("1"), row("old")]),
            Receipt::Review
        );
        assert_eq!(receipt(&p, &[row("2")]), Receipt::Review);
        let mut other = row("new");
        other.client = Some("other".into());
        assert!(!delivered(&p, &[other, row("old")]));
    }
    #[test]
    fn strong_id_after_crash() {
        let p = pending("same", &[]).unwrap();
        let mut turn = row("new");
        turn.client = Some(p["client"].as_str().unwrap().into());
        for (status, expected) in [
            ("inProgress", Receipt::Waiting),
            ("", Receipt::Waiting),
            ("failed", Receipt::Recover),
            ("interrupted", Receipt::Recover),
            ("completed", Receipt::Completed),
        ] {
            turn.status = status.into();
            assert_eq!(receipt(&p, std::slice::from_ref(&turn)), expected);
        }
        assert_eq!(receipt(&p, &[row("external"), turn]), Receipt::Recover);
        assert_ne!(p["client"], pending("same", &[]).unwrap()["client"]);
    }
}
