use crate::{
    outbox::{self, History, Request, State},
    reader::Result,
    sync::{self, Profile},
    vault::Vault,
};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    env, fs,
    path::{Path, PathBuf},
};
thread_local! {
    static ACTIVE:Cell<bool>=const{Cell::new(false)};
    static ACTIONS:RefCell<Vec<(String,usize,String)>>=const{RefCell::new(Vec::new())};
}
pub fn activate(on: bool) {
    ACTIVE.set(on);
}
pub unsafe fn capture(action: &str, index: i32, value: *const u16) -> bool {
    if !ACTIVE.get()
        || !matches!(
            action,
            "closing"
                | "draft"
                | "send"
                | "queue"
                | "cancelNext"
                | "more"
                | "resolve"
                | "open"
                | "move"
                | "discard"
                | "undo"
                | "rename"
                | "note"
        )
    {
        return false;
    }
    let mut len = 0;
    if !value.is_null() {
        while *value.add(len) != 0 {
            len += 1
        }
    }
    let text = if len == 0 {
        String::new()
    } else {
        String::from_utf16_lossy(std::slice::from_raw_parts(value, len))
    };
    ACTIONS.with(|v| v.borrow_mut().push((action.into(), index as usize, text)));
    true
}
pub fn actions() -> Vec<(String, usize, String)> {
    ACTIONS.with(|v| std::mem::take(&mut *v.borrow_mut()))
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Detail {
    Alias,
    Note,
}
impl Detail {
    fn key(self) -> &'static str {
        match self {
            Self::Alias => "alias",
            Self::Note => "note",
        }
    }
}

pub struct Desk {
    store: Vault,
    data: Value,
    // Fixed routing for this window, derived solely from the encrypted profile list.
    pub routes: Vec<(usize, String)>,
    // Display positions map to stable slots. Worker replies never use positions.
    order: Vec<usize>,
    // Oldest removal first. The hidden slots form the suffix of order.
    hidden: Vec<(usize, usize)>,
    active: Vec<bool>,
    recent: Vec<History>,
    pub more: Vec<std::collections::HashSet<String>>,
    dirty: bool,
    pub error: bool,
}
pub fn open(args: &[String]) -> Result<(PathBuf, Vec<Profile>, Desk)> {
    if !(2..=3).contains(&args.len()) {
        return Err("Uso: --keep codex.exe [perfiles privados]");
    }
    let root = PathBuf::from(env::var_os("LOCALAPPDATA").ok_or("Directorio de usuario")?)
        .join("CodexKeep")
        .join("Native");
    let init = args
        .get(2)
        .map(|p| {
            let bytes = fs::read(p).map_err(|_| "No se pudieron leer los perfiles")?;
            let mut config =
                serde_json::from_slice::<Value>(&bytes).map_err(|_| "Formato de perfiles")?;
            if config[0].is_string() {
                let mut rpc = crate::reader::Reader::open(Path::new(&args[1]))?;
                let (user, workspace) = rpc.identity()?;
                config = json!([{"userId":user,"chatgptAccountId":workspace,"threads":config}]);
            }
            let profiles = sync::parse_profiles(&config)?;
            for p in profiles {
                let mut rpc =
                    crate::reader::Reader::profile(Path::new(&args[1]), p.home.as_deref())?;
                if rpc.identity().ok() != p.owner
                    || !p.ids.iter().all(|id| rpc.same_thread(id))
                    || rpc.identity().ok() != p.owner
                {
                    return Err("Cuenta o hilos sin verificar. No se guardaron cambios.");
                }
            }
            Ok::<Value, &'static str>(config)
        })
        .transpose()?;
    let (profiles, d) = Desk::load(&root, init)?;
    Ok((args[1].clone().into(), profiles, d))
}
// Preserve both texts, including whitespace or an intentional repeated prompt.
fn prepend_draft(item: &mut Value, text: &str) {
    let draft = item["draft"].as_str().unwrap_or_default();
    item["draft"] = if draft.is_empty() {
        json!(text)
    } else {
        json!(format!("{text}\r\n\r\n{draft}"))
    };
}
fn restore_queue(item: &mut Value) {
    if let Some(text) = item["queued"].as_str().map(str::to_owned) {
        prepend_draft(item, &text);
        item["queued"] = Value::Null;
    }
}
fn display_order(data: &Value, count: usize) -> Result<Vec<usize>> {
    let Some(saved) = data.get("order") else {
        return Ok((0..count).collect());
    };
    let order: Vec<usize> =
        serde_json::from_value(saved.clone()).map_err(|_| "Orden de cuadros no válido")?;
    if order.len() != count || !(0..count).all(|i| order.contains(&i)) {
        return Err("Orden de cuadros no válido");
    }
    Ok(order)
}
fn state_key(data: &Value, route: &(usize, String)) -> String {
    let (owner, id) = route;
    let p = &data["profiles"][*owner];
    json!([p["userId"], p["chatgptAccountId"], id]).to_string()
}
fn removable(item: &Value) -> bool {
    item["pending"].is_null() && item["queued"].is_null()
}
fn removals(
    data: &Value,
    order: &[usize],
    routes: &[(usize, String)],
) -> Result<Vec<(usize, usize)>> {
    let Some(saved) = data.get("hidden") else {
        return Ok(Vec::new());
    };
    let invalid = "Historial de cuadros retirados no válido";
    let stack: Vec<(usize, usize)> = serde_json::from_value(saved.clone()).map_err(|_| invalid)?;
    let visible = order.len().checked_sub(stack.len()).ok_or(invalid)?;
    for (i, &(slot, position)) in stack.iter().enumerate() {
        // order is already a complete permutation. Validate the original
        // position against the number of panes just before that removal.
        if order[visible + i] != slot
            || position >= order.len() - i
            || !removable(&data["state"][state_key(data, &routes[slot])])
        {
            return Err(invalid);
        }
    }
    Ok(stack)
}
impl Desk {
    pub fn visible_count(&self) -> usize {
        self.order.len() - self.hidden.len()
    }
    pub fn position_of(&self, slot: usize) -> Option<usize> {
        self.order[..self.visible_count()]
            .iter()
            .position(|s| *s == slot)
    }
    pub fn slot_at(&self, position: usize) -> Option<usize> {
        self.order[..self.visible_count()].get(position).copied()
    }
    fn save_layout(&mut self, order: Vec<usize>, hidden: Vec<(usize, usize)>) -> Result<()> {
        // Commit order, undo stack and any dirty drafts together. Leave all
        // live mappings untouched on failure, including the previous dirty flag.
        let mut next = self.data.clone();
        next["order"] = json!(order);
        next["hidden"] = json!(hidden);
        if let Err(e) = self.store.save(&next) {
            self.error = true;
            return Err(e);
        }
        self.data = next;
        self.order = order;
        self.hidden = hidden;
        self.error = false;
        self.dirty = false;
        Ok(())
    }
    pub fn move_card(&mut self, from: usize, to: usize) -> Result<()> {
        if from >= self.visible_count() || to >= self.visible_count() {
            return Err("Posición no válida");
        }
        if from == to {
            return Ok(());
        }
        let mut next = self.order.clone();
        let slot = next.remove(from);
        next.insert(to, slot);
        self.save_layout(next, self.hidden.clone())
    }
    pub fn discard(&mut self, position: usize) -> Result<()> {
        let slot = self.slot_at(position).ok_or("Posición no válida")?;
        // Check persisted state even when a disconnect has disabled the editor.
        if !removable(&self.data["state"][self.key(slot)]) {
            return Err(
                "Espera a que termine el envío o revisa su estado antes de retirar el cuadro.",
            );
        }
        let mut next = self.order.clone();
        next.remove(position);
        next.push(slot);
        let mut hidden = self.hidden.clone();
        hidden.push((slot, position));
        self.save_layout(next, hidden)
    }
    pub fn can_undo(&self) -> bool {
        !self.hidden.is_empty()
    }
    pub fn undo(&mut self) -> Result<()> {
        let mut hidden = self.hidden.clone();
        let (slot, position) = hidden.pop().ok_or("No hay cuadros para recuperar")?;
        let mut next = self.order.clone();
        if next.pop() != Some(slot) || position > self.visible_count() {
            return Err("Historial de cuadros retirados no válido");
        }
        next.insert(position, slot);
        self.save_layout(next, hidden)
    }
    pub fn load(root: &Path, init: Option<Value>) -> Result<(Vec<Profile>, Self)> {
        let store = Vault::open(root)?;
        let mut data = store.load()?;
        if let Some(config) = init {
            if data != json!({}) {
                return Err("Ya hay datos. Abre sin importar de nuevo.");
            }
            sync::parse_profiles(&config)?;
            data = json!({"version":1,"profiles":config,"state":{}});
            store.save(&data)?;
        }
        if data["version"] != 1 || !data["state"].is_object() {
            return Err("Falta un espacio cifrado compatible.");
        }
        let profiles = sync::parse_profiles(&data["profiles"])?;
        // A queue can be promoted only in the session that created it.
        let count = profiles.iter().map(|p| p.ids.len()).sum();
        let order = display_order(&data, count)?;
        let mut routes = vec![];
        for (i, p) in profiles.iter().enumerate() {
            for id in &p.ids {
                routes.push((i, id.clone()))
            }
        }
        let hidden = removals(&data, &order, &routes)?;
        let mut recovered = false;
        for item in data["state"].as_object_mut().unwrap().values_mut() {
            if !item["queued"].is_null() {
                if !item["queued"].is_string() {
                    return Err("Cola cifrada no válida");
                }
                restore_queue(item);
                recovered = true;
            }
            if item["pending"].is_object() && item["pending"]["hold"] != true {
                item["pending"]["hold"] = json!(true);
                recovered = true;
            }
        }
        if recovered {
            store.save(&data)?;
        }
        let n = profiles.len();
        Ok((
            profiles,
            Self {
                store,
                data,
                routes,
                order,
                hidden,
                active: vec![false; n],
                recent: vec![History::new(); n],
                more: vec![Default::default(); n],
                dirty: false,
                error: false,
            },
        ))
    }
    fn key(&self, slot: usize) -> String {
        state_key(&self.data, &self.routes[slot])
    }
    pub fn flush(&mut self) -> Result<()> {
        if self.dirty {
            if let Err(e) = self.store.save(&self.data) {
                self.error = true;
                return Err(e);
            }
            self.error = false;
            self.dirty = false;
        }
        Ok(())
    }
    pub fn draft(&mut self, slot: usize, text: String) {
        if self.enabled(slot) {
            let k = self.key(slot);
            self.data["state"][&k]["draft"] = json!(text);
            self.dirty = true
        }
    }
    pub fn enabled(&self, slot: usize) -> bool {
        self.position_of(slot).is_some()
            && self.routes.get(slot).is_some_and(|(i, _)| self.active[*i])
    }
    pub fn detail(&self, slot: usize, field: Detail) -> Option<&str> {
        if !self.enabled(slot) {
            return None;
        }
        Some(
            self.data["state"][self.key(slot)][field.key()]
                .as_str()
                .unwrap_or_default(),
        )
    }
    pub fn set_detail(&mut self, slot: usize, field: Detail, text: &str) -> Result<()> {
        let current = self.detail(slot, field).ok_or("cuenta sin verificar")?;
        if text.contains('\0') {
            return Err("Texto no válido");
        }
        let text = match field {
            Detail::Alias => {
                if text.contains(['\r', '\n']) || text.encode_utf16().count() > 140 {
                    return Err("El título admite una línea de hasta 140 caracteres.");
                }
                text.trim()
            }
            Detail::Note => text,
        };
        if current == text {
            return Ok(());
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if text.is_empty() {
            if let Some(fields) = item.as_object_mut() {
                fields.remove(field.key());
            }
        } else {
            item[field.key()] = json!(text);
        }
        self.commit(&key, item)
    }
    // All local edits and queue transitions commit atomically with the workspace.
    fn commit(&mut self, key: &str, next: Value) -> Result<()> {
        let old = std::mem::replace(&mut self.data["state"][key], next);
        self.dirty = true;
        if let Err(e) = self.flush() {
            self.data["state"][key] = old;
            return Err(e);
        }
        Ok(())
    }
    pub fn uncertain(&self, slot: usize) -> bool {
        self.enabled(slot) && self.data["state"][self.key(slot)]["pending"]["hold"] == true
    }
    pub fn queued(&self, slot: usize) -> bool {
        self.enabled(slot) && self.data["state"][self.key(slot)]["queued"].is_string()
    }
    pub fn queue(&mut self, slot: usize, text: &str) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if !item["pending"].is_object()
            || item["pending"]["hold"] == true
            || !item["queued"].is_null()
            || text.trim().is_empty()
            || item["draft"].as_str() != Some(text)
        {
            return Err("Cola no disponible o borrador distinto");
        }
        item["queued"] = json!(text);
        item["draft"] = json!("");
        self.commit(&key, item)
    }
    pub fn recover_pending(&mut self, slot: usize) -> Result<()> {
        if !self.uncertain(slot) {
            return Err("Sin pendiente para revisar");
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        let text = item["pending"]["text"]
            .as_str()
            .ok_or("Pendiente sin texto")?
            .to_owned();
        restore_queue(&mut item);
        prepend_draft(&mut item, &text);
        item["pending"] = Value::Null;
        self.commit(&key, item)
    }
    pub fn recover_queue(&mut self, slot: usize) -> Result<()> {
        if !self.queued(slot) {
            return Err("No hay cola disponible");
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        restore_queue(&mut item);
        self.commit(&key, item)
    }
    pub fn prepare_queued(&mut self, slot: usize) -> Result<Request> {
        if !self.queued(slot) {
            return Err("No hay cola disponible");
        }
        self.prepare_inner(slot, None)
    }
    pub fn prepare(&mut self, slot: usize, text: &str) -> Result<Request> {
        self.prepare_inner(slot, Some(text))
    }
    fn prepare_inner(&mut self, slot: usize, editor: Option<&str>) -> Result<Request> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        let (i, id) = self.routes[slot].clone();
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if !item["pending"].is_null() {
            return Err("envío pendiente");
        }
        let text = match editor {
            Some(t) if item["queued"].is_null() && item["draft"].as_str() == Some(t) => t,
            None => item["queued"].as_str().ok_or("cola vacía")?,
            _ => return Err("cola ocupada o borrador distinto"),
        };
        let p = outbox::pending(text, self.recent[i].get(&id).ok_or("sin historial")?)?;
        let profile = &self.data["profiles"][i];
        let request = Request {
            owner: (
                profile["userId"].as_str().unwrap().into(),
                profile["chatgptAccountId"].as_str().unwrap().into(),
            ),
            thread: id,
            text: text.into(),
            client: p["client"].as_str().unwrap().into(),
        };
        item["pending"] = p;
        if editor.is_some() {
            item["draft"] = json!("");
        } else {
            item["queued"] = Value::Null;
        }
        self.commit(&key, item)?;
        Ok(request)
    }
    pub fn response(&mut self, i: usize, id: &str, client: &str, status: State) {
        let Some(slot) = self
            .routes
            .iter()
            .position(|(owner, t)| *owner == i && t == id)
        else {
            return;
        };
        let key = self.key(slot);
        let item = &mut self.data["state"][&key];
        if item["pending"]["client"] != client {
            return;
        }
        match status {
            State::Accepted => item["pending"]["accepted"] = json!(true),
            State::Uncertain => {
                item["pending"]["hold"] = json!(true);
                restore_queue(item);
            }
            State::WrongOwner | State::NotSent => {
                restore_queue(item);
                let previous = item["pending"]["text"]
                    .as_str()
                    .unwrap_or_default()
                    .to_owned();
                prepend_draft(item, &previous);
                item["pending"] = Value::Null;
                if status == State::WrongOwner {
                    self.active[i] = false
                }
            }
        }
        self.dirty = true;
        let _ = self.flush();
    }
    pub fn observe(&mut self, i: usize, history: Option<History>) {
        self.active[i] = history.is_some();
        let Some(history) = history else {
            // A disconnect breaks the chain of verified observations.
            for (slot, (owner, _)) in self.routes.iter().enumerate() {
                if *owner != i {
                    continue;
                }
                let key = self.key(slot);
                let item = &mut self.data["state"][&key];
                if item["pending"].is_object() {
                    item["pending"]["hold"] = json!(true);
                    restore_queue(item);
                    self.dirty = true;
                }
            }
            let _ = self.flush();
            return;
        };
        for (slot, (owner, id)) in self.routes.iter().enumerate() {
            if *owner != i {
                continue;
            }
            let key = self.key(slot);
            let pending = &self.data["state"][&key]["pending"];
            if pending.is_null() {
                continue;
            }
            let Some(turns) = history.get(id) else {
                continue;
            };
            let result = outbox::receipt(pending, turns);
            if result != outbox::Receipt::Waiting {
                let item = &mut self.data["state"][&key];
                if result == outbox::Receipt::Recover {
                    restore_queue(item)
                }
                item["pending"] = Value::Null;
                self.dirty = true;
            }
        }
        self.recent[i] = history;
    }
    pub fn pending_text(&self, slot: usize) -> Option<&str> {
        if !self.enabled(slot) {
            return None;
        }
        self.data["state"][self.key(slot)]["pending"]["text"].as_str()
    }
    pub fn fields(&self, slot: usize, locked: bool) -> (&str, &str, bool) {
        let key = self.key(slot);
        let item = &self.data["state"][&key];
        if locked || self.position_of(slot).is_none() {
            return ("", "Cuenta bloqueada", false);
        }
        let pending = &item["pending"];
        let status = if self.error {
            "Error al guardar"
        } else if !self.enabled(slot) {
            "Sin conexión"
        } else if item["queued"].is_string() {
            "En cola · Recuperar"
        } else if pending.is_null() {
            "Enter para enviar"
        } else if pending["hold"] != true && pending["accepted"] == true {
            "En cola en Codex"
        } else {
            "Revisar en Codex"
        };
        (
            item["draft"].as_str().unwrap_or_default(),
            status,
            !pending.is_null(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const ID: &str = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    fn recent() -> History {
        History::from([(ID.into(), vec![])])
    }
    fn profile(home: &Path, u: &str) -> Value {
        json!({"home":home,"userId":u,"chatgptAccountId":"same","threads":[ID]})
    }
    #[test]
    fn same_thread_two_users_restart_and_guard() {
        let root = env::temp_dir().join(format!("CodexKeep-owners-{}", std::process::id()));
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let (_, mut d) =
            Desk::load(&root, Some(json!([profile(&a, "A"), profile(&b, "B")]))).unwrap();
        for i in 0..2 {
            d.observe(i, Some(recent()))
        }
        d.draft(0, "first".into());
        d.draft(1, "second".into());
        let req = d.prepare(0, "first").unwrap();
        assert!(d.prepare(0, "first").is_err());
        assert_eq!(req.owner.0, "A");
        assert!(!req.params().to_string().contains("second"));
        d.draft(0, "later".into());
        d.flush().unwrap();
        drop(d);
        let (_, mut next) = Desk::load(&root, None).unwrap();
        assert!(!next.enabled(0));
        assert_eq!(next.fields(0, true).0, "");
        for i in 0..2 {
            next.observe(i, Some(recent()))
        }
        assert_eq!(next.fields(0, false).0, "later");
        assert_eq!(next.fields(1, false).0, "second");
        assert!(next.prepare(0, "later").is_err());
        next.response(1, ID, &req.client, State::NotSent);
        assert!(next.fields(0, false).2);
        next.response(0, ID, &req.client, State::Uncertain);
        assert!(next.fields(0, false).2);
        let receipt = json!({"data":[{"id":"turn","status":"completed","items":[{"type":"userMessage","clientId":req.client,"content":[{"type":"text","text":"first"}]}]}]});
        next.observe(
            0,
            Some(History::from([(ID.into(), outbox::turns(&receipt))])),
        );
        assert!(!next.fields(0, false).2);
        assert_eq!(next.fields(0, false).0, "later");
        let req = next.prepare(1, "second").unwrap();
        next.response(1, ID, &req.client, State::WrongOwner);
        assert!(!next.enabled(1));
        assert!(next.enabled(0));
        next.observe(1, Some(recent()));
        assert_eq!(next.fields(1, false).0, "second");
        drop(next);
        for f in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(f)).unwrap()
        }
        for dir in [a, b, root] {
            fs::remove_dir(dir).unwrap()
        }
    }
    fn queued_fixture(name: &str) -> (PathBuf, Desk, Request) {
        let root = env::temp_dir().join(format!(
            "CodexKeep-queue-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let (_, mut d) =
            Desk::load(&root, Some(json!([profile(&a, "A"), profile(&b, "B")]))).unwrap();
        d.observe(0, Some(recent()));
        d.observe(1, Some(recent()));
        d.draft(1, "neighbor".into());
        d.draft(0, "first".into());
        let req = d.prepare(0, "first").unwrap();
        d.draft(0, "second".into());
        assert!(d.queue(0, "stale").is_err());
        d.queue(0, "second").unwrap();
        assert!(d.queued(0) && !d.queued(1));
        d.draft(0, "third".into());
        assert!(d.queue(0, "third").is_err());
        assert!(d.prepare_queued(0).is_err());
        (root, d, req)
    }
    fn cleanup(root: PathBuf, d: Desk) {
        drop(d);
        for f in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(f)).unwrap();
        }
        for f in ["a", "b"] {
            fs::remove_dir(root.join(f)).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
    fn delivered(d: &mut Desk, req: &Request) {
        let receipt = json!({"data":[{"id":"turn","status":"completed","items":[{"type":"userMessage","clientId":req.client,"content":[{"type":"text","text":req.text}]}]}]});
        d.observe(
            0,
            Some(History::from([(ID.into(), outbox::turns(&receipt))])),
        );
    }
    #[test]
    fn interrupted_snapshot_does_not_release_queue() {
        let (root, mut d, req) = queued_fixture("partial");
        for end in [Value::Null, json!(123)] {
            let data = json!({"data":[{"id":"turn","status":"interrupted","completedAt":end,"items":[{"type":"userMessage","clientId":req.client}]}]});
            d.observe(0, Some(History::from([(ID.into(), outbox::turns(&data))])));
            assert_eq!(d.queued(0), end.is_null());
            assert_eq!(d.fields(0, false).2, end.is_null());
            assert!(d.prepare_queued(0).is_err());
        }
        assert_eq!(d.fields(0, false).0, "second\r\n\r\nthird");
        cleanup(root, d)
    }
    #[test]
    fn queue_promoted_once_after_receipt() {
        let (root, mut d, req) = queued_fixture("promote");
        d.response(0, ID, &req.client, State::Accepted);
        assert!(d.prepare_queued(0).is_err());
        delivered(&mut d, &req);
        assert!(d.prepare(0, "third").is_err());
        assert!(d.prepare_queued(1).is_err());
        let next = d.prepare_queued(0).unwrap();
        assert_eq!(next.text, "second");
        assert_eq!(next.owner, req.owner);
        assert_ne!(next.client, req.client);
        assert!(d.prepare_queued(0).is_err());
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        d.observe(0, Some(recent()));
        assert!(d.uncertain(0));
        assert_eq!(d.pending_text(0), Some("second"));
        assert_eq!(d.fields(0, false).0, "third");
        assert!(!d.queued(0));
        cleanup(root, d);
    }
    #[test]
    fn queued_restart_recovers_without_replay() {
        let (root, mut d, req) = queued_fixture("restart");
        d.flush().unwrap();
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        d.observe(0, Some(recent()));
        d.observe(1, Some(recent()));
        assert!(d.queue(0, "second\r\n\r\nthird").is_err());
        delivered(&mut d, &req);
        assert!(d.prepare_queued(0).is_err());
        assert_eq!(d.fields(0, false).0, "second\r\n\r\nthird");
        assert_eq!(d.fields(1, false).0, "neighbor");
        cleanup(root, d);
    }
    #[test]
    fn disconnect_requires_review_and_never_replays() {
        let (root, mut d, req) = queued_fixture("disconnect");
        assert!(d.recover_pending(0).is_err());
        d.observe(0, None);
        assert!(d.recover_pending(0).is_err());
        d.observe(0, Some(recent()));
        assert!(!d.queued(0));
        assert!(d.uncertain(0));
        d.recover_pending(0).unwrap();
        assert!(d.recover_pending(0).is_err());
        d.response(0, ID, &req.client, State::Accepted);
        assert_eq!(d.fields(0, false).0, "first\r\n\r\nsecond\r\n\r\nthird");
        assert!(!d.fields(0, false).2);
        assert_eq!(d.fields(1, false).0, "neighbor");
        cleanup(root, d)
    }
    #[test]
    fn queue_recovery_manual_and_uncertain() {
        for manual in [true, false] {
            let (root, mut d, req) = queued_fixture("recover");
            if manual {
                d.recover_queue(0).unwrap();
                assert!(d.recover_queue(0).is_err());
            } else {
                d.response(0, ID, &req.client, State::Uncertain);
                assert!(d.uncertain(0));
                assert!(d.queue(0, "second\r\n\r\nthird").is_err());
            }
            assert_eq!(d.fields(0, false).0, "second\r\n\r\nthird");
            assert_eq!(d.pending_text(0), Some("first"));
            delivered(&mut d, &req);
            assert!(d.prepare_queued(0).is_err());
            cleanup(root, d);
        }
    }
    #[test]
    fn failed_promotion_preserves_queue_and_draft() {
        let (root, mut d, req) = queued_fixture("rollback");
        delivered(&mut d, &req);
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.prepare_queued(0).is_err());
        assert!(d.queued(0));
        assert_eq!(d.pending_text(0), None);
        assert_eq!(d.fields(0, false).0, "third");
        cleanup(root, d);
    }
    #[test]
    fn discard_all_restart_undo_preserves_owner_and_text() {
        let (root, mut d, req) = queued_fixture("discard");
        assert!(!d.can_undo() && d.undo().is_err());
        assert!(d.discard(0).is_err());
        delivered(&mut d, &req);
        assert!(d.discard(0).is_err()); // queued, even without pending
        d.recover_queue(0).unwrap();
        d.set_detail(0, Detail::Note, "private A").unwrap();
        d.move_card(0, 1).unwrap();
        d.discard(1).unwrap();
        assert_eq!(d.position_of(0), None);
        assert_eq!(d.position_of(1), Some(0));
        assert_eq!(d.slot_at(1), None);
        assert!(!d.enabled(0));
        assert_eq!(d.detail(0, Detail::Note), None);
        d.draft(0, "stale".into());
        assert!(d.prepare(0, "second\r\n\r\nthird").is_err());
        assert!(d.prepare_queued(0).is_err());
        assert!(d.move_card(0, 1).is_err());
        assert!(d.discard(1).is_err());
        d.discard(0).unwrap();
        assert_eq!(d.visible_count(), 0);
        assert_eq!(d.slot_at(0), None);
        assert!(d.can_undo());
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.visible_count(), 0);
        for i in 0..2 {
            d.observe(i, Some(recent()));
            assert!(!d.enabled(i));
        }
        d.undo().unwrap();
        assert_eq!(d.slot_at(0), Some(1));
        assert_eq!(d.fields(1, false).0, "neighbor");
        d.undo().unwrap();
        assert!(!d.can_undo());
        assert_eq!(d.slot_at(1), Some(0));
        assert_eq!(d.fields(0, false).0, "second\r\n\r\nthird");
        assert_eq!(d.detail(0, Detail::Note), Some("private A"));
        drop(d);
        let (_, d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.visible_count(), 2);
        assert!(!d.can_undo());
        cleanup(root, d);
    }
    #[test]
    fn offline_uncertain_and_failed_layout_preserve_mapping() {
        let (root, mut d, req) = queued_fixture("layout-failure");
        d.response(0, ID, &req.client, State::Uncertain);
        d.observe(0, None);
        assert!(d.discard(0).is_err());
        d.discard(1).unwrap();
        d.observe(0, Some(recent()));
        delivered(&mut d, &req);
        d.draft(0, "unsaved".into());
        let before = d.data.clone();
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.undo().is_err() && d.error);
        assert!(d.discard(0).is_err());
        assert!(d.dirty && d.can_undo());
        assert_eq!(d.data, before);
        assert_eq!(d.visible_count(), 1);
        assert_eq!(d.slot_at(0), Some(0));
        assert_eq!(d.position_of(1), None);
        cleanup(root, d);
    }
    #[test]
    fn validate_removal_stack_before_recovery() {
        let (root, d, _) = queued_fixture("invalid-hidden");
        let mut data = d.data.clone();
        assert!(removals(&data, &d.order, &d.routes).unwrap().is_empty());
        for hidden in [
            json!(null),
            json!([[1, 2]]),
            json!([[0, 0]]),
            json!([[1, 1], [1, 0]]),
            json!([[0, 0], [1, 0]]),
            json!([[0, 0], [1, 0], [2, 0]]),
        ] {
            data["hidden"] = hidden;
            assert!(removals(&data, &d.order, &d.routes).is_err());
        }
        data["hidden"] = json!([[1, 1]]);
        assert_eq!(removals(&data, &d.order, &d.routes).unwrap(), vec![(1, 1)]);
        data["hidden"] = json!([[0, 0], [1, 0]]);
        d.store.save(&data).unwrap();
        drop(d);
        assert!(Desk::load(&root, None).is_err());
        let v = Vault::open(&root).unwrap();
        assert_eq!(v.load().unwrap(), data);
        data["hidden"] = json!([]);
        v.save(&data).unwrap();
        drop(v);
        let (_, d) = Desk::load(&root, None).unwrap();
        cleanup(root, d);
    }
    #[test]
    fn order_requires_a_complete_permutation() {
        assert_eq!(display_order(&json!({}), 3).unwrap(), [0, 1, 2]);
        assert_eq!(
            display_order(&json!({"order":[2,0,1]}), 3).unwrap(),
            [2, 0, 1]
        );
        for bad in [
            json!([0, 0, 1]),
            json!([0, 1]),
            json!([0, 1, 3]),
            json!(null),
        ] {
            assert!(display_order(&json!({"order":bad}), 3).is_err());
        }
    }
    #[test]
    fn moving_between_accounts_preserves_delivery_and_restart() {
        let (root, mut d, req) = queued_fixture("order");
        d.set_detail(0, Detail::Note, "only A").unwrap();
        d.move_card(0, 1).unwrap();
        let first = d.slot_at(0).unwrap();
        assert_eq!(d.fields(first, false).0, "neighbor");
        assert_eq!(d.detail(first, Detail::Note), Some(""));
        let other = d.prepare(first, "neighbor").unwrap();
        assert_ne!(other.owner, req.owner);
        assert_eq!(other.thread, req.thread);
        d.response(1, ID, &other.client, State::NotSent);
        delivered(&mut d, &req);
        let second = d.slot_at(1).unwrap();
        let next = d.prepare_queued(second).unwrap();
        assert_eq!(next.owner, req.owner);
        assert_eq!(next.text, "second");
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        for i in 0..2 {
            d.observe(i, Some(recent()));
        }
        assert_eq!(d.slot_at(0), Some(first));
        assert_eq!(d.slot_at(1), Some(second));
        assert_eq!(d.fields(first, false).0, "neighbor");
        assert_eq!(d.fields(second, false).0, "third");
        assert_eq!(d.detail(second, Detail::Note), Some("only A"));
        assert!(d.move_card(0, 2).is_err());
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.move_card(1, 0).is_err());
        assert_eq!(d.slot_at(0), Some(first));
        cleanup(root, d)
    }
    #[test]
    fn private_details_follow_owner_and_never_enter_requests() {
        let (root, mut d, req) = queued_fixture("details");
        let note = "  private-note\r\nlínea dos 🧩  ";
        assert_eq!(d.detail(0, Detail::Alias), Some(""));
        d.set_detail(0, Detail::Alias, "  private-alias  ").unwrap();
        d.set_detail(0, Detail::Note, note).unwrap();
        assert_eq!(d.detail(1, Detail::Note), Some(""));
        d.set_detail(1, Detail::Note, "neighbor-note").unwrap();
        assert_eq!(d.fields(0, false).0, "third");
        assert_eq!(d.pending_text(0), Some("first"));
        delivered(&mut d, &req);
        let queued = d.prepare_queued(0).unwrap();
        assert_eq!(queued.text, "second");
        assert!(!queued.params().to_string().contains("private-"));
        let normal = d.prepare(1, "neighbor").unwrap();
        assert!(!normal.params().to_string().contains("neighbor-note"));
        let bytes = fs::read(root.join("workspace.dpapi")).unwrap();
        assert!(!bytes.windows(8).any(|s| s == b"private-"));
        drop(d);

        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.detail(0, Detail::Note), None);
        assert!(d.set_detail(0, Detail::Alias, "overwrite").is_err());
        assert_eq!(d.detail(usize::MAX, Detail::Note), None);
        for owner in 0..2 {
            d.observe(owner, Some(recent()));
        }
        assert_eq!(d.detail(0, Detail::Alias), Some("private-alias"));
        assert_eq!(d.detail(0, Detail::Note), Some(note));
        assert_eq!(d.detail(1, Detail::Note), Some("neighbor-note"));
        assert_eq!(d.detail(1, Detail::Alias), Some(""));
        d.set_detail(0, Detail::Alias, "   ").unwrap();
        d.set_detail(0, Detail::Note, "").unwrap();
        d.observe(1, None);
        assert_eq!(d.detail(1, Detail::Note), None);
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        for owner in 0..2 {
            d.observe(owner, Some(recent()));
        }
        assert_eq!(d.detail(0, Detail::Alias), Some(""));
        assert_eq!(d.detail(0, Detail::Note), Some(""));
        assert_eq!(d.detail(1, Detail::Note), Some("neighbor-note"));
        cleanup(root, d);
    }
    #[test]
    fn private_details_validate_utf16_and_rollback() {
        let (root, mut d, _) = queued_fixture("detail-failure");
        let alias = "🧩".repeat(70);
        d.set_detail(0, Detail::Alias, &alias).unwrap();
        assert!(d
            .set_detail(0, Detail::Alias, &format!("{alias}x"))
            .is_err());
        assert!(d.set_detail(0, Detail::Alias, "one\ntwo").is_err());
        assert!(d.set_detail(0, Detail::Note, "hidden\0text").is_err());
        let long = "multiline\n".repeat(150);
        d.set_detail(0, Detail::Note, &long).unwrap();
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.set_detail(0, Detail::Note, "").is_err());
        assert!(d.set_detail(0, Detail::Alias, "changed").is_err());
        assert!(d.error);
        assert_eq!(d.detail(0, Detail::Note), Some(long.as_str()));
        assert_eq!(d.detail(0, Detail::Alias), Some(alias.as_str()));
        assert!(d.queued(0));
        assert_eq!(d.fields(0, false).0, "third");
        cleanup(root, d);
    }
    #[test]
    fn failed_storage_blocks_dispatch() {
        let root = env::temp_dir().join(format!("CodexKeep-failure-{}", std::process::id()));
        let (_, mut d) = Desk::load(&root, Some(json!([profile(&root, "test")]))).unwrap();
        d.observe(0, Some(recent()));
        d.draft(0, "unsent".into());
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.prepare(0, "unsent").is_err());
        assert!(d.error);
        assert_eq!(d.fields(0, false).0, "unsent");
        assert!(!d.fields(0, false).2);
        drop(d);
        for f in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(f)).unwrap()
        }
        fs::remove_dir(root).unwrap();
    }
}
