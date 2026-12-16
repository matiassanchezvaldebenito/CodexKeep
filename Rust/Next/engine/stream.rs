//! One coalesced preview per dedicated direct writer. It is never a receipt.
use serde_json::Value;
use std::sync::{Arc, Mutex};

pub struct Live {
    thread: String,
    turn: String,
    pipe: Stream,
    pub latest: Option<(String, String)>,
}
impl Live {
    pub fn new(thread: String, turn: String, pipe: Stream) -> Self {
        Self {
            thread,
            turn,
            pipe,
            latest: None,
        }
    }
    pub fn refresh(&mut self) -> bool {
        if let Some(snapshot) = self.pipe.take(&self.thread, &self.turn) {
            self.latest = Some(snapshot);
            true
        } else {
            false
        }
    }
}

const LIMIT: usize = 64 * 1024;

#[derive(Default, Clone)]
pub struct Stream(Arc<Mutex<Preview>>);

#[derive(Default)]
struct Preview {
    thread: String,
    turn: String,
    item: String,
    text: String,
    changed: bool,
    closed: bool,
    retired: std::collections::VecDeque<String>,
}

fn id(value: &Value) -> Option<&str> {
    value
        .as_str()
        .filter(|s| !s.is_empty() && s.len() <= 256 && !s.chars().any(char::is_control))
}

fn prefix(text: &str, limit: usize) -> &str {
    let mut end = text.len().min(limit);
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    &text[..end]
}

pub fn visible(item: &Value) -> bool {
    let display = &item["moderation"]["display"]["mode"];
    display == "show" || (display.is_null() && item["moderation"]["moderated"] != true)
}

impl Stream {
    pub fn ingest(&self, frame: &Value) {
        if frame.get("id").is_some() {
            return;
        }
        let params = &frame["params"];
        let (item, text, complete) = match frame["method"].as_str() {
            Some("item/agentMessage/delta") => {
                (id(&params["itemId"]), params["delta"].as_str(), false)
            }
            Some("item/completed") if params["item"]["type"] == "agentMessage" => {
                let item = &params["item"];
                let hidden = !visible(item);
                (
                    id(&item["id"]),
                    if hidden {
                        Some("")
                    } else {
                        item["text"].as_str()
                    },
                    true,
                )
            }
            _ => return,
        };
        let (Some(thread), Some(turn), Some(item), Some(text)) =
            (id(&params["threadId"]), id(&params["turnId"]), item, text)
        else {
            return;
        };
        if !complete && text.is_empty() {
            return;
        }
        let Ok(mut state) = self.0.lock() else { return };
        // A writer never owns two turns. Ignore unrelated traffic without
        // evicting the pending snapshot or appending to another partial item.
        if state.thread.is_empty() {
            state.thread = thread.into();
            state.turn = turn.into();
        } else if state.thread != thread || state.turn != turn {
            return;
        }
        if state.item != item {
            if state.retired.iter().any(|old| old == item) {
                return;
            }
            let previous = std::mem::replace(&mut state.item, item.into());
            if !previous.is_empty() {
                if state.retired.len() == 16 {
                    state.retired.pop_front();
                }
                state.retired.push_back(previous);
            }
            state.text.clear();
            state.closed = false;
            state.changed = true;
        }
        if complete {
            // Final text replaces deltas rather than being appended to them.
            let full = prefix(text, LIMIT);
            if state.text != full {
                state.text.clear();
                state.text.push_str(full);
                state.changed = true;
            }
            state.closed = true;
        } else if !state.closed {
            let part = prefix(text, LIMIT - state.text.len());
            state.text.push_str(part);
            state.changed |= !part.is_empty();
            // Once a scalar no longer fits, do not splice later deltas across it.
            state.closed = part.len() < text.len() || state.text.len() == LIMIT;
        }
    }

    pub fn take(&self, thread: &str, turn: &str) -> Option<(String, String)> {
        let mut state = self.0.lock().ok()?;
        if !state.changed || state.thread != thread || state.turn != turn {
            return None;
        }
        state.changed = false;
        Some((state.item.clone(), state.text.clone()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn delta(item: &str, text: &str) -> Value {
        json!({"method":"item/agentMessage/delta","params":{"threadId":"t","turnId":"u","itemId":item,"delta":text}})
    }
    fn done(item: &str, text: &str) -> Value {
        json!({"method":"item/completed","params":{"threadId":"t","turnId":"u","item":{"type":"agentMessage","id":item,"text":text}}})
    }

    #[test]
    fn coalesces_without_consuming_partial_text() {
        let stream = Stream::default();
        let producer = stream.clone();
        producer.ingest(&delta("a", "Una "));
        producer.ingest(&delta("a", "prueba"));
        assert_eq!(stream.take("other", "u"), None);
        assert_eq!(stream.take("t", "wrong"), None);
        assert_eq!(
            stream.take("t", "u"),
            Some(("a".into(), "Una prueba".into()))
        );
        assert!(stream.take("t", "u").is_none());
        producer.ingest(&delta("a", " 🧩"));
        assert_eq!(stream.take("t", "u").unwrap().1, "Una prueba 🧩");
        producer.ingest(&done("a", "Corregido"));
        assert_eq!(stream.take("t", "u").unwrap().1, "Corregido");
        producer.ingest(&done("a", "Corregido"));
        producer.ingest(&delta("a", "tardío"));
        assert!(stream.take("t", "u").is_none());
    }

    #[test]
    fn excludes_other_routes_requests_and_internal_events() {
        let s = Stream::default();
        s.ingest(&delta("a", "inicio"));
        for key in ["threadId", "turnId"] {
            let mut other = delta("b", "otro");
            other["params"][key] = json!("other");
            s.ingest(&other);
        }
        let mut request = delta("a", "solicitud");
        request["id"] = json!(1);
        s.ingest(&request);
        let mut reasoning = done("a", "interno");
        reasoning["params"]["item"]["type"] = json!("reasoning");
        s.ingest(&reasoning);
        let mut internal = delta("a", "interno");
        internal["method"] = json!("item/reasoning/textDelta");
        s.ingest(&internal);
        assert_eq!(s.take("t", "u").unwrap().1, "inicio");
        s.ingest(&delta("b", "siguiente"));
        s.ingest(&done("a", "anterior"));
        assert_eq!(s.take("t", "u"), Some(("b".into(), "siguiente".into())));
        let mut blocked = done("b", "oculto");
        blocked["params"]["item"]["moderation"] =
            json!({"moderated":true,"display":{"mode":"hide"}});
        s.ingest(&blocked);
        assert_eq!(s.take("t", "u").unwrap().1, "");
    }

    #[test]
    fn bounds_utf8_even_if_a_later_delta_would_fit() {
        let s = Stream::default();
        let head = "x".repeat(LIMIT - 2);
        s.ingest(&delta("a", &head));
        s.ingest(&delta("a", "🧩"));
        s.ingest(&delta("a", "y"));
        assert_eq!(s.take("t", "u").unwrap().1, head);
        s.ingest(&done("b", &"€".repeat(LIMIT)));
        let text = s.take("t", "u").unwrap().1;
        assert_eq!(text.len(), LIMIT - LIMIT % 3);
        assert!(text.ends_with('€'));
    }
}
