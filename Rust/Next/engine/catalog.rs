//! Read-only thread picker. Do not expose results until the owner is rechecked.
use crate::{
    reader::{Reader, Result},
    sync::{Owner, Profile},
};
use serde_json::{json, Value};
use std::{collections::HashSet, path::Path};

#[derive(Clone)]
pub struct Chat {
    pub id: String,
    pub title: String,
    pub cwd: String,
}

trait Catalog {
    fn owner(&mut self) -> Result<Owner>;
    fn read(&mut self, method: &str, params: Value) -> Result<Value>;
}

impl Catalog for Reader {
    fn owner(&mut self) -> Result<Owner> {
        self.identity()
    }
    fn read(&mut self, method: &str, params: Value) -> Result<Value> {
        self.catalog_read(method, params)
    }
}

fn checked<R: Catalog, T>(
    rpc: &mut R,
    profile: &Profile,
    query: impl FnOnce(&mut R) -> Result<T>,
) -> Result<T> {
    let expected = profile.owner.as_ref().ok_or("perfil sin identificar")?;
    let check = |r: &mut R| {
        if &r.owner()? != expected {
            return Err("cambió la cuenta o el espacio de trabajo");
        }
        Ok(())
    };
    check(rpc)?;
    let result = query(rpc)?;
    check(rpc)?;
    Ok(result)
}

fn metadata(thread: &Value) -> Option<Chat> {
    if !thread["parentThreadId"].is_null() || !thread["attachedToThreadId"].is_null() {
        return None;
    }
    let id = thread["id"].as_str().filter(|s| !s.is_empty())?;
    let title = thread["name"]
        .as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .or_else(|| thread["preview"].as_str()?.lines().next().map(str::trim))
        .filter(|s| !s.is_empty())
        .unwrap_or("Nuevo chat");
    Some(Chat {
        id: id.into(),
        title: title.into(),
        cwd: thread["cwd"].as_str().unwrap_or_default().into(),
    })
}

pub fn verify(rpc: &mut Reader, profile: &Profile, id: &str) -> Result<Chat> {
    checked(rpc, profile, |r| read_chat(r, id))
}

fn read_chat(rpc: &mut impl Catalog, id: &str) -> Result<Chat> {
    let result = rpc.read(
        "thread/read",
        json!({"threadId": id, "includeTurns": false}),
    )?;
    metadata(&result["thread"])
        .filter(|c| c.id == id)
        .ok_or("hilo no disponible")
}

#[cfg(test)]
pub fn search(rpc: &mut Reader, profile: &Profile, term: &str) -> Result<Vec<Chat>> {
    search_with_cancel(rpc, profile, term, || false)
}

pub fn search_with_cancel(
    rpc: &mut Reader,
    profile: &Profile,
    term: &str,
    cancelled: impl Fn() -> bool,
) -> Result<Vec<Chat>> {
    let mut budget = Budget::new(&cancelled);
    budget.check()?;
    checked(rpc, profile, |r| {
        let chats = list_with_budget(r, term.trim(), &mut budget)?;
        budget.check()?;
        Ok(chats)
    })
}

const MAX_CHATS: usize = 60;
const MAX_PAGES: usize = 8;

// Shared across the title/folder query and every matching project.
// A page counts even when all its rows are duplicates or child threads.
struct Budget<'a> {
    remaining: usize,
    cancelled: &'a dyn Fn() -> bool,
}

impl<'a> Budget<'a> {
    fn new(cancelled: &'a dyn Fn() -> bool) -> Self {
        Self {
            remaining: MAX_PAGES,
            cancelled,
        }
    }
    fn check(&self) -> Result<()> {
        if (self.cancelled)() {
            return Err("búsqueda cancelada");
        }
        Ok(())
    }
}

#[cfg(test)]
fn list(rpc: &mut impl Catalog, term: &str) -> Result<Vec<Chat>> {
    list_with_budget(rpc, term, &mut Budget::new(&|| false))
}

fn list_with_budget(
    rpc: &mut impl Catalog,
    term: &str,
    budget: &mut Budget<'_>,
) -> Result<Vec<Chat>> {
    let mut chats = Vec::new();
    let folder = Path::new(term).is_absolute();
    pages(rpc, term, folder, None, &mut chats, budget)?;
    if !term.is_empty() && !folder && chats.len() < MAX_CHATS && budget.remaining > 0 {
        budget.check()?;
        let projects = rpc.read("project/list", json!({"limit": 100}))?;
        let needle = term.to_lowercase();
        for project in projects["data"].as_array().ok_or("faltan proyectos")? {
            let Some(id) = project["id"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            if project["name"]
                .as_str()
                .is_some_and(|s| s.to_lowercase().contains(&needle))
            {
                pages(rpc, term, false, Some(id), &mut chats, budget)?;
                if chats.len() == MAX_CHATS || budget.remaining == 0 {
                    break;
                }
            }
        }
    }
    Ok(chats)
}

fn pages(
    rpc: &mut impl Catalog,
    term: &str,
    folder: bool,
    project: Option<&str>,
    chats: &mut Vec<Chat>,
    budget: &mut Budget<'_>,
) -> Result<()> {
    let mut cursors = HashSet::new();
    let mut query = json!({
        "limit": 15, "cursor": null, "archived": false, "currentAccountOnly": true,
        "sortKey": "updated_at", "useStateDbOnly": true,
        "searchTerm": (!folder && !term.is_empty() && project.is_none()).then_some(term),
        "cwd": folder.then_some(term)
    });
    // Sending a null projectId restricts the response to unassigned threads.
    if let Some(id) = project {
        query["projectId"] = json!(id);
    }
    while budget.remaining > 0 {
        budget.check()?;
        budget.remaining -= 1;
        let page = rpc.read("thread/list", query.clone())?;
        for chat in page["data"]
            .as_array()
            .ok_or("faltan hilos")?
            .iter()
            .filter_map(metadata)
        {
            if !chats.iter().any(|c| c.id == chat.id) {
                chats.push(chat);
                if chats.len() == MAX_CHATS {
                    return Ok(());
                }
            }
        }
        let Some(next) = page["nextCursor"].as_str().filter(|s| !s.is_empty()) else {
            break;
        };
        if term.is_empty() || !cursors.insert(next.to_owned()) {
            break;
        }
        query["cursor"] = json!(next);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::VecDeque;

    #[derive(Default)]
    struct Fake {
        owners: VecDeque<Owner>,
        replies: VecDeque<Value>,
        requests: Vec<(String, Value)>,
    }

    impl Catalog for Fake {
        fn owner(&mut self) -> Result<Owner> {
            self.owners.pop_front().ok_or("sesión ausente")
        }
        fn read(&mut self, method: &str, params: Value) -> Result<Value> {
            self.requests.push((method.into(), params));
            self.replies.pop_front().ok_or("lectura inesperada")
        }
    }

    #[test]
    fn verify_rejects_changed_owner_or_wrong_thread() {
        let a: Owner = ("user".into(), "workspace".into());
        let b: Owner = ("user".into(), "other".into());
        let profile = Profile {
            home: None,
            ids: vec![],
            owner: Some(a.clone()),
        };
        let mut rpc = Fake {
            owners: [b.clone(), a.clone(), b, a.clone(), a].into(),
            replies: [json!({"thread":{"id":"a"}}), json!({"thread":{"id":"b"}})].into(),
            ..Default::default()
        };
        assert!(checked(&mut rpc, &profile, |r| list(r, "")).is_err());
        assert!(rpc.requests.is_empty());
        assert!(checked(&mut rpc, &profile, |r| read_chat(r, "a")).is_err());
        assert!(checked(&mut rpc, &profile, |r| read_chat(r, "a")).is_err());
        assert_eq!(rpc.requests.len(), 2);
        assert!(
            rpc.requests
                .iter()
                .all(|(m, p)| m == "thread/read"
                    && *p == json!({"threadId":"a","includeTurns":false}))
        );
    }

    #[test]
    fn title_and_project_preserve_order_and_filter_children() {
        let mut rpc = Fake {
            replies: [
                json!({"data":[{"id":"a","name":"Título"},{"id":"child","parentThreadId":"a"}],"nextCursor":"next"}),
                json!({"data":[{"id":"nested","attachedToThreadId":"a"}],"nextCursor":"next"}),
                json!({"data":[{"id":"p","name":"PROYECTO ÁRBOL"},{"id":"q","name":"Otro"}]}),
                json!({"data":[{"id":"a"},{"id":"b","name":" ","preview":"Resumen\nDetalle","cwd":"demo"}]}),
            ].into(),
            ..Default::default()
        };
        let chats = list(&mut rpc, "árbol").unwrap();
        assert_eq!(chats.len(), 2);
        assert_eq!(chats[0].title, "Título");
        assert_eq!(chats[1].title, "Resumen");
        assert_eq!(chats[1].cwd, "demo");
        let q = &rpc.requests;
        assert_eq!(q[0].0, "thread/list");
        assert_eq!(q[0].1["currentAccountOnly"], true);
        assert_eq!(q[0].1["searchTerm"], "árbol");
        assert!(q[0].1.get("projectId").is_none());
        assert_eq!(q[1].1["cursor"], "next");
        assert_eq!(q[2].0, "project/list");
        assert_eq!(q[3].1["projectId"], "p");
        assert!(q[3].1["searchTerm"].is_null());
    }

    #[test]
    fn projects_share_the_thread_page_budget() {
        let mut rpc = Fake::default();
        rpc.replies.push_back(json!({"data":[{"id":"a"}]}));
        rpc.replies.push_back(json!({"data":[
            {"id":"p","name":"Demo"}, {"id":"q","name":"Demo"}, {"id":"r","name":"Demo"}
        ]}));
        rpc.replies.push_back(json!({"data":[{"id":"a"}]}));
        for n in 2..MAX_PAGES {
            rpc.replies.push_back(json!({
                "data":[{"id":"child","parentThreadId":"a"}], "nextCursor":n.to_string()
            }));
        }
        let chats = list(&mut rpc, "demo").unwrap();
        assert_eq!(chats.len(), 1);
        assert_eq!(rpc.requests.len(), MAX_PAGES + 1);
        assert_eq!(rpc.requests.last().unwrap().1["projectId"], "q");
        assert!(rpc.replies.is_empty());
    }

    #[test]
    fn cancellation_between_pages_discards_partial_matches() {
        let mut rpc = Fake::default();
        rpc.replies
            .push_back(json!({"data":[{"id":"a"}],"nextCursor":"next"}));
        let started = std::cell::Cell::new(false);
        let cancel = || started.replace(true);
        let result = list_with_budget(&mut rpc, "demo", &mut Budget::new(&cancel));
        assert_eq!(result.err(), Some("búsqueda cancelada"));
        assert_eq!(rpc.requests.len(), 1);
    }

    #[test]
    fn recents_stop_after_first_page_and_folder_uses_cwd() {
        let mut rpc = Fake {
            replies: [
                json!({"data":[{"id":"a"}],"nextCursor":"next"}),
                json!({"data":[]}),
            ]
            .into(),
            ..Default::default()
        };
        assert_eq!(list(&mut rpc, "").unwrap()[0].title, "Nuevo chat");
        let folder = r"C:\demo";
        assert!(list(&mut rpc, folder).unwrap().is_empty());
        assert_eq!(rpc.requests[1].1["cwd"], folder);
        assert!(rpc.requests[1].1["searchTerm"].is_null());
    }
}
