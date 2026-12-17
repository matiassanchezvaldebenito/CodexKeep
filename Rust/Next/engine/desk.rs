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
                | "diag"
                | "read"
                | "draft"
                | "attach"
                | "drop"
                | "paste"
                | "removeFile"
                | "send"
                | "queue"
                | "cancelNext"
                | "more"
                | "resolve"
                | "withdraw"
                | "direct"
                | "interrupt"
                | "open"
                | "move"
                | "add"
                | "discard"
                | "undo"
                | "rename"
                | "note"
                | "repo"
                | "copy"
                | "link"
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
    // Routes are grouped by profile. A route change reindexes the entire layout atomically.
    pub routes: Vec<(usize, String)>,
    // Worker replies use profile and thread ID, never display positions or slots.
    order: Vec<usize>,
    // Oldest removal first. The hidden slots form the suffix of order.
    hidden: Vec<(usize, usize)>,
    active: Vec<bool>,
    // Opt-in for this session only. Slots can be reindexed by another profile.
    pub streams: std::collections::HashMap<String, crate::stream::Live>,
    pub writers: std::collections::HashMap<(usize, String), std::sync::mpsc::Sender<()>>,
    direct_routes: std::collections::HashSet<(usize, String)>,
    recent: Vec<History>,
    pub branches: std::collections::HashMap<(usize, String), (String, bool)>,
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
            let homes: Vec<_> = profiles.iter().map(|p| p.home.clone()).collect();
            for p in profiles {
                crate::accounts::check_home(p.home.as_deref(), &homes)?;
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
    let (profiles, d) = Desk::load_or_create(&root, init, || {
        let mut rpc = crate::reader::Reader::open(Path::new(&args[1]))?;
        rpc.identity()
    })?;
    Ok((args[1].clone().into(), profiles, d))
}
fn file_paths(value: &Value) -> Vec<String> {
    value
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .map(str::to_owned)
        .collect()
}
fn merge_paths(mut first: Vec<String>, second: &[String]) -> Vec<String> {
    let mut seen = std::collections::HashSet::new();
    first.extend_from_slice(second);
    first.retain(|path| seen.insert(path.replace('/', "\\").to_lowercase()));
    first
}
// Recovery must keep even missing files.
// Revalidate before dispatch and let the user remove individual files.
fn restore_files(item: &mut Value, files: Vec<String>) {
    if !files.is_empty() {
        item["files"] = json!(merge_paths(files, &file_paths(&item["files"])));
    }
}
// Preserve both texts, including whitespace or an intentional repeated prompt.
fn prepend_draft(item: &mut Value, text: &str) {
    if text.is_empty() {
        return;
    }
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
        let files = file_paths(&item["queuedFiles"]);
        restore_files(item, files);
        item["queuedFiles"] = Value::Null;
        item["queued"] = Value::Null;
    }
}
fn restore_pending(item: &mut Value) {
    restore_queue(item);
    let pending = item["pending"].take();
    prepend_draft(item, pending["text"].as_str().unwrap_or_default());
    restore_files(item, file_paths(&pending["files"]));
}
fn can_interrupt(p: &Value) -> bool {
    p["direct"] == true
        && p["hold"] != true
        && p["interrupting"] != true
        && p["turnId"].as_str().is_some_and(|s| !s.trim().is_empty())
}
fn begin_interrupt(item: &mut Value) {
    // Preserve the active turn until a terminal receipt. An interrupt ACK
    // alone is insufficient, and a racing completion cannot promote a queue.
    item["pending"]["interrupting"] = json!(true);
    restore_queue(item);
}
fn record_response(item: &mut Value, status: State) {
    let pending = &mut item["pending"];
    match status {
        State::Started(id)
            if pending["direct"] == true
                && !id.trim().is_empty()
                && pending["after"] != id
                && (pending["turnId"].is_null() || pending["turnId"] == id) =>
        {
            pending["turnId"] = json!(id);
        }
        State::Accepted(id) if pending["direct"] != true && !id.trim().is_empty() => {
            pending["accepted"] = json!(true);
            pending["queueId"] = json!(id);
        }
        State::WrongOwner | State::NotSent if pending["turnId"].is_null() => restore_pending(item),
        _ => {
            pending["hold"] = json!(true);
            restore_queue(item);
        }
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
    let invalid = "Historial de cuadros retirados no válido";
    let Some(saved) = data.get("hidden") else {
        return if order.len() <= sync::MAX_VISIBLE {
            Ok(Vec::new())
        } else {
            Err(invalid)
        };
    };
    let stack: Vec<(usize, usize)> = serde_json::from_value(saved.clone()).map_err(|_| invalid)?;
    let visible = order.len().checked_sub(stack.len()).ok_or(invalid)?;
    if visible > sync::MAX_VISIBLE || stack.len() > sync::MAX_HIDDEN {
        return Err(invalid);
    }
    for (i, &(slot, position)) in stack.iter().enumerate() {
        // order is already a complete permutation. Validate the original
        // position against the number of panes just before that removal.
        if order[visible + i] != slot
            || position >= (order.len() - i).min(sync::MAX_VISIBLE)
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
        self.save_routes(self.data.clone(), self.routes.clone(), order, hidden)
    }
    // Commit profile membership, order, undo stack and drafts together.
    // On failure all previous in-memory routes and editor state remain intact.
    fn save_routes(
        &mut self,
        mut next: Value,
        routes: Vec<(usize, String)>,
        order: Vec<usize>,
        hidden: Vec<(usize, usize)>,
    ) -> Result<()> {
        next["order"] = json!(order);
        next["hidden"] = json!(hidden);
        if let Err(e) = self.store.save(&next) {
            self.error = true;
            return Err(e);
        }
        self.data = next;
        self.routes = routes;
        self.order = order;
        self.hidden = hidden;
        self.error = false;
        self.dirty = false;
        Ok(())
    }
    pub fn metadata(&self, slot: usize) -> Option<(&str, &str)> {
        if !self.enabled(slot) {
            return None;
        }
        let item = &self.data["state"][self.key(slot)];
        Some((item["title"].as_str()?, item["cwd"].as_str()?))
    }
    pub fn remember_metadata(&mut self, slot: usize, title: &str, cwd: &str) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        if cwd.is_empty()
            || self
                .metadata(slot)
                .is_some_and(|(_, path)| !path.is_empty())
        {
            return Ok(());
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if !item.is_null() && !item.is_object() {
            return Err("Estado de hilo incorrecto");
        }
        if item["title"].is_null() {
            item["title"] = json!(title);
        }
        if item["cwd"].as_str().is_none_or(str::is_empty) {
            item["cwd"] = json!(cwd);
        }
        self.commit(&key, item)
    }
    // The worker has already checked the live identity and verified this
    // specific ID. Recheck the local session before changing its routes.
    pub fn add_thread(&mut self, owner: usize, id: &str, title: &str, cwd: &str) -> Result<()> {
        if self.active.get(owner) != Some(&true) {
            return Err("cuenta sin verificar");
        }
        if self.visible_count() >= sync::MAX_VISIBLE {
            return Err("Ya hay seis cuadros activos.");
        }
        let mut routes = self.routes.clone();
        let mut order = self.order.clone();
        let mut hidden = self.hidden.clone();
        let mut data = self.data.clone();
        let slot = if let Some(slot) = routes
            .iter()
            .position(|(i, t)| *i == owner && t.eq_ignore_ascii_case(id))
        {
            let index = hidden
                .iter()
                .position(|(s, _)| *s == slot)
                .ok_or("El hilo ya está visible.")?;
            hidden.remove(index);
            order.remove(self.visible_count() + index);
            slot
        } else {
            let threads = data["profiles"][owner]["threads"]
                .as_array_mut()
                .ok_or("perfil inválido")?;
            threads.push(json!(id));
            sync::desk_profiles(&data["profiles"])?;
            // Insertion into an earlier profile shifts slots for later profiles.
            let insert = routes.partition_point(|(i, _)| *i <= owner);
            routes.insert(insert, (owner, id.to_owned()));
            for s in order.iter_mut().chain(hidden.iter_mut().map(|(s, _)| s)) {
                if *s >= insert {
                    *s += 1;
                }
            }
            insert
        };
        order.insert(self.visible_count(), slot);
        let key = state_key(&data, &routes[slot]);
        let item = &mut data["state"][&key];
        if !item.is_null() && !item.is_object() {
            return Err("Estado de hilo incorrecto");
        }
        if !removable(item) {
            return Err("Hay un envío pendiente para ese hilo.");
        }
        item["title"] = json!(title);
        item["cwd"] = json!(cwd);
        self.save_routes(data, routes, order, hidden)?;
        // Never submit against stale history from a previously removed route.
        self.recent[owner].remove(&self.routes[slot].1);
        self.more[owner].remove(&self.routes[slot].1);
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
        if hidden.len() <= sync::MAX_HIDDEN {
            return self.save_layout(next, hidden);
        }
        // Evict only the route. Its private state stays keyed by identity and
        // thread, so selecting that thread again brings back drafts and notes.
        let (expired, _) = hidden.remove(0);
        let mut routes = self.routes.clone();
        let (owner, id) = routes.remove(expired);
        let mut data = self.data.clone();
        data["profiles"][owner]["threads"]
            .as_array_mut()
            .ok_or("perfil inválido")?
            .retain(|v| v.as_str() != Some(id.as_str()));
        next.retain(|s| *s != expired);
        for s in next.iter_mut().chain(hidden.iter_mut().map(|(s, _)| s)) {
            if *s > expired {
                *s -= 1;
            }
        }
        self.save_routes(data, routes, next, hidden)?;
        self.recent[owner].remove(&id);
        self.more[owner].remove(&id);
        Ok(())
    }
    pub fn can_undo(&self) -> bool {
        self.visible_count() < sync::MAX_VISIBLE && !self.hidden.is_empty()
    }
    pub fn undo(&mut self) -> Result<()> {
        if !self.can_undo() {
            return Err("No hay espacio o cuadros para recuperar");
        }
        let mut hidden = self.hidden.clone();
        let (slot, position) = hidden.pop().ok_or("No hay cuadros para recuperar")?;
        let mut next = self.order.clone();
        if next.pop() != Some(slot) || position > self.visible_count() {
            return Err("Historial de cuadros retirados no válido");
        }
        next.insert(position, slot);
        self.save_layout(next, hidden)
    }
    #[cfg(test)]
    pub fn load(root: &Path, init: Option<Value>) -> Result<(Vec<Profile>, Self)> {
        Self::load_or_create(root, init, || Err("Falta un espacio cifrado compatible."))
    }
    fn initial_workspace((user, workspace): &sync::Owner) -> Value {
        let profiles = json!([{"userId":user,"chatgptAccountId":workspace,"threads":[]}]);
        json!({"version":1,"profiles":profiles,"state":{}})
    }
    fn load_or_create(
        root: &Path,
        init: Option<Value>,
        identity: impl FnOnce() -> Result<sync::Owner>,
    ) -> Result<(Vec<Profile>, Self)> {
        let store = Vault::open(root)?;
        let mut data = store.load()?;
        if let Some(config) = init {
            if data != json!({}) {
                // Only replace the exact first-run placeholder. An empty view
                // can still have hidden routes, drafts or other private state.
                let profiles = sync::desk_profiles(&data["profiles"])?;
                let owner = profiles[0].owner.as_ref().ok_or("Perfil sin verificar")?;
                let mut placeholder = Self::initial_workspace(owner);
                if let Some(choice) = data.get("shortcut") {
                    placeholder["shortcut"] = choice.clone();
                }
                if data != placeholder {
                    return Err("Ya hay datos. Abre sin importar de nuevo.");
                }
            }
            sync::parse_profiles(&config)?;
            let shortcut = data.get("shortcut").cloned();
            data = json!({"version":1,"profiles":config,"state":{}});
            if let Some(choice) = shortcut {
                data["shortcut"] = choice;
            }
            store.save(&data)?;
        } else if data == json!({}) {
            data = Self::initial_workspace(&identity()?);
            sync::desk_profiles(&data["profiles"])?;
            store.save(&data)?;
        }
        if data["version"] != 1 || !data["state"].is_object() {
            return Err("Falta un espacio cifrado compatible.");
        }
        let profiles = sync::desk_profiles(&data["profiles"])?;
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
            for paths in [
                &item["files"],
                &item["queuedFiles"],
                &item["pending"]["files"],
            ] {
                if !paths.is_null()
                    && !paths
                        .as_array()
                        .is_some_and(|a| a.iter().all(Value::is_string))
                {
                    return Err("Adjuntos cifrados no válidos");
                }
            }
            if item["queued"].is_null()
                && item["queuedFiles"]
                    .as_array()
                    .is_some_and(|a| !a.is_empty())
            {
                return Err("Adjuntos sin cola");
            }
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
                streams: Default::default(),
                writers: Default::default(),
                direct_routes: Default::default(),
                recent: vec![History::new(); n],
                branches: Default::default(),
                more: vec![Default::default(); n],
                dirty: false,
                error: false,
            },
        ))
    }
    fn key(&self, slot: usize) -> String {
        state_key(&self.data, &self.routes[slot])
    }
    pub fn profiles(&self) -> &Value {
        &self.data["profiles"]
    }
    // Commit once, then close immediately. Live reader indices never change.
    pub fn save_accounts_for_restart(&mut self, change: crate::accounts::Change) -> Result<()> {
        self.flush()?;
        let mut data = self.data.clone();
        if let crate::accounts::Change::Remove(index) = &change {
            let keep = |slot: usize| self.routes[slot].0 != *index;
            if !self.order[..self.visible_count()].iter().copied().all(keep) {
                return Err("Retira primero los cuadros de la cuenta.");
            }
            if self.routes.iter().any(|r| r.0 == *index) {
                // Retire only this account's undo entries. Private state remains
                // keyed by identity. Slots belonging to other readers shift left.
                let remap = |slot: usize| (0..slot).filter(|&s| keep(s)).count();
                let order: Vec<_> = self
                    .order
                    .iter()
                    .copied()
                    .filter(|&s| keep(s))
                    .map(remap)
                    .collect();
                let hidden: Vec<_> = self
                    .hidden
                    .iter()
                    .filter(|(s, _)| keep(*s))
                    .enumerate()
                    .map(|(i, &(s, p))| (remap(s), p.min(order.len() - i - 1)))
                    .collect();
                data["profiles"][*index]["threads"] = json!([]);
                data["order"] = json!(order);
                data["hidden"] = json!(hidden);
            }
        }
        let next = crate::accounts::edit(&data, change)?;
        let routes: Vec<_> = sync::desk_profiles(&next["profiles"])?
            .into_iter()
            .enumerate()
            .flat_map(|(i, p)| p.ids.into_iter().map(move |id| (i, id)))
            .collect();
        removals(&next, &display_order(&next, routes.len())?, &routes)?;
        self.store.save(&next)
    }
    pub fn shortcut(&self) -> usize {
        self.data["shortcut"].as_u64().unwrap_or(0) as usize
    }
    pub fn set_shortcut(&mut self, choice: usize) -> Result<()> {
        let old = self.shortcut();
        self.data["shortcut"] = json!(choice);
        self.dirty = true;
        if let Err(reason) = self.flush() {
            self.data["shortcut"] = json!(old);
            return Err(reason);
        }
        Ok(())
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
    fn unread_reply(&self, slot: usize) -> Option<&str> {
        if !self.enabled(slot) {
            return None;
        }
        let (owner, id) = &self.routes[slot];
        let reply = self.recent[*owner].get(id)?.first()?.completed_reply()?;
        (self.data["state"][self.key(slot)]["lastReadTurn"] != reply).then_some(reply)
    }
    pub fn unread(&self, slot: usize) -> bool {
        self.unread_reply(slot).is_some()
    }
    pub fn mark_read(&mut self, slot: usize) -> bool {
        let Some(reply) = self.unread_reply(slot) else {
            return false;
        };
        let key = self.key(slot);
        let marker = json!(reply);
        self.data["state"][key]["lastReadTurn"] = marker;
        self.dirty = true;
        true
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
    // The selector returns absolute Windows paths. Keep disconnected folders
    // for later display, without probing a drive on the UI thread.
    fn repository_folder(folder: &str) -> Result<String> {
        let invalid = "Selecciona carpetas locales con rutas absolutas.";
        let path = Path::new(folder);
        if !path.is_absolute()
            || !matches!(
                path.components().next(),
                Some(std::path::Component::Prefix(p)) if matches!(p.kind(), std::path::Prefix::Disk(_))
            )
        {
            return Err(invalid);
        }
        let mut normalized = folder[..2].to_owned();
        normalized.push('\\');
        for part in folder[2..]
            .split(['\\', '/'])
            .filter(|s| !s.is_empty() && *s != ".")
        {
            if !crate::repo::safe_name(part) {
                return Err(invalid);
            }
            if normalized.len() > 3 {
                normalized.push('\\');
            }
            normalized.push_str(part);
        }
        Ok(normalized)
    }
    pub fn repositories(&self, slot: usize) -> Vec<String> {
        if !self.enabled(slot) {
            return Vec::new();
        }
        self.data["state"][self.key(slot)]["repositories"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .map(str::to_owned)
            .collect()
    }
    pub fn set_repositories(&mut self, slot: usize, folders: &[String]) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        let mut seen = std::collections::HashSet::new();
        let mut next = Vec::new();
        for folder in folders {
            let path = Self::repository_folder(folder)?;
            if seen.insert(path.to_lowercase()) {
                next.push(path);
            }
        }
        if self.repositories(slot) == next {
            return Ok(());
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if next.is_empty() {
            if let Some(fields) = item.as_object_mut() {
                fields.remove("repositories");
            }
        } else {
            item["repositories"] = json!(next);
        }
        self.commit(&key, item)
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
    pub fn files(&self, slot: usize) -> Vec<String> {
        if !self.enabled(slot) {
            return Vec::new();
        }
        file_paths(&self.data["state"][self.key(slot)]["files"])
    }
    pub fn attach(&mut self, slot: usize, paths: &[String]) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        let current = self.files(slot);
        let next = merge_paths(current.clone(), paths);
        crate::attachments::validate(&next)?;
        if next == current {
            return Ok(());
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        item["files"] = json!(next);
        self.commit(&key, item)
    }
    pub fn remove_file(&mut self, slot: usize, index: usize) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        let mut next = self.files(slot);
        if index >= next.len() {
            return Err("Adjunto no disponible");
        }
        next.remove(index);
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        item["files"] = json!(next);
        self.commit(&key, item)
    }
    pub fn direct(&self, slot: usize) -> bool {
        self.enabled(slot) && self.direct_routes.contains(&self.routes[slot])
    }
    pub fn toggle_direct(&mut self, slot: usize) -> Result<()> {
        if !self.enabled(slot) {
            return Err("cuenta sin verificar");
        }
        if !removable(&self.data["state"][self.key(slot)]) {
            return Err("Revisa el envío o la cola antes de cambiar de modo.");
        }
        let route = &self.routes[slot];
        if !self.direct_routes.remove(route) {
            self.direct_routes.insert(route.clone());
        }
        Ok(())
    }
    pub fn client(&self, slot: usize) -> Option<&str> {
        if !self.enabled(slot) {
            return None;
        }
        self.data["state"][self.key(slot)]["pending"]["client"]
            .as_str()
            .filter(|c| !c.trim().is_empty())
    }
    // An unresolved direct turn survives restart. The opt-in for new turns does not.
    pub fn pending_direct(&self, slot: usize) -> bool {
        self.enabled(slot) && self.data["state"][self.key(slot)]["pending"]["direct"] == true
    }
    pub fn preview(&self, slot: usize) -> Option<&str> {
        if self.streams.is_empty() || !self.active_direct(slot) {
            return None;
        }
        let (owner, id) = &self.routes[slot];
        let pending = &self.data["state"][self.key(slot)]["pending"];
        let live = self.streams.get(self.client(slot)?)?;
        let (item, text) = live.latest.as_ref()?;
        (!text.is_empty() && outbox::preview_allowed(self.recent[*owner].get(id)?, pending, item))
            .then_some(text)
    }
    pub fn active_direct(&self, slot: usize) -> bool {
        self.client(slot).is_some() && can_interrupt(&self.data["state"][self.key(slot)]["pending"])
    }
    // A temporary reader outage requires manual review, but the original
    // writer can still stop its own turn after this account reconnects.
    pub fn can_stop(&self, slot: usize) -> bool {
        let Some(client) = self.client(slot) else {
            return false;
        };
        let pending = &self.data["state"][self.key(slot)]["pending"];
        self.writers
            .contains_key(&(self.routes[slot].0, client.to_owned()))
            && pending["direct"] == true
            && pending["interrupting"] != true
            && pending["interruptUncertain"] != true
            && pending["turnId"]
                .as_str()
                .is_some_and(|id| !id.trim().is_empty())
    }
    pub fn interrupting(&mut self, slot: usize) -> Result<()> {
        if !self.can_stop(slot) {
            return Err("No hay un turno directo activo.");
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        begin_interrupt(&mut item);
        self.commit(&key, item)
    }
    pub fn interrupt_failed(&mut self, slot: usize, attempted: bool) -> Result<()> {
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if item["pending"]["interrupting"] == true {
            item["pending"]["interrupting"] = Value::Null;
            if attempted {
                item["pending"]["interruptUncertain"] = json!(true);
                item["pending"]["hold"] = json!(true);
            }
            self.commit(&key, item)?;
        }
        Ok(())
    }
    pub fn working(&self) -> bool {
        self.routes.iter().enumerate().any(|(slot, _)| {
            self.enabled(slot)
                && !self.uncertain(slot)
                && (self.pending_text(slot).is_some() || self.queued(slot))
        })
    }
    pub fn needs_review(&self) -> bool {
        self.error
            || self.routes.iter().enumerate().any(|(slot, _)| {
                let pending = &self.data["state"][self.key(slot)]["pending"];
                pending.is_object() && (pending["hold"] == true || !self.enabled(slot))
            })
    }
    pub fn completed(&self, owner: usize, history: &History) -> bool {
        self.routes.iter().enumerate().any(|(slot, (i, id))| {
            if *i != owner || !self.enabled(slot) || self.uncertain(slot) {
                return false;
            }
            let pending = &self.data["state"][self.key(slot)]["pending"];
            pending.is_object()
                && history.get(id).is_some_and(|turns| {
                    outbox::receipt(pending, turns) == outbox::Receipt::Completed
                })
        })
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
        let files = file_paths(&item["files"]);
        if !item["pending"].is_object()
            || item["pending"]["hold"] == true
            || item["pending"]["interrupting"] == true
            || !item["queued"].is_null()
            || (text.trim().is_empty() && files.is_empty())
            || item["draft"].as_str().unwrap_or_default() != text
        {
            return Err("Cola no disponible o borrador distinto");
        }
        crate::attachments::validate(&files)?;
        item["queuedFiles"] = json!(files);
        item["files"] = Value::Null;
        item["queued"] = json!(text);
        item["draft"] = json!("");
        self.commit(&key, item)
    }
    pub fn target(&self, slot: usize) -> Option<crate::withdraw::Target> {
        if !self.enabled(slot) || self.pending_direct(slot) {
            return None;
        }
        let pending = &self.data["state"][self.key(slot)]["pending"];
        Some(crate::withdraw::Target {
            client: pending["client"].as_str()?.to_owned(),
            thread: self.routes[slot].1.clone(),
            queued: pending["queueId"].as_str().map(str::to_owned),
        })
    }
    pub fn pause_for_review(&mut self, slot: usize) -> Result<()> {
        if self.client(slot).is_none() {
            return Err("El envío ya no está pendiente.");
        }
        if self.uncertain(slot) {
            return Ok(());
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        item["pending"]["hold"] = json!(true);
        restore_queue(&mut item);
        self.commit(&key, item)
    }
    pub fn recover_pending(&mut self, slot: usize) -> Result<()> {
        if !self.uncertain(slot) {
            return Err("Sin pendiente para revisar");
        }
        let key = self.key(slot);
        let mut item = self.data["state"][&key].clone();
        if !item["pending"]["text"].is_string() {
            return Err("Pendiente sin texto");
        }
        restore_pending(&mut item);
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
            Some(t)
                if item["queued"].is_null() && item["draft"].as_str().unwrap_or_default() == t =>
            {
                t
            }
            None => item["queued"].as_str().ok_or("cola vacía")?,
            _ => return Err("cola ocupada o borrador distinto"),
        };
        let source = if editor.is_some() {
            "files"
        } else {
            "queuedFiles"
        };
        let files = file_paths(&item[source]);
        if let Err(e) = crate::attachments::validate(&files) {
            if editor.is_none() {
                self.recover_queue(slot)?;
            }
            return Err(e);
        }
        let mut p = outbox::pending_with_files(
            text,
            &files,
            self.recent[i].get(&id).ok_or("sin historial")?,
        )?;
        let direct = self.direct(slot);
        p["direct"] = json!(direct);
        let profile = &self.data["profiles"][i];
        let request = Request {
            direct,
            follow_up_to: if editor.is_none() {
                Some(
                    p["after"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .ok_or("No se confirmó el turno anterior")?
                        .into(),
                )
            } else {
                None
            },
            owner: (
                profile["userId"].as_str().unwrap().into(),
                profile["chatgptAccountId"].as_str().unwrap().into(),
            ),
            thread: id,
            text: text.into(),
            files,
            client: p["client"].as_str().unwrap().into(),
        };
        item[source] = Value::Null;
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
        if status == State::WrongOwner {
            self.active[i] = false;
        }
        record_response(item, status);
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
            if result == outbox::Receipt::Review {
                if pending["hold"] != true {
                    let item = &mut self.data["state"][&key];
                    item["pending"]["hold"] = json!(true);
                    restore_queue(item);
                    self.dirty = true;
                }
            } else if result != outbox::Receipt::Waiting {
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
        } else if pending["direct"] == true && pending["hold"] == true {
            "Directo · Revisar envío"
        } else if pending["interrupting"] == true {
            "Directo · Interrumpiendo"
        } else if self.direct(slot) && item["queued"].is_string() {
            "Directo · En cola · Recuperar"
        } else if item["queued"].is_string() {
            "En cola · Recuperar"
        } else if pending.is_null()
            && !self.recent[self.routes[slot].0].contains_key(&self.routes[slot].1)
        {
            "Cargando historial · Espera para enviar"
        } else if pending["direct"] == true {
            if can_interrupt(pending) {
                "Directo · En curso"
            } else {
                "Directo · Iniciando"
            }
        } else if self.direct(slot) {
            "Directo · Enter para enviar"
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
    fn read_marker_is_private_and_requires_a_visible_completed_reply() {
        let root = env::temp_dir().join(format!("CodexKeep-read-{}", std::process::id()));
        let a = root.join("a");
        let b = root.join("b");
        fs::create_dir_all(&a).unwrap();
        fs::create_dir_all(&b).unwrap();
        let (_, mut d) =
            Desk::load(&root, Some(json!([profile(&a, "A"), profile(&b, "B")]))).unwrap();
        let history = |id: &str, status: &str, hidden: bool| {
            let turns = outbox::turns(&json!({"data":[{"id":id,"status":status,"items":[{
                "type":"agentMessage","text":"same","moderation":{"moderated":hidden}
            }]}]}));
            Some(History::from([(ID.into(), turns)]))
        };
        for i in 0..2 {
            d.observe(i, history("first", "completed", false));
            assert!(d.unread(i));
        }
        assert!(d.mark_read(0));
        assert!(!d.mark_read(0));
        assert!(d.unread(1));
        d.flush().unwrap();
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert!(!d.mark_read(1));
        for i in 0..2 {
            d.observe(i, history("first", "completed", false));
        }
        assert!(!d.unread(0));
        assert!(d.unread(1));
        for (status, hidden) in [("inProgress", false), ("interrupted", false), ("completed", true)] {
            d.observe(0, history("next", status, hidden));
            assert!(!d.mark_read(0));
        }
        d.observe(0, history("next", "completed", false));
        assert!(d.unread(0));
        d.observe(0, None);
        assert!(!d.unread(0));
        assert!(!d.mark_read(0));
        drop(d);
        for f in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(f)).unwrap()
        }
        for dir in [a, b, root] {
            fs::remove_dir(dir).unwrap()
        }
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
    fn empty_fixture(name: &str) -> (PathBuf, Desk) {
        let root = env::temp_dir().join(format!(
            "CodexKeep-empty-{name}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        for f in ["a", "b"] {
            fs::create_dir_all(root.join(f)).unwrap();
        }
        assert!(Desk::load_or_create(&root, None, || Err("offline")).is_err());
        let (profiles, d) =
            Desk::load_or_create(&root, None, || Ok(("user".into(), "workspace".into()))).unwrap();
        assert!(profiles[0].ids.is_empty());
        assert_eq!(d.visible_count(), 0);
        (root, d)
    }
    #[test]
    fn import_after_first_open_only_replaces_pristine_workspace() {
        let (root, d) = empty_fixture("import");
        let initial = d.data.clone();
        drop(d);
        let config = json!([profile(&root.join("a"), "A"), profile(&root.join("b"), "B")]);
        assert!(Desk::load(&root, Some(json!([]))).is_err());
        let (_, d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.data, initial);
        drop(d);
        let (_, mut d) = Desk::load(&root, Some(config.clone())).unwrap();
        assert_eq!(d.visible_count(), 2);
        d.observe(0, Some(recent()));
        d.draft(0, "private".into());
        d.discard(0).unwrap();
        d.discard(0).unwrap();
        assert_eq!(d.visible_count(), 0);
        let saved = d.data.clone();
        drop(d);
        assert!(Desk::load(&root, Some(config)).is_err());
        let (_, d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.data, saved);
        cleanup(root, d);
    }
    #[test]
    fn first_open_pins_owner_and_keeps_metadata_separate() {
        let (root, mut d) = empty_fixture("first");
        assert!(d.add_thread(0, ID, "title", "path").is_err());
        d.observe(0, Some(History::new()));
        assert!(d.add_thread(0, "invalid", "title", "path").is_err());
        d.add_thread(0, ID, "title", "path").unwrap();
        assert!(d.fields(0, false).1.starts_with("Cargando historial"));
        assert!(d.prepare(0, "early").is_err());
        d.observe(0, Some(recent()));
        assert_eq!(d.fields(0, false).1, "Enter para enviar");
        d.set_detail(0, Detail::Alias, "alias").unwrap();
        assert!(d
            .add_thread(0, &ID.to_uppercase(), "other", "other")
            .is_err());
        drop(d);
        let (profiles, mut d) = Desk::load_or_create(&root, None, || panic!()).unwrap();
        assert_eq!(profiles[0].owner, Some(("user".into(), "workspace".into())));
        assert_eq!(d.metadata(0), None);
        d.observe(0, Some(recent()));
        assert_eq!(d.metadata(0), Some(("title", "path")));
        assert_eq!(d.detail(0, Detail::Alias), Some("alias"));
        cleanup(root, d);
    }
    #[test]
    fn insertion_reindexes_hidden_routes_without_mixing_owners() {
        let (root, mut d, req) = queued_fixture("insert");
        d.discard(1).unwrap();
        let other = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
        d.add_thread(0, other, "other", "dir").unwrap();
        assert_eq!(d.hidden, [(2, 1)]);
        assert_eq!(d.metadata(2), None);
        d.add_thread(1, ID, "restored", "b").unwrap();
        assert_eq!(d.order, [0, 1, 2]);
        assert!(!d.can_undo());
        assert_eq!(d.metadata(2), Some(("restored", "b")));
        assert_eq!(d.fields(2, false).0, "neighbor");
        assert!(d.prepare(2, "neighbor").is_err());
        assert_eq!(d.pending_text(0), Some("first"));
        delivered(&mut d, &req);
        assert!(d.queued(0));
        let saved = d.data.clone();
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.add_thread(1, other, "rollback", "dir").is_err());
        assert_eq!(d.data, saved);
        assert_eq!(d.routes.len(), 3);
        cleanup(root, d);
    }
    #[test]
    fn oldest_removal_loses_only_undo_entry_and_keeps_draft() {
        let (root, mut d) = empty_fixture("evict");
        d.observe(0, Some(History::new()));
        d.add_thread(0, ID, "original", "dir").unwrap();
        d.draft(0, "saved".into());
        d.discard(0).unwrap();
        for i in 0..20 {
            d.add_thread(
                0,
                &format!("bbbbbbbb-bbbb-bbbb-bbbb-{i:012x}"),
                "other",
                "dir",
            )
            .unwrap();
            d.discard(0).unwrap();
        }
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.hidden.len(), 20);
        assert_eq!(d.visible_count(), 0);
        assert!(d.routes.iter().all(|(_, id)| id != ID));
        d.observe(0, Some(History::new()));
        d.add_thread(0, ID, "updated", "dir").unwrap();
        assert_eq!(d.fields(d.slot_at(0).unwrap(), false).0, "saved");
        for i in 0..5 {
            d.add_thread(
                0,
                &format!("cccccccc-cccc-cccc-cccc-{i:012x}"),
                "new",
                "dir",
            )
            .unwrap();
        }
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        d.observe(0, Some(History::new()));
        assert_eq!(d.routes.len(), 26);
        assert_eq!(d.visible_count(), 6);
        assert!(!d.can_undo());
        assert!(d.undo().is_err());
        assert!(d
            .add_thread(0, "dddddddd-dddd-dddd-dddd-dddddddddddd", "full", "dir")
            .is_err());
        d.discard(5).unwrap();
        d.undo().unwrap();
        assert_eq!(d.fields(d.slot_at(0).unwrap(), false).0, "saved");
        cleanup(root, d);
    }
    fn attachment_fixture(name: &str) -> (PathBuf, Desk, [String; 3]) {
        let (root, mut d) = empty_fixture(name);
        d.observe(0, Some(recent()));
        d.add_thread(0, ID, "thread", "dir").unwrap();
        d.observe(0, Some(recent()));
        let files = ["private-first.txt", "second.txt", "third.txt"].map(|name| {
            let path = root.join(name);
            fs::write(&path, b"fixture").unwrap();
            path.to_str().unwrap().to_owned()
        });
        (root, d, files)
    }
    fn cleanup_attachments(root: PathBuf, d: Desk, files: [String; 3]) {
        for file in files {
            if Path::new(&file).exists() {
                fs::remove_file(file).unwrap();
            }
        }
        cleanup(root, d)
    }
    #[test]
    fn attachment_only_queued_separately_and_returned_on_failure() {
        let (root, mut d, files) = attachment_fixture("files-only");
        assert!(d.prepare(0, "").is_err());
        d.attach(0, &files[..1]).unwrap();
        d.attach(0, &files[..1]).unwrap();
        assert_eq!(d.files(0), files[..1]);
        let first = d.prepare(0, "").unwrap();
        assert_eq!(first.files, files[..1]);
        assert!(d.files(0).is_empty());
        d.attach(0, &files[1..2]).unwrap();
        d.queue(0, "").unwrap();
        assert!(d.files(0).is_empty());
        d.draft(0, "parallel".into());
        d.attach(0, &files[2..]).unwrap();
        delivered(&mut d, &first);
        let second = d.prepare_queued(0).unwrap();
        assert_eq!(second.files, files[1..2]);
        assert_eq!(d.files(0), files[2..]);
        d.response(0, ID, &second.client, State::NotSent);
        assert_eq!(d.files(0), files[1..]);
        assert_eq!(d.fields(0, false).0, "parallel");
        assert!(d.remove_file(0, 2).is_err());
        d.remove_file(0, 0).unwrap();
        assert_eq!(d.files(0), files[2..]);
        cleanup_attachments(root, d, files)
    }
    #[test]
    fn attachments_recovered_once_after_restart_or_wrong_account() {
        for restart in [true, false] {
            let (root, mut d, files) = attachment_fixture("files-recover");
            d.attach(0, &files[..2]).unwrap();
            let req = d.prepare(0, "").unwrap();
            d.attach(0, &files[1..]).unwrap();
            d.queue(0, "").unwrap();
            d.attach(0, &files[2..]).unwrap();
            let raw = fs::read(root.join("workspace.dpapi")).unwrap();
            assert!(!raw.windows(13).any(|b| b == b"private-first"));
            if restart {
                drop(d);
                d = Desk::load(&root, None).unwrap().1;
            } else {
                d.response(0, ID, &req.client, State::WrongOwner);
            }
            assert!(d.files(0).is_empty());
            assert!(d.remove_file(0, 0).is_err());
            assert!(d.attach(0, &files).is_err());
            d.observe(0, Some(recent()));
            assert!(!d.queued(0));
            if restart {
                assert_eq!(d.files(0), files[1..]);
                assert!(d.prepare(0, "").is_err());
                d.recover_pending(0).unwrap();
            }
            assert_eq!(d.files(0), files);
            assert!(d.recover_pending(0).is_err());
            cleanup_attachments(root, d, files)
        }
    }
    #[test]
    fn ambiguous_delivery_returns_queued_attachments_for_review() {
        let (root, mut d, files) = attachment_fixture("files-review");
        d.attach(0, &files[..1]).unwrap();
        let req = d.prepare(0, "").unwrap();
        d.response(0, ID, &req.client, State::Accepted("queue-1".into()));
        d.attach(0, &files[1..2]).unwrap();
        d.queue(0, "").unwrap();
        let rows = outbox::turns(
            &json!({"data":[{"id":"new","status":"completed","items":[{"type":"userMessage","content":[{"type":"image"}]}]}]}),
        );
        d.observe(0, Some(History::from([(ID.into(), rows)])));
        assert!(d.uncertain(0));
        assert!(d.prepare_queued(0).is_err());
        assert_eq!(d.files(0), files[1..2]);
        d.recover_pending(0).unwrap();
        assert_eq!(d.files(0), files[..2]);
        cleanup_attachments(root, d, files)
    }
    #[test]
    fn missing_attachment_blocks_dispatch_and_remains_removable() {
        let (root, mut d, files) = attachment_fixture("files-missing");
        d.attach(0, &files[..1]).unwrap();
        let req = d.prepare(0, "").unwrap();
        d.attach(0, &files[1..2]).unwrap();
        d.queue(0, "").unwrap();
        fs::remove_file(&files[1]).unwrap();
        delivered(&mut d, &req);
        assert!(d.prepare_queued(0).is_err());
        assert!(!d.queued(0));
        assert_eq!(d.files(0), files[1..2]);
        assert!(d.prepare(0, "").is_err());
        d.remove_file(0, 0).unwrap();
        assert!(d.attach(0, &files).is_err());
        assert!(d.files(0).is_empty());
        d.attach(0, &files[..1]).unwrap();
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.prepare(0, "").is_err());
        assert_eq!(d.files(0), files[..1]);
        cleanup_attachments(root, d, files)
    }
    #[test]
    fn partial_response_is_scoped_and_disappears_when_history_catches_up() {
        let (root, mut d, old) = queued_fixture("preview");
        d.response(0, ID, &old.client, State::NotSent);
        d.toggle_direct(0).unwrap();
        d.draft(0, "run".into());
        let req = d.prepare(0, "run").unwrap();
        d.response(0, ID, &req.client, State::Started("turn".into()));
        let pipe = crate::stream::Stream::default();
        pipe.ingest(&json!({"method":"item/agentMessage/delta","params":{"threadId":ID,"turnId":"turn","itemId":"agent","delta":"hello"}}));
        let mut live = crate::stream::Live::new(ID.into(), "turn".into(), pipe);
        assert!(live.refresh());
        d.streams.insert(req.client.clone(), live);
        assert_eq!(d.preview(0), Some("hello"));
        assert!(d.preview(1).is_none());
        let page = json!({"data":[{"id":"turn","status":"inProgress","items":[{"id":"agent","type":"agentMessage","text":"hello"}]}]});
        d.observe(0, Some(History::from([(ID.into(), outbox::turns(&page))])));
        assert!(d.preview(0).is_none());
        assert!(d.active_direct(0));
        d.observe(0, None);
        assert!(d.preview(0).is_none());
        cleanup(root, d);
    }
    #[test]
    fn live_writer_can_stop_after_reader_recovers_without_releasing_hold() {
        let (root, mut d, old) = queued_fixture("direct-offline");
        d.response(0, ID, &old.client, State::NotSent);
        d.toggle_direct(0).unwrap();
        d.draft(0, "run".into());
        let req = d.prepare(0, "run").unwrap();
        let (stop, _rx) = std::sync::mpsc::channel();
        d.writers.insert((0, req.client.clone()), stop);
        d.response(0, ID, &req.client, State::Started("turn".into()));
        d.observe(0, None);
        assert!(!d.can_stop(0));
        d.observe(0, Some(recent()));
        assert!(d.can_stop(0) && d.uncertain(0) && !d.active_direct(0));
        d.interrupting(0).unwrap();
        assert!(d.uncertain(0) && !d.can_stop(0));
        d.interrupt_failed(0, false).unwrap();
        assert!(d.can_stop(0));
        d.writers.clear();
        assert!(!d.can_stop(0));
        cleanup(root, d);
    }
    #[test]
    fn direct_request_mode_is_scoped_and_interrupt_failures_are_distinct() {
        let (root, mut d, first) = queued_fixture("direct-flow");
        d.response(0, ID, &first.client, State::NotSent);
        d.toggle_direct(0).unwrap();
        assert!(!d.direct(1));
        d.draft(0, "run".into());
        let req = d.prepare(0, "run").unwrap();
        assert!(req.direct);
        let (stop, _rx) = std::sync::mpsc::channel();
        d.writers.insert((0, req.client.clone()), stop);
        assert!(d.toggle_direct(0).is_err());
        d.response(0, ID, &req.client, State::Started("turn".into()));
        d.draft(0, "later".into());
        d.queue(0, "later").unwrap();
        d.interrupting(0).unwrap();
        assert!(!d.active_direct(0));
        assert_eq!(d.fields(0, false).0, "later");
        d.interrupt_failed(0, false).unwrap();
        assert!(d.active_direct(0));
        d.interrupting(0).unwrap();
        d.interrupt_failed(0, true).unwrap();
        assert!(!d.can_stop(0));
        assert!(d.uncertain(0));
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        d.observe(0, Some(recent()));
        assert!(!d.direct(0) && d.pending_direct(0) && d.uncertain(0));
        d.recover_pending(0).unwrap();
        assert_eq!(d.fields(0, false).0, "run\r\n\r\nlater");
        cleanup(root, d);
    }
    #[test]
    fn interruption_restores_queue_once_without_resolving_turn() {
        let mut item = json!({"pending":{"text":"first","direct":true,"client":"c"},"queued":"second","queuedFiles":["a"],"draft":"third","files":["b"]});
        assert!(!can_interrupt(&item["pending"]));
        record_response(&mut item, State::Started("turn".into()));
        assert!(can_interrupt(&item["pending"]));
        assert!(item["pending"]["queueId"].is_null());
        begin_interrupt(&mut item);
        assert!(!can_interrupt(&item["pending"]));
        assert!(item["pending"]["hold"].is_null());
        assert_eq!(item["pending"]["turnId"], "turn");
        assert!(item["queued"].is_null());
        assert_eq!(item["draft"], "second\r\n\r\nthird");
        assert_eq!(item["files"], json!(["a", "b"]));
        record_response(&mut item, State::Uncertain);
        assert_eq!(item["pending"]["hold"], true);
        restore_pending(&mut item);
        assert_eq!(item["draft"], "first\r\n\r\nsecond\r\n\r\nthird");
    }
    #[test]
    fn direct_and_desktop_acknowledgments_cannot_be_interchanged() {
        for (direct, status) in [
            (true, State::Accepted("queue".into())),
            (false, State::Started("turn".into())),
            (true, State::Started(String::new())),
        ] {
            let mut item = json!({"pending":{"direct":direct},"queued":"second"});
            record_response(&mut item, status);
            assert_eq!(item["pending"]["hold"], true);
            assert!(item["pending"]["turnId"].is_null());
            assert!(item["pending"]["queueId"].is_null());
            assert!(item["queued"].is_null());
        }
        let mut held = json!({"pending":{"direct":true,"hold":true}});
        record_response(&mut held, State::Started("turn".into()));
        assert!(!can_interrupt(&held["pending"]));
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
    fn withdrawal_keeps_the_exact_submission_across_restart() {
        let (root, mut d, req) = queued_fixture("withdraw");
        d.response(0, ID, &req.client, State::Accepted("queue-1".into()));
        let target = d.target(0).unwrap();
        assert_eq!(target.queued.as_deref(), Some("queue-1"));
        assert_eq!(target.client, req.client);
        d.pause_for_review(0).unwrap();
        assert!(!d.queued(0));
        assert!(d.prepare_queued(0).is_err());
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert!(d.target(0).is_none());
        d.observe(0, Some(recent()));
        assert_eq!(d.target(0), Some(target));
        d.recover_pending(0).unwrap();
        assert!(d.target(0).is_none());
        assert_eq!(d.fields(0, false).0, "first\r\n\r\nsecond\r\n\r\nthird");
        cleanup(root, d)
    }
    #[test]
    fn close_distinguishes_live_work_from_review_and_old_replies() {
        let (root, mut d, req) = queued_fixture("tray");
        assert!(d.working());
        assert!(!d.needs_review());
        let rows = outbox::turns(
            &json!({"data":[{"id":"t","status":"completed","clientTurnId":req.client,"items":[]}]}),
        );
        let history = History::from([(ID.into(), rows)]);
        assert!(d.completed(0, &history));
        assert!(!d.completed(1, &history));
        d.observe(0, None);
        assert!(!d.working());
        assert!(d.needs_review());
        d.observe(0, Some(history.clone()));
        assert!(!d.completed(0, &history));
        assert!(!d.needs_review());
        cleanup(root, d);
    }
    #[test]
    fn queue_promoted_once_after_receipt() {
        let (root, mut d, req) = queued_fixture("promote");
        d.response(0, ID, &req.client, State::Accepted("queue-1".into()));
        assert!(d.prepare_queued(0).is_err());
        delivered(&mut d, &req);
        assert!(d.prepare(0, "third").is_err());
        assert!(d.prepare_queued(1).is_err());
        let next = d.prepare_queued(0).unwrap();
        assert_eq!(next.text, "second");
        assert_eq!(next.owner, req.owner);
        assert!(req.follow_up_to.is_none());
        assert_eq!(next.follow_up_to.as_deref(), Some("turn"));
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
        d.response(0, ID, &req.client, State::Accepted("queue-1".into()));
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
    fn imported_metadata_survives_restart_but_branches_do_not() {
        let (root, mut d, _) = queued_fixture("import-metadata");
        assert!(d.branches.is_empty());
        d.branches.insert((0, ID.into()), ("feature".into(), true));
        d.remember_metadata(0, "title", r"C:\repo").unwrap();
        d.remember_metadata(0, "replacement", r"C:\different")
            .unwrap();
        assert_eq!(d.metadata(0), Some(("title", r"C:\repo")));
        assert!(d.metadata(1).is_none());
        assert!(d.queued(0));
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert!(d.branches.is_empty());
        assert!(d.remember_metadata(1, "blocked", "path").is_err());
        for owner in 0..2 {
            d.observe(owner, Some(recent()));
        }
        assert_eq!(d.metadata(0), Some(("title", r"C:\repo")));
        assert!(d.metadata(1).is_none());
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.remember_metadata(1, "neighbor", "path").is_err());
        assert!(d.metadata(1).is_none());
        cleanup(root, d);
    }
    #[test]
    fn repositories_follow_verified_owner_only_and_never_enter_requests() {
        let (root, mut d, req) = queued_fixture("repositories");
        let first = r"C:\private-repo";
        let second = r"D:\other";
        d.set_repositories(0, &[first.into(), "c:/PRIVATE-REPO/".into(), second.into()])
            .unwrap();
        assert_eq!(d.repositories(0), [first, second]);
        assert!(d.repositories(1).is_empty());
        d.set_repositories(1, &[second.into()]).unwrap();
        assert!(d.metadata(0).is_none());
        delivered(&mut d, &req);
        let request = d.prepare_queued(0).unwrap();
        assert!(!request.params().to_string().contains("private-repo"));
        assert_eq!(d.fields(0, false).0, "third");
        d.discard(1).unwrap();
        assert!(d.repositories(1).is_empty());
        assert!(d.set_repositories(1, &[]).is_err());
        let bytes = fs::read(root.join("workspace.dpapi")).unwrap();
        assert!(!bytes.windows(12).any(|w| w == b"private-repo"));
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert!(d.repositories(0).is_empty());
        assert!(d.set_repositories(0, &[]).is_err());
        d.observe(0, Some(recent()));
        d.observe(1, Some(recent()));
        d.undo().unwrap();
        assert_eq!(d.repositories(0), [first, second]);
        assert_eq!(d.repositories(1), [second]);
        d.set_repositories(0, &[]).unwrap();
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        d.observe(0, Some(recent()));
        d.observe(1, Some(recent()));
        assert!(d.repositories(0).is_empty());
        assert_eq!(d.repositories(1), [second]);
        cleanup(root, d);
    }
    #[test]
    fn repository_scan_rejects_stale_results_after_lock() {
        let (root, mut d, _) = queued_fixture("stale-repo");
        let marker = root.join(".git");
        fs::create_dir(&marker).unwrap();
        fs::write(marker.join("HEAD"), "ref: refs/heads/topic\n").unwrap();
        d.set_repositories(0, &[root.to_str().unwrap().to_string()])
            .unwrap();
        let mut monitor = crate::branches::Monitor::default();
        monitor.refresh(&mut d);
        d.observe(0, None);
        monitor.refresh(&mut d);
        d.observe(0, Some(recent()));
        d.set_repositories(0, &[]).unwrap();
        monitor.refresh(&mut d);
        assert!(d.branches.is_empty());
        d.set_repositories(1, &[root.to_str().unwrap().to_string()])
            .unwrap();
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while d.branches.is_empty() && std::time::Instant::now() < deadline {
            monitor.refresh(&mut d);
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        assert_eq!(d.branches.len(), 1);
        assert!(d.branches[&d.routes[1]].0.ends_with(" / topic"));
        d.observe(1, None);
        assert!(monitor.refresh(&mut d));
        assert!(d.branches.is_empty());
        fs::remove_file(marker.join("HEAD")).unwrap();
        fs::remove_dir(marker).unwrap();
        cleanup(root, d);
    }
    #[test]
    fn invalid_repository_or_failed_commit_keeps_previous_selection() {
        let (root, mut d, _) = queued_fixture("bad-repository");
        d.set_repositories(0, &["C:/".into()]).unwrap();
        for path in [
            "",
            r"relative",
            r"C:relative",
            r"\relative",
            r"\\server\share",
            r"\\?\C:\device",
            r"\\.\NUL",
            r"C:\NUL.txt",
            r"C:\com1",
            r"C:\dir\..\other",
            r"C:\dir:stream",
            "C:\\bad\0name",
        ] {
            assert!(d
                .set_repositories(0, &[r"C:\valid".into(), path.into()])
                .is_err());
            assert_eq!(d.repositories(0), [r"C:\"]);
        }
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.set_repositories(0, &[]).is_err());
        assert_eq!(d.repositories(0), [r"C:\"]);
        cleanup(root, d);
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
    fn account_removal_keeps_neighbor_undo_and_both_drafts() {
        use crate::accounts::Change;
        let (root, mut d, req) = queued_fixture("account-hidden");
        d.response(0, ID, &req.client, State::NotSent);
        assert!(d.save_accounts_for_restart(Change::Remove(0)).is_err());
        let key = d.key(0);
        d.discard(1).unwrap();
        d.discard(0).unwrap();
        d.save_accounts_for_restart(Change::Remove(0)).unwrap();
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert!(d.data["state"][key]["draft"]
            .as_str()
            .unwrap()
            .contains("first"));
        d.observe(0, Some(recent()));
        d.undo().unwrap();
        assert_eq!(d.fields(0, false).0, "neighbor");
        assert!(!d.can_undo());
        cleanup(root, d);
    }
    #[test]
    fn account_restart_keeps_drafts_and_does_not_replay_import() {
        use crate::accounts::Change;
        let (root, mut d, req) = queued_fixture("account-save");
        let other = root.join("new");
        fs::create_dir(&other).unwrap();
        let add = || Change::Add(other.clone(), ("new".into(), "team".into()));
        assert!(d.save_accounts_for_restart(add()).is_err());
        d.response(0, ID, &req.client, State::NotSent);
        d.draft(1, "saved before restart".into());
        d.save_accounts_for_restart(add()).unwrap();
        drop(d);
        let (profiles, mut d) = Desk::load(&root, None).unwrap();
        assert_eq!(profiles.len(), 3);
        assert!(profiles[2].ids.is_empty());
        d.observe(1, Some(recent()));
        assert_eq!(d.fields(1, false).0, "saved before restart");
        d.save_accounts_for_restart(Change::Remove(2)).unwrap();
        drop(d);
        let (profiles, d) = Desk::load(&root, None).unwrap();
        assert_eq!(profiles.len(), 2);
        fs::remove_dir(other).unwrap();
        cleanup(root, d);
    }
    #[test]
    fn shortcut_survives_restart_and_failed_change() {
        let root = env::temp_dir().join(format!("CodexKeep-shortcut-{}", std::process::id()));
        let (_, mut d) = Desk::load(&root, Some(json!([profile(&root, "test")]))).unwrap();
        assert_eq!(d.shortcut(), 0);
        d.set_shortcut(2).unwrap();
        drop(d);
        let (_, mut d) = Desk::load(&root, None).unwrap();
        assert_eq!(d.shortcut(), 2);
        fs::write(root.join("workspace.dpapi"), b"corrupt").unwrap();
        assert!(d.set_shortcut(1).is_err());
        assert_eq!(d.shortcut(), 2);
        drop(d);
        for f in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(f)).unwrap()
        }
        fs::remove_dir(root).unwrap();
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
