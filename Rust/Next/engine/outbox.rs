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
    status: String,
    client: Option<String>,
    text: Option<String>,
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
            let text = user
                .and_then(|u| u["content"].as_array())
                .and_then(|parts| match parts.as_slice() {
                    [only] if only["type"] == "text" => only["text"].as_str().map(str::to_owned),
                    _ => None,
                });
            Some(Turn {
                id,
                client,
                text,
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
pub fn pending(text: &str, history: &[Turn]) -> Result<Value> {
    if text.trim().is_empty() {
        return Err("vacío");
    }
    Ok(
        json!({"text":text,"client":uuid()?,"after":history.first().map(|t|t.id.as_str()),"accepted":false}),
    )
}
#[derive(PartialEq, Debug)]
pub enum Receipt {
    Waiting,
    Completed,
    Recover,
}
pub fn receipt(p: &Value, history: &[Turn]) -> Receipt {
    let Some(client) = p["client"].as_str() else {
        return Receipt::Waiting;
    };
    let mut matched = history
        .iter()
        .position(|t| t.client.as_deref() == Some(client));
    // Desktop can omit client ids. Require acknowledgment and a unique new text.
    if matched.is_none() && p["accepted"] == true && p["text"].is_string() {
        if let Some(end) = history
            .iter()
            .position(|t| Some(t.id.as_str()) == p["after"].as_str())
        {
            let mut hits = history[..end]
                .iter()
                .enumerate()
                .filter(|(_, t)| t.client.is_none() && t.text.as_deref() == p["text"].as_str());
            matched = hits.next().map(|(i, _)| i);
            if hits.next().is_some() {
                return Receipt::Waiting;
            }
        }
    }
    let Some(idx) = matched else {
        return Receipt::Waiting;
    };
    match history[idx].status.as_str() {
        "completed" if idx == 0 => Receipt::Completed,
        "completed" | "interrupted" | "failed" | "cancelled" => Receipt::Recover,
        _ => Receipt::Waiting,
    }
}
#[cfg(test)]
fn delivered(p: &Value, history: &[Turn]) -> bool {
    receipt(p, history) == Receipt::Completed
}
pub struct Request {
    pub thread: String,
    pub owner: Owner,
    pub text: String,
    pub client: String,
}
pub enum Command {
    Submit(Request),
    Open(String),
    More(String),
    SetThreads(Vec<String>, std::collections::HashSet<String>),
    Search(u64, String, std::sync::Weak<()>),
    Select(u64, String),
    Metadata(String),
    Create(u64, u64, std::path::PathBuf),
    Stop,
}
#[derive(Clone, Copy, PartialEq)]
pub enum State {
    NotSent,
    Accepted,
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
        json!({"threadId":self.thread,"clientUserMessageId":self.client,"input":[{"type":"text","text":self.text}]})
    }
    pub fn submit(&self, profile: &Profile, rpc: &mut Reader) -> State {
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
        if rpc.identity().as_ref() != Ok(&self.owner) {
            return State::WrongOwner;
        }
        match rpc.enqueue(self.params()) {
            Ok(v) if v["queuedSubmission"]["id"].is_string() => {
                if rpc.still_queued(&self.thread, &self.client) {
                    open_desktop(profile, &self.thread, rpc);
                }
                State::Accepted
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
            id: id.into(),
            status: "completed".into(),
            client: None,
            text: Some("same".into()),
        }
    }
    #[test]
    fn guard_boundary() {
        let mut p = pending("same", &[row("old")]).unwrap();
        assert!(!delivered(&p, &[row("new"), row("old")]));
        p["accepted"] = json!(true);
        assert!(!delivered(&p, &[row("old")]));
        assert!(!delivered(&p, &[row("new")]));
        assert!(delivered(&p, &[row("new"), row("old")]));
        assert!(!delivered(&p, &[row("2"), row("1"), row("old")]));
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
