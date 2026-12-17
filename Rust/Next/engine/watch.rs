use crate::{
    catalog::{self, Chat},
    desk::{self, Desk, Detail},
    details::{Editor, Outcome},
    outbox::{Command, History, State},
    picker::{self, Picker},
};
use crate::{
    limits::Account,
    native,
    native::win::*,
    reader::{Reader, Result},
    receive,
    sync::{self, Guard, Profile, Snapshot},
    GetDlgItem, Messages, SetWindowTextW,
};
use std::sync::{
    atomic::{AtomicU32, Ordering},
    Arc,
};
use std::{
    path::PathBuf,
    sync::mpsc::{self, Receiver, Sender},
    thread,
    time::Duration,
};
const UPDATE: u32 = 0x8000 + 71;
#[link(name = "user32")]
extern "system" {
    fn MessageBoxW(h: H, text: *const u16, title: *const u16, flags: u32) -> i32;
    fn SetTimer(h: H, id: usize, ms: u32, callback: H) -> usize;
    fn PostMessageW(h: H, msg: u32, w: H, l: H) -> i32;
}
enum Update {
    Writer(String, String, crate::writer::Event),
    Ready(Snapshot),
    Read(Snapshot, History, std::collections::HashSet<String>),
    Sent(String, String, State),
    Checked(crate::withdraw::Target, crate::withdraw::Outcome),
    Matches(u64, Result<Vec<Chat>>),
    Selected(u64, Result<Chat>),
    Metadata(Chat),
    Offline,
    Locked,
    Unchanged,
}
struct Worker {
    pid: Arc<AtomicU32>,
    commands: Sender<Command>,
    join: thread::JoinHandle<()>,
}
// A request waiting behind a read must not outlive its verified session.
fn dispatch(observed: u64, current: u64, submit: impl FnOnce() -> State) -> State {
    if observed != current {
        State::NotSent
    } else {
        submit()
    }
}

#[test]
fn queued_dispatch_cannot_cross_a_disconnect() {
    assert!(matches!(
        dispatch(2, 3, || panic!("stale dispatch")),
        State::NotSent
    ));
    assert!(matches!(
        dispatch(3, 3, || State::Accepted("queue".into())),
        State::Accepted(_)
    ));
}

fn spawn(
    hwnd: H,
    index: usize,
    exe: PathBuf,
    mut profile: Profile,
    homes: Vec<Option<PathBuf>>,
    tx: Sender<(usize, Update)>,
    mode: &str,
    hidden: std::collections::HashSet<String>,
) -> Worker {
    let writable = mode == "--keep";
    let check = mode == "--check-watch";
    let monitor = matches!(mode, "--soak" | "--check-soak");
    let (commands, rx) = mpsc::channel();
    let pid = Arc::new(AtomicU32::new(0));
    let current = pid.clone();
    let join = thread::spawn(move || {
        let mut guard = Guard::new(&profile);
        guard.hidden = hidden;
        let mut rpc = None;
        let mut previous = None;
        let mut last_history = History::new();
        let mut windows = crate::reader::Windows::default();
        let mut failures = 0u32;
        let mut injected = false;
        let mut identity_epoch = 0u64;
        loop {
            let result = (|| {
                if rpc.is_none() {
                    if writable {
                        crate::accounts::check_home(profile.home.as_deref(), &homes)
                            .map_err(|_| "sesión sin identificar")?;
                    }
                    let mut reader = Reader::profile(&exe, profile.home.as_deref())?;
                    current.store(reader.pid(), Ordering::Relaxed);
                    reader.windows = windows.clone();
                    rpc = Some(reader);
                }
                guard.poll(&profile, rpc.as_mut().unwrap())
            })();
            let event = match result {
                Ok(snapshot) => {
                    failures = 0;
                    let more_changed = windows.more != rpc.as_ref().unwrap().windows.more;
                    windows.clone_from(&rpc.as_ref().unwrap().windows);
                    if check && !injected {
                        // Interrupt only the child created for this read-only test.
                        rpc.as_mut().unwrap().disconnect_test();
                        injected = true;
                    }
                    if !more_changed
                        && previous.as_ref() == Some(&snapshot)
                        && (!writable || last_history == rpc.as_ref().unwrap().recent)
                    {
                        Update::Unchanged
                    } else {
                        previous = Some(snapshot.clone());
                        if writable {
                            last_history.clone_from(&rpc.as_ref().unwrap().recent);
                            Update::Read(snapshot, last_history.clone(), windows.more.clone())
                        } else {
                            Update::Ready(snapshot)
                        }
                    }
                }
                Err(e) => {
                    current.store(0, Ordering::Relaxed);
                    rpc = None;
                    previous = None;
                    failures = (failures + 1).min(5);
                    if matches!(e, "cuenta distinta" | "sesión sin identificar") {
                        Update::Locked
                    } else {
                        Update::Offline
                    }
                }
            };
            if matches!(event, Update::Locked | Update::Offline) {
                identity_epoch += 1;
            }
            if check || monitor || !matches!(event, Update::Unchanged) {
                if tx.send((index, event)).is_err()
                    || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                {
                    break;
                }
            }
            let delay = if check {
                Duration::from_millis(300)
            } else {
                Duration::from_secs((3u64 << failures).min(30))
            };
            match rx.recv_timeout(delay) {
                Ok(Command::CheckQueue(epoch, target, delete)) if writable => {
                    let result = if epoch == identity_epoch {
                        rpc.as_mut()
                            .map_or(crate::withdraw::Outcome::Uncertain, |r| {
                                crate::withdraw::check(r, &profile, &target, delete)
                            })
                    } else {
                        crate::withdraw::Outcome::Uncertain
                    };
                    if tx.send((index, Update::Checked(target, result))).is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
                }
                Ok(Command::Submit(observed_epoch, req)) if writable => {
                    let state = if req.direct && observed_epoch == identity_epoch && rpc.is_some() {
                        if crate::accounts::check_home(profile.home.as_deref(), &homes).is_err() {
                            State::WrongOwner
                        } else {
                            let sink = tx.clone();
                            let id = req.thread.clone();
                            let client = req.client.clone();
                            let event = crate::writer::launch(&exe, &profile, &req, move |event| {
                                if sink
                                    .send((
                                        index,
                                        Update::Writer(id.clone(), client.clone(), event),
                                    ))
                                    .is_err()
                                {
                                    return false;
                                }
                                // Timer 71 also drains this receiver if posting fails.
                                unsafe {
                                    PostMessageW(hwnd, UPDATE, 0, 0);
                                }
                                true
                            });
                            previous = None;
                            let Some(state) = event else {
                                continue;
                            };
                            state
                        }
                    } else {
                        dispatch(observed_epoch, identity_epoch, || {
                            rpc.as_mut()
                                .map_or(State::NotSent, |r| req.submit(&profile, r))
                        })
                    };
                    previous = None;
                    if matches!(state, State::WrongOwner) {
                        identity_epoch += 1;
                    }
                    if tx
                        .send((index, Update::Sent(req.thread, req.client, state)))
                        .is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
                }
                Ok(Command::Search(ticket, term, lifetime)) if writable => {
                    let result = rpc.as_mut().ok_or("Cuenta no disponible").and_then(|r| {
                        catalog::search_with_cancel(r, &profile, &term, || {
                            lifetime.strong_count() == 0
                        })
                    });
                    if tx.send((index, Update::Matches(ticket, result))).is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
                }
                Ok(Command::Create(ticket, observed_epoch, folder)) if writable => {
                    // A nested Windows dialog can delay the UI's lock event.
                    // The pending lock closes that picker even after a reconnect.
                    if observed_epoch != identity_epoch {
                        continue;
                    }
                    let result = rpc
                        .as_mut()
                        .ok_or("Cuenta no disponible")
                        .and_then(|r| crate::create::create(r, &profile, &folder));
                    if result.is_err() {
                        // Drop a potentially subscribed writer. Never replay thread/start.
                        current.store(0, Ordering::Relaxed);
                        rpc = None;
                        previous = None;
                    }
                    if tx.send((index, Update::Selected(ticket, result))).is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
                }
                Ok(Command::Metadata(id))
                    if writable && profile.ids.contains(&id) && !guard.hidden.contains(&id) =>
                {
                    if let Some(chat) = rpc
                        .as_mut()
                        .and_then(|r| catalog::verify(r, &profile, &id).ok())
                    {
                        if tx.send((index, Update::Metadata(chat))).is_err()
                            || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                        {
                            break;
                        }
                    }
                }
                Ok(Command::Metadata(_)) => {}
                Ok(Command::Select(ticket, id)) if writable => {
                    let result = rpc
                        .as_mut()
                        .ok_or("Cuenta no disponible")
                        .and_then(|r| catalog::verify(r, &profile, &id));
                    if tx.send((index, Update::Selected(ticket, result))).is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
                }
                Ok(Command::SetThreads(threads, ids)) if writable => {
                    for id in profile
                        .ids
                        .iter()
                        .filter(|id| !threads.contains(id) || ids.contains(*id))
                    {
                        windows.reset(id);
                        last_history.remove(id);
                        if let Some(r) = rpc.as_mut() {
                            r.windows.reset(id);
                            r.recent.remove(id);
                        }
                    }
                    profile.ids = threads;
                    guard.hidden = ids;
                    previous = None;
                }
                Ok(Command::More(id)) if writable && profile.ids.contains(&id) => {
                    if let Some(r) = rpc.as_mut() {
                        r.windows.expand(&id);
                        previous = None;
                    }
                }
                Ok(Command::Open(id)) if writable => {
                    if let Some(r) = rpc.as_mut() {
                        crate::outbox::open_desktop(&profile, &id, r);
                    }
                }
                Err(mpsc::RecvTimeoutError::Timeout) => {}
                _ => break,
            }
        }
    });
    Worker {
        pid,
        commands,
        join,
    }
}
struct Panel {
    account: Account,
    chats: Vec<(String, Messages)>,
    status: &'static str,
}
impl Panel {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Writer(..)
            | Update::Sent(_, _, _)
            | Update::Checked(..)
            | Update::Matches(..)
            | Update::Selected(..)
            | Update::Metadata(_) => {}
            Update::Ready(data) | Update::Read(data, _, _) => {
                if data
                    .chats
                    .iter()
                    .map(|c| &c.0)
                    .ne(self.chats.iter().map(|c| &c.0))
                {
                    self.apply(Update::Locked);
                    return;
                }
                self.account.quota = data.quota;
                self.chats = data.chats;
                self.status = "Solo lectura";
            }
            Update::Offline => {
                self.account.quota = "Cuota sin datos".into();
                self.status = "Reconectando"
            }
            Update::Locked => {
                self.status = "Revisa la cuenta";
                self.account.quota = "Cuota sin datos".into();
                for (_, messages) in &mut self.chats {
                    messages.clear()
                }
            }
            Update::Unchanged => {}
        }
    }
}
fn frame(panels: &[Panel], desk: Option<&Desk>) -> String {
    let accounts = panels.iter().map(|p| p.account.clone()).collect::<Vec<_>>();
    let title = match desk {
        Some(d) if d.error => "Error al guardar",
        Some(d) if d.visible_count() == 0 => "Sin cuadros",
        Some(_) => "CodexKeep",
        None => "Solo lectura",
    };
    let mut text = format!(
        "{title}\t{}\t{}\t{}\n",
        u8::from(desk.is_some_and(Desk::can_undo)),
        crate::clean(crate::limits::header(&accounts)),
        u8::from(desk.is_some())
    );
    let cards = panels
        .iter()
        .enumerate()
        .flat_map(|(owner, p)| {
            p.chats
                .iter()
                .enumerate()
                .map(move |(local, (_, m))| (owner, local, m))
        })
        .collect::<Vec<_>>();
    for position in 0..desk.map_or(cards.len(), Desk::visible_count) {
        let slot = desk.and_then(|d| d.slot_at(position)).unwrap_or(position);
        let (owner, local, m) = cards[slot];
        // The native layer uses this key to preserve focus and clear stale undo buffers.
        let key = format!("{}.{}", owner + 1, local + 1);
        let mut fields = crate::card_fields(&accounts, owner, &key, panels[owner].status);
        if let Some(d) = desk {
            let (draft, status, pending) = d.fields(slot, !d.enabled(slot));
            let (owner, id) = &d.routes[slot];
            // Removing an older hidden entry can shift local indices. Keep the
            // editor identity bound to the account and thread, not the index.
            use std::hash::{Hash, Hasher};
            let mut identity = std::collections::hash_map::DefaultHasher::new();
            d.routes[slot].hash(&mut identity);
            fields[0] = format!("{:016x}", identity.finish());
            if let Some((title, cwd)) = d.metadata(slot) {
                if !title.is_empty() {
                    fields[1] = crate::clean(title);
                }
                if !cwd.is_empty() {
                    fields[2] = crate::clean(cwd);
                }
            }
            fields[8] = u8::from(d.unread(slot)).to_string();
            fields[10] = u8::from(d.enabled(slot) && d.more[*owner].contains(id)).to_string();
            fields[3] =
                if !d.error && !d.pending_direct(slot) && (d.queued(slot) || d.uncertain(slot)) {
                    String::new()
                } else {
                    status.into()
                };
            if fields[8] == "1" && !pending && !d.error && !d.queued(slot) {
                fields[3].insert_str(0, "Respuesta nueva · ");
            }
            if d.enabled(slot) {
                if let Some((label, shared)) = d.branches.get(&d.routes[slot]) {
                    fields[2] = crate::clean(label);
                    fields[9] = u8::from(*shared).to_string();
                }
            }
            if let Some(text) = d.pending_text(slot) {
                let text = if text.trim().is_empty() {
                    "Adjuntos"
                } else {
                    text
                };
                fields[2] = format!(
                    "Pendiente · {}",
                    crate::clean(
                        &text
                            .replace(['\r', '\n'], " ")
                            .chars()
                            .take(120)
                            .collect::<String>()
                    )
                );
            }
            if let Some(alias) = d.detail(slot, Detail::Alias).filter(|v| !v.is_empty()) {
                fields[1] = crate::clean(alias);
            }
            // Only the presence flag belongs in the render protocol.
            if d.detail(slot, Detail::Note).is_some_and(|v| !v.is_empty()) {
                fields[5] = "1".into();
            }
            fields[16] = if d.can_stop(slot) {
                "directActive"
            } else if d.direct(slot) || d.pending_direct(slot) {
                "direct"
            } else {
                "desktopQueue"
            }
            .into();
            fields[15] = crate::clean(&crate::attachments::names(&d.files(slot)));
            fields[4] = crate::clean(draft);
            fields[6] = u8::from(pending && !d.uncertain(slot)).to_string();
            fields[11] = u8::from(d.queued(slot)).to_string();
            fields[12] = u8::from(d.uncertain(slot)).to_string();
        }
        crate::append_messages(&mut text, &fields, m);
        if let Some(part) = desk.and_then(|d| d.preview(slot)) {
            text.push_str("A\t");
            text.push_str(&crate::clean(part));
            text.push('\n');
        }
    }
    text
}
unsafe fn paint(hwnd: H, panels: &[Panel], desk: Option<&Desk>) -> Result<()> {
    let text = frame(panels, desk);
    let data: Vec<_> = text.encode_utf16().chain([0]).collect();
    native::update_matrix(data.as_ptr());
    for (slot, (_, items)) in panels.iter().flat_map(|p| p.chats.iter()).enumerate() {
        let Some(idx) = desk.map_or(Some(slot), |d| d.position_of(slot)) else {
            continue;
        };
        let readonly = !desk.is_some_and(|d| d.enabled(slot));
        let streamed = i32::from(desk.is_some_and(|d| d.preview(slot).is_some()));
        if native::inspect_matrix(idx, 7) != items.len() as i32 + streamed
            || native::inspect_matrix(idx, 8) != items.iter().filter(|(u, _)| *u).count() as i32
            || SendMessageW(GetDlgItem(hwnd, 100 + idx as i32), 0xcf, readonly as H, 0) == 0
        {
            return Err("cuadro sin sincronizar");
        }
    }
    Ok(())
}
fn hidden(d: &Desk, owner: usize) -> std::collections::HashSet<String> {
    d.routes
        .iter()
        .enumerate()
        .filter(|(slot, (i, _))| *i == owner && d.position_of(*slot).is_none())
        .map(|(_, (_, id))| id.clone())
        .collect()
}
enum LayoutAction {
    Move(usize, usize),
    Discard(usize),
    Undo,
    Add(usize, Chat),
}
fn apply_layout(
    d: &mut Desk,
    action: LayoutAction,
    workers: &[Worker],
    panels: &mut [Panel],
) -> Result<()> {
    let before: Vec<_> = (0..workers.len()).map(|i| hidden(d, i)).collect();
    match action {
        LayoutAction::Discard(position) => d.discard(position)?,
        LayoutAction::Undo => d.undo()?,
        LayoutAction::Add(i, chat) => d.add_thread(i, &chat.id, &chat.title, &chat.cwd)?,
        LayoutAction::Move(from, to) => return d.move_card(from, to),
    }
    for (i, old) in before.into_iter().enumerate() {
        let next = hidden(d, i);
        let threads: Vec<_> = d
            .routes
            .iter()
            .filter(|(owner, _)| *owner == i)
            .map(|(_, id)| id.clone())
            .collect();
        let panel = &mut panels[i];
        if next != old || panel.chats.iter().map(|(id, _)| id).ne(threads.iter()) {
            let mut prior: std::collections::HashMap<_, _> =
                std::mem::take(&mut panel.chats).into_iter().collect();
            panel.chats = threads
                .iter()
                .map(|id| (id.clone(), prior.remove(id).unwrap_or_default()))
                .collect();
            workers[i]
                .commands
                .send(Command::SetThreads(threads, next))
                .map_err(|_| "Lector desconectado")?;
        }
    }
    Ok(())
}
fn poll_after_dispatch(hwnd: H, msg: &Msg) -> bool {
    msg.0 == hwnd && msg.1 == 0x113 && msg.2 == 71
}

#[test]
fn only_the_draft_timer_recovers_missed_notifications() {
    let mut msg = Msg::default();
    msg.0 = 123;
    msg.1 = 0x113;
    msg.2 = 71;
    assert!(poll_after_dispatch(123, &msg));
    assert!(!poll_after_dispatch(124, &msg));
    msg.2 = 1;
    assert!(!poll_after_dispatch(123, &msg));
}

unsafe fn ask(hwnd: H, body: &str, can_cancel: bool) -> i32 {
    let title = "CodexKeep · Revisar envío"
        .encode_utf16()
        .chain([0])
        .collect::<Vec<_>>();
    let body = body.encode_utf16().chain([0]).collect::<Vec<_>>();
    MessageBoxW(
        hwnd,
        body.as_ptr(),
        title.as_ptr(),
        if can_cancel { 0x233 } else { 0x134 },
    )
}

unsafe fn show_diagnostics(hwnd: H, workers: &[Worker]) {
    let ids: Vec<_> = workers
        .iter()
        .map(|w| w.pid.load(Ordering::Relaxed))
        .collect();
    let text: Vec<_> = crate::diagnostics::report(&ids)
        .encode_utf16()
        .chain([0])
        .collect();
    let title: Vec<_> = "CodexKeep · Diagnóstico local"
        .encode_utf16()
        .chain([0])
        .collect();
    MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), 64);
}

unsafe fn warn(hwnd: H, reason: &str) {
    let text = reason.encode_utf16().chain([0]).collect::<Vec<_>>();
    MessageBoxW(hwnd, text.as_ptr(), std::ptr::null(), 48);
}

unsafe fn confirm_account(hwnd: H, body: &str) -> bool {
    let title: Vec<_> = "CodexKeep · Cuentas".encode_utf16().chain([0]).collect();
    let text: Vec<_> = body.encode_utf16().chain([0]).collect();
    MessageBoxW(hwnd, text.as_ptr(), title.as_ptr(), 0x134) == 6
}

unsafe fn pump(
    hwnd: H,
    panels: &mut [Panel],
    rx: Receiver<(usize, Update)>,
    check: bool,
    workers: &[Worker],
    mut monitor: Option<crate::soak::Test>,
    mut desk: Option<&mut Desk>,
    exe: &std::path::Path,
    startup: Option<crate::startup::Startup>,
) -> Result<String> {
    let mut msg = Msg::default();
    let mut rounds = 0;
    let mut baseline = None;
    let mut editor: Option<Editor> = None;
    let mut picker: Option<Picker> = None;
    // A delayed result from a closed window must never satisfy a new request.
    let mut ticket = 0u64;
    let mut picker_owner = 0;
    let mut branches = crate::branches::Monitor::default();
    let mut requested_metadata = std::collections::HashSet::new();
    let mut retry_metadata = std::time::Instant::now();
    let mut identity_epochs = vec![0u64; workers.len()];
    let mut approvals =
        std::collections::HashMap::<(usize, String), (usize, crate::approval::Approval)>::new();
    let mut released = Vec::<(usize, String, String, std::time::Instant)>::new();

    let mut checking = std::collections::HashSet::new();
    let mut tray = if let Some(d) = desk.as_ref() {
        crate::tray::Tray::new(hwnd, startup, d.shortcut())
    } else {
        None
    };
    let mut exit_when_idle = false;
    use crate::accounts::Change;
    let mut verification: Option<Receiver<Result<Change>>> = None;
    let mut counts = Vec::with_capacity(panels.len());
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        if !approvals.is_empty() {
            let mut handled = false;
            approvals.retain(|(owner, client), (position, dialog)| {
                let valid = desk.as_ref().is_some_and(|d| {
                    !d.error
                        && d.routes.iter().enumerate().any(|(slot, (i, _))| {
                            i == owner
                                && d.position_of(slot) == Some(*position)
                                && d.active_direct(slot)
                                && d.client(slot) == Some(client.as_str())
                        })
                });
                if !valid {
                    return false;
                }
                if !handled {
                    handled = dialog.handle(&mut msg);
                }
                !dialog.finished()
            });
            if handled {
                continue;
            }
        }
        if let Some(icon) = tray.as_mut() {
            if exit_when_idle && IsWindowVisible(hwnd) != 0 {
                exit_when_idle = false;
            }
            let mut requested = None;
            if poll_after_dispatch(hwnd, &msg) {
                if let Some(rx) = &verification {
                    match rx.try_recv() {
                        Ok(result) => {
                            verification = None;
                            icon.show();
                            match result {
                                Ok(change) => requested = Some(change),
                                Err(reason) => warn(hwnd, reason),
                            }
                        }
                        Err(mpsc::TryRecvError::Empty) => {}
                        Err(mpsc::TryRecvError::Disconnected) => {
                            verification = None;
                            icon.show();
                            warn(hwnd, "Se interrumpió la verificación de la cuenta.")
                        }
                    }
                }
            }
            if counts.is_empty() || msg.1 >= 0x8000 {
                counts.clear();
                counts.resize(panels.len(), 0usize);
                if let Some(d) = desk.as_ref() {
                    for position in 0..d.visible_count() {
                        if let Some(slot) = d.slot_at(position) {
                            counts[d.routes[slot].0] += 1;
                        }
                    }
                }
            }
            match icon.handle(&msg, &counts, verification.is_some()) {
                crate::tray::Action::Add | crate::tray::Action::Remove(_)
                    if verification.is_some() =>
                {
                    continue
                }
                crate::tray::Action::Add => {
                    icon.show();
                    exit_when_idle = false;
                    if editor.is_some() || picker.is_some() || !checking.is_empty() {
                        warn(
                            hwnd,
                            "Termina las operaciones abiertas antes de añadir una cuenta.",
                        );
                        continue;
                    }
                    let prompt="Selecciona una carpeta CODEX_HOME local de confianza con una sesión iniciada. Se consultará su identidad en Codex. ¿Continuar?";
                    if !confirm_account(hwnd, prompt) {
                        continue;
                    }
                    match crate::folder::choose(hwnd) {
                        Ok(Some(path)) => {
                            let existing = desk.as_ref().unwrap().profiles().clone();
                            let cli = exe.to_owned();
                            let (tx, rx) = mpsc::channel();
                            verification = Some(rx);
                            thread::spawn(move || {
                                let result = crate::accounts::verify(&cli, &path, &existing)
                                    .map(|owner| Change::Add(path, owner));
                                let _ = tx.send(result);
                            });
                        }
                        Ok(None) => {}
                        Err(reason) => warn(hwnd, reason),
                    }
                    continue;
                }
                crate::tray::Action::Remove(index) => {
                    icon.show();
                    requested = Some(Change::Remove(index));
                }
                crate::tray::Action::Pass => {}
                crate::tray::Action::Handled => continue,
                crate::tray::Action::Report => {
                    show_diagnostics(hwnd, workers);
                    continue;
                }
                crate::tray::Action::Shortcut(index) => {
                    if let Some(d) = desk.as_mut() {
                        if let Err(reason) = d.set_shortcut(index) {
                            icon.select(d.shortcut());
                            warn(hwnd, reason);
                        }
                    }
                    continue;
                }
                crate::tray::Action::Exit => {
                    // Reuse normal close and flush. The tray must never skip
                    // saving a draft or shut down a worker mid-request.
                    PostMessageW(hwnd, 0x10, 0, 0);
                    continue;
                }
            }
            if let Some(change) = requested {
                exit_when_idle = false;
                if editor.is_some()
                    || picker.is_some()
                    || !checking.is_empty()
                    || desk.as_ref().is_some_and(|d| !d.writers.is_empty())
                {
                    warn(
                        hwnd,
                        "Termina las operaciones abiertas y vuelve a cambiar las cuentas.",
                    );
                    continue;
                }
                let question=match &change{
                    Change::Add(path,_)=>format!("Perfil verificado en {}. ¿Añadir la cuenta {} y reiniciar CodexKeep?",path.display(),panels.len()+1),
                    Change::Remove(i)=>format!("¿Retirar la cuenta {} de CodexKeep y reiniciar? Sus cuadros saldrán del historial de deshacer. Se conservarán los borradores, las notas y la sesión de Codex.",i+1)
                };
                if confirm_account(hwnd, &question) {
                    match desk.as_mut().unwrap().save_accounts_for_restart(change) {
                        Ok(()) => {
                            drop(tray.take());
                            native::destroy_matrix();
                            return Ok("restart".into());
                        }
                        Err(reason) => warn(hwnd, reason),
                    }
                }
                continue;
            }
        }
        if msg.0 != hwnd || msg.1 != UPDATE {
            if let Some(window) = picker.as_mut() {
                match window.handle(&mut msg) {
                    picker::Action::Pass => {}
                    picker::Action::Handled => continue,
                    picker::Action::Close => {
                        picker = None;
                        continue;
                    }
                    picker::Action::Search(owner, term) => {
                        ticket += 1;
                        picker_owner = owner;
                        if workers.get(owner).is_none_or(|w| {
                            w.commands
                                .send(Command::Search(ticket, term, window.lifetime()))
                                .is_err()
                        }) {
                            window.error("No se pudo consultar la cuenta");
                        }
                        continue;
                    }
                    picker::Action::Create(owner, folder) => {
                        ticket += 1;
                        if owner != picker_owner
                            || workers.get(owner).is_none_or(|w| {
                                w.commands
                                    .send(Command::Create(ticket, identity_epochs[owner], folder))
                                    .is_err()
                            })
                        {
                            window.error("Comprueba la cuenta seleccionada");
                        }
                        continue;
                    }
                    picker::Action::Select(owner, id) => {
                        ticket += 1;
                        if owner != picker_owner
                            || workers.get(owner).is_none_or(|w| {
                                w.commands.send(Command::Select(ticket, id)).is_err()
                            })
                        {
                            window.error("Comprueba la cuenta seleccionada");
                        }
                        continue;
                    }
                }
            }
            if let (Some(e), Some(d)) = (editor.as_ref(), desk.as_deref_mut()) {
                match e.handle(&mut msg, |value| d.set_detail(e.slot, e.field, value)) {
                    Outcome::Handled => continue,
                    Outcome::Close => {
                        editor = None;
                        paint(hwnd, panels, Some(d))?;
                        continue;
                    }
                    Outcome::Pass => {}
                }
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
            if let Some(d) = desk.as_deref_mut() {
                let mut repaint = false;
                // Every event in this batch came from the same screen layout.
                let mut layout = None;
                let mut changed = [false; sync::MAX_VISIBLE];
                for (action, position, text) in desk::actions() {
                    if action == "diag" {
                        show_diagnostics(hwnd, workers);
                        continue;
                    }
                    if let Some(stale) = changed.get_mut(position) {
                        if *stale
                            && matches!(action.as_str(), "removeFile" | "send" | "queue" | "direct")
                        {
                            warn(hwnd,"El cuadro cambió. Revisa los adjuntos y el modo de envío antes de continuar.");
                            continue;
                        }
                        *stale |= matches!(
                            action.as_str(),
                            "removeFile"
                                | "attach"
                                | "paste"
                                | "drop"
                                | "cancelNext"
                                | "direct"
                                | "interrupt"
                                | "resolve"
                                | "send"
                                | "queue"
                        );
                    }
                    let index = match d.slot_at(position) {
                        Some(slot) => slot,
                        None if matches!(action.as_str(), "closing" | "undo" | "add") => position,
                        None => continue,
                    };
                    match action.as_str() {
                        "read" => repaint |= d.mark_read(index),
                        "draft" => d.draft(index, text),
                        "copy" | "link" if d.enabled(index) => {
                            let result = if action == "copy" {
                                crate::history_actions::copy(hwnd, &text)
                            } else {
                                crate::history_actions::link(hwnd, &text)
                            };
                            if let Err(e) = result {
                                warn(hwnd, e);
                            }
                        }
                        "add" if d.visible_count() < 6 && picker.is_none() && editor.is_none() => {
                            picker = Picker::open(hwnd, workers.len());
                            if let Some(window) = picker.as_mut() {
                                ticket += 1;
                                picker_owner = 0;
                                if workers[0]
                                    .commands
                                    .send(Command::Search(ticket, String::new(), window.lifetime()))
                                    .is_err()
                                {
                                    window.error("No se pudo consultar la cuenta");
                                }
                            } else {
                                let text = "No se pudo abrir el selector de chats.\0"
                                    .encode_utf16()
                                    .collect::<Vec<_>>();
                                MessageBoxW(hwnd, text.as_ptr(), std::ptr::null(), 16);
                            }
                        }
                        "move" if editor.is_none() => {
                            layout = text
                                .parse::<usize>()
                                .ok()
                                .map(|to| LayoutAction::Move(position, to));
                        }
                        "discard" if editor.is_none() => {
                            layout = Some(LayoutAction::Discard(position))
                        }
                        "undo" if editor.is_none() => layout = Some(LayoutAction::Undo),
                        "note" | "rename" if editor.is_none() => {
                            let field = if action == "note" {
                                Detail::Note
                            } else {
                                Detail::Alias
                            };
                            if let Some(current) = d.detail(index, field) {
                                let fallback = format!("Cuadro {}", index + 1);
                                let title = d
                                    .detail(index, Detail::Alias)
                                    .filter(|v| !v.is_empty())
                                    .unwrap_or(&fallback);
                                editor = Editor::open(hwnd, index, field, current, title);
                                if editor.is_none() {
                                    let message = "No se pudo abrir el editor local.\0"
                                        .encode_utf16()
                                        .collect::<Vec<_>>();
                                    MessageBoxW(hwnd, message.as_ptr(), std::ptr::null(), 16);
                                }
                            }
                        }
                        "repo" if d.enabled(index) => {
                            let route = d.routes[index].clone();
                            let result = crate::repo_menu::edit(hwnd, d.repositories(index))
                                .and_then(|folders| match folders {
                                    None => Ok(()),
                                    Some(paths) if d.routes.get(index) == Some(&route) => {
                                        d.set_repositories(index, &paths)
                                    }
                                    Some(_) => {
                                        Err("El cuadro cambió. Vuelve a elegir el repositorio.")
                                    }
                                });
                            if let Err(e) = result {
                                let text = e.encode_utf16().chain([0]).collect::<Vec<_>>();
                                MessageBoxW(hwnd, text.as_ptr(), std::ptr::null(), 48);
                            }
                            repaint |= branches.refresh(d) || d.error;
                        }
                        "attach" | "drop" | "paste" | "removeFile" if d.enabled(index) => {
                            let result = match action.as_str() {
                                "removeFile" => text
                                    .parse()
                                    .map_err(|_| "Adjunto no disponible")
                                    .and_then(|n| d.remove_file(index, n)),
                                _ => {
                                    let selected = match action.as_str() {
                                        "attach" => crate::folder::choose_files(hwnd),
                                        "paste" => crate::clipboard_files::paste(hwnd),
                                        _ => Ok(text.split('\n').map(str::to_owned).collect()),
                                    };
                                    selected.and_then(|paths| {
                                        if paths.is_empty() {
                                            Ok(())
                                        } else {
                                            d.attach(index, &paths)
                                        }
                                    })
                                }
                            };
                            if let Err(reason) = result {
                                warn(hwnd, reason);
                            }
                            repaint = true;
                        }
                        "queue" => {
                            if let Err(reason) = d.queue(index, &text) {
                                warn(hwnd, reason);
                            }
                            repaint = true;
                        }
                        "cancelNext" => {
                            let _ = d.recover_queue(index);
                            repaint = true;
                        }
                        "direct" if d.enabled(index) => {
                            let confirm=concat!("¿Enviar directamente desde CodexKeep durante esta sesión? ",
                                "CodexKeep solicitará el control de este hilo. La cola de Codex no se usará como alternativa. ",
                                "Selecciona de nuevo la opción para volver al envío por cola.");
                            if d.direct(index) || ask(hwnd, confirm, false) == 6 {
                                if let Err(e) = d.toggle_direct(index) {
                                    warn(hwnd, e);
                                }
                                repaint = true;
                            }
                        }
                        "interrupt" if d.can_stop(index) => {
                            if ask(hwnd,"¿Detener este turno directo? La instrucción adicional volverá al borrador.",false)!=6{continue;}
                            let owner = d.routes[index].0;
                            if let Some(stop) = d
                                .client(index)
                                .and_then(|id| d.writers.get(&(owner, id.to_owned())).cloned())
                            {
                                match d.interrupting(index) {
                                    Err(e) => warn(hwnd, e),
                                    Ok(()) => {
                                        if stop.send(()).is_err() {
                                            let _ = d.interrupt_failed(index, true);
                                            warn(hwnd, "El turno ya no está disponible.");
                                        }
                                    }
                                }
                            }
                            repaint = true;
                        }
                        "resolve"
                            if d.enabled(index)
                                && d.uncertain(index)
                                && d.pending_direct(index) =>
                        {
                            let owner = d.routes[index].0;
                            if d.client(index).is_some_and(|id|d.writers.contains_key(&(owner,id.to_owned()))){
                                warn(hwnd,"El escritor sigue conectado. Espera el resultado antes de recuperar el borrador.");
                            }else if ask(hwnd,"El turno directo pudo ejecutarse. ¿Ya revisaste el hilo en Codex y quieres recuperar el borrador sin enviarlo?",false)==6{
                                if let Err(e)=d.recover_pending(index){warn(hwnd,e);}
                                repaint=true;
                            }
                        }
                        "send" => {
                            match d.prepare(index, &text) {
                                Ok(req) => {
                                    let i = d.routes[index].0;
                                    if let Err(mpsc::SendError(Command::Submit(_, req))) = workers
                                        [i]
                                        .commands
                                        .send(Command::Submit(identity_epochs[i], req))
                                    {
                                        d.response(i, &req.thread, &req.client, State::NotSent);
                                    }
                                }
                                Err("vacío") => {}
                                Err(reason) => warn(hwnd, reason),
                            }
                            repaint = true;
                        }
                        "withdraw" | "resolve" if d.enabled(index) => {
                            let delete = action == "withdraw";
                            if !delete && !d.uncertain(index) {
                                continue;
                            }
                            let Some(target) = d.target(index) else {
                                continue;
                            };
                            if delete && target.queued.is_none() && !d.uncertain(index) {
                                warn(
                                    hwnd,
                                    "Espera la confirmación de Codex antes de retirar el mensaje.",
                                );
                                continue;
                            }
                            let owner = d.routes[index].0;
                            let key = (owner, target.client.clone());
                            if checking.contains(&key) {
                                continue;
                            }
                            let question = concat!(
                                "¿Retirar este mensaje de la cola de Codex? ",
                                "Si el turno ya empezó, deberás detenerlo en Codex. ",
                                "La instrucción adicional volverá al borrador."
                            );
                            if delete && ask(hwnd, question, false) != 6 {
                                continue;
                            }
                            if let Err(reason) = d.pause_for_review(index) {
                                warn(hwnd, reason);
                            } else if workers[owner]
                                .commands
                                .send(Command::CheckQueue(identity_epochs[owner], target, delete))
                                .is_ok()
                            {
                                checking.insert(key);
                            } else {
                                warn(hwnd, "No se pudo consultar la cola de Codex.");
                            }
                            repaint = true;
                        }
                        "more" if d.enabled(index) => {
                            let (i, id) = &d.routes[index];
                            if d.more[*i].remove(id) {
                                let _ = workers[*i].commands.send(Command::More(id.clone()));
                                repaint = true;
                            }
                        }
                        "open" if d.enabled(index) => {
                            let (i, id) = &d.routes[index];
                            let _ = workers[*i].commands.send(Command::Open(id.clone()));
                        }
                        "closing" => {
                            if let Err(reason) = d.flush() {
                                if let Some(icon) = tray.as_ref() {
                                    icon.show();
                                }
                                warn(hwnd, reason);
                                repaint = true;
                            } else if d.working() || !checking.is_empty() || !d.writers.is_empty() {
                                if let Some(icon) = tray.as_ref().filter(|icon| icon.hide()) {
                                    exit_when_idle = true;
                                    icon.notify("pending");
                                } else {
                                    warn(
                                        hwnd,
                                        "Hay tareas pendientes. Vuelve a cerrar cuando terminen.",
                                    );
                                }
                            } else {
                                drop(tray.take());
                                native::destroy_matrix();
                                return Ok(String::new());
                            }
                        }
                        _ => {}
                    }
                }
                if let Some(action) = layout {
                    if let Err(reason) = apply_layout(d, action, workers, panels) {
                        let message = reason.encode_utf16().chain([0]).collect::<Vec<_>>();
                        MessageBoxW(hwnd, message.as_ptr(), std::ptr::null(), 48);
                    }
                    repaint = true;
                }
                if msg.1 == 0x113 {
                    let old = d.error;
                    let _ = d.flush();
                    repaint |= old != d.error;
                    if poll_after_dispatch(hwnd, &msg) {
                        for live in d.streams.values_mut() {
                            repaint |= live.refresh();
                        }
                        released.retain(|(owner, id, client, released_at)| {
                            if released_at.elapsed() < Duration::from_secs(12) {
                                return true;
                            }
                            // A terminal notification alone is insufficient to release a queue.
                            // response() ignores a client already reconciled by history.
                            d.response(*owner, id, client, State::Uncertain);
                            repaint = true;
                            false
                        });
                        if exit_when_idle && checking.is_empty() {
                            if d.needs_review() {
                                exit_when_idle = false;
                                if let Some(icon) = tray.as_ref() {
                                    icon.show();
                                }
                            } else if !d.working() && d.writers.is_empty() {
                                exit_when_idle = false;
                                PostMessageW(hwnd, 0x10, 0, 0);
                            }
                        }
                        repaint |= branches.refresh(d);
                        // Older imports lack a directory. Allow another lookup
                        // after a failed read even when snapshots stay identical.
                        if retry_metadata.elapsed() >= Duration::from_secs(60) {
                            requested_metadata.clear();
                            retry_metadata = std::time::Instant::now();
                        }
                        for (slot, route) in d.routes.iter().enumerate() {
                            if d.enabled(slot)
                                && !requested_metadata.contains(route)
                                && d.metadata(slot).is_none_or(|(_, cwd)| cwd.is_empty())
                            {
                                requested_metadata.insert(route.clone());
                                let _ = workers[route.0]
                                    .commands
                                    .send(Command::Metadata(route.1.clone()));
                            }
                        }
                    }
                }
                if repaint {
                    paint(hwnd, panels, Some(d))?
                }
            }
            // A nested Shell or MessageBox loop may have dispatched UPDATE
            // before this pump saw it. Reuse the draft timer to catch up.
            if !poll_after_dispatch(hwnd, &msg) {
                continue;
            }
        }
        let Ok((i, update)) = rx.try_recv() else {
            continue;
        };
        let update = match update {
            Update::Writer(id, client, event) => {
                use crate::writer::Event;
                let Some(d) = desk.as_deref_mut() else {
                    continue;
                };
                let key = (i, client.clone());
                let slot = d
                    .routes
                    .iter()
                    .position(|(owner, t)| *owner == i && *t == id)
                    .filter(|s| d.client(*s) == Some(client.as_str()) && d.pending_direct(*s));
                match event {
                    Event::Started(turn, stop, pipe) => {
                        d.streams.insert(
                            client.clone(),
                            crate::stream::Live::new(id.clone(), turn.clone(), pipe),
                        );
                        d.writers.insert(key, stop);
                        Update::Sent(id, client, State::Started(turn))
                    }
                    Event::Ask(question, reply, deadline) => {
                        if let Some(position) = slot
                            .filter(|s| d.active_direct(*s) && !d.error)
                            .and_then(|s| d.position_of(s))
                        {
                            if let Some(icon) = tray.as_ref() {
                                icon.show();
                            }
                            exit_when_idle = false;
                            let title = format!(
                                "CodexKeep · Cuenta {} · Cuadro {} · Modo directo",
                                i + 1,
                                position + 1
                            );
                            if let Some(dialog) = crate::approval::Approval::open(
                                hwnd, &title, &question, reply, deadline,
                            ) {
                                approvals.insert(key, (position, dialog));
                            }
                        }
                        continue;
                    }
                    Event::InterruptFailed(attempted) => {
                        if let Some(s) = slot {
                            if let Err(reason) = d.interrupt_failed(s, attempted) {
                                warn(hwnd, reason);
                            }
                            warn(
                                hwnd,
                                "No se confirmó la interrupción. Revisa el turno en Codex.",
                            );
                            paint(hwnd, panels, Some(d))?;
                        }
                        continue;
                    }
                    Event::Ended(confirmed) => {
                        approvals.remove(&key);
                        d.streams.remove(&client);
                        d.writers.remove(&key);
                        paint(hwnd, panels, Some(d))?;
                        if confirmed && slot.is_some() {
                            released.push((i, id, client, std::time::Instant::now()));
                            continue;
                        }
                        if slot.is_none() {
                            continue;
                        }
                        Update::Sent(id, client, State::Uncertain)
                    }
                }
            }
            Update::Checked(target, outcome) => {
                use crate::withdraw::Outcome;
                if exit_when_idle {
                    exit_when_idle = false;
                    if let Some(icon) = tray.as_ref() {
                        icon.show();
                    }
                }
                checking.remove(&(i, target.client.clone()));
                let Some(d) = desk.as_deref_mut() else {
                    continue;
                };
                let Some(slot) = d
                    .routes
                    .iter()
                    .position(|(owner, id)| *owner == i && id == &target.thread)
                else {
                    continue;
                };
                if d.target(slot).as_ref() != Some(&target) || !d.uncertain(slot) {
                    continue;
                }
                let recover = match outcome {
                    Outcome::Removed => true,
                    Outcome::Queued => {
                        warn(hwnd,"El mensaje sigue en la cola de Codex. Puedes retirarlo desde el menú del cuadro.");
                        false
                    }
                    Outcome::Uncertain => {
                        warn(hwnd,"No se pudo confirmar el estado del mensaje. Revisa el hilo y la cola en Codex.");
                        false
                    }
                    Outcome::Absent => {
                        let question=concat!(
                            "El mensaje no aparece en la cola. Puede haberse ejecutado.\n\n",
                            "Comprueba el hilo en Codex antes de recuperar el mensaje y sus adjuntos. ",
                            "Si ya lo revisaste, ¿quieres recuperarlos en el borrador sin enviarlos?\n\n",
                            "Elige No para intentar abrir el hilo en Codex."
                        );
                        match ask(hwnd, question, true) {
                            6 => true,
                            7 => {
                                let _ = workers[i].commands.send(Command::Open(target.thread));
                                false
                            }
                            _ => false,
                        }
                    }
                };
                if recover {
                    if let Err(e) = d.recover_pending(slot) {
                        warn(hwnd, e);
                    }
                    paint(hwnd, panels, Some(d))?;
                }
                continue;
            }
            Update::Matches(request, result) => {
                if request == ticket && i == picker_owner {
                    if let Some(window) = picker.as_mut() {
                        match result {
                            Ok(chats) => window.results(i, chats),
                            Err(e) => window.error(e),
                        }
                    }
                }
                continue;
            }
            Update::Metadata(chat) => {
                if let Some(d) = desk.as_deref_mut() {
                    if let Some(slot) = d
                        .routes
                        .iter()
                        .position(|(owner, id)| *owner == i && *id == chat.id)
                    {
                        if d.enabled(slot) {
                            let _ = d.remember_metadata(slot, &chat.title, &chat.cwd);
                            branches.refresh(d);
                            paint(hwnd, panels, Some(d))?;
                        }
                    }
                }
                continue;
            }
            Update::Selected(request, result) => {
                if request == ticket && i == picker_owner {
                    if let (Some(window), Some(d)) = (picker.as_mut(), desk.as_deref_mut()) {
                        match result.and_then(|chat| {
                            apply_layout(d, LayoutAction::Add(i, chat), workers, panels)
                        }) {
                            Ok(()) => {
                                picker = None;
                                paint(hwnd, panels, Some(d))?;
                            }
                            Err(e) => window.error(e),
                        }
                    }
                }
                continue;
            }
            // The reader may have completed a poll before it saw SetThreads.
            Update::Read(ref snapshot, _, _)
                if snapshot
                    .chats
                    .iter()
                    .map(|c| &c.0)
                    .ne(panels[i].chats.iter().map(|c| &c.0)) =>
            {
                continue
            }
            other => other,
        };
        if check {
            match (rounds, &update) {
                (0, Update::Ready(s)) => {
                    baseline = Some(s.chats.clone());
                }
                (1, Update::Offline) | (3, Update::Unchanged) => {}
                (2, Update::Ready(s)) if baseline.as_ref() == Some(&s.chats) => {}
                _ => return Err("secuencia de reconexión"),
            }
        }
        if let Some(d) = desk.as_deref_mut() {
            match &update {
                Update::Read(_, h, more) => {
                    d.more[i].clone_from(more);
                    let waiting: Vec<_> = (0..d.routes.len())
                        .filter(|&slot| {
                            d.routes[slot].0 == i
                                && d.queued(slot)
                                && d.pending_text(slot).is_some()
                        })
                        .collect();
                    if !exit_when_idle && d.completed(i, h) {
                        if let Some(icon) = tray.as_ref() {
                            icon.reply();
                        }
                    }
                    d.observe(i, Some(h.clone()));
                    for slot in waiting {
                        if let Ok(req) = d.prepare_queued(slot) {
                            if let Err(mpsc::SendError(Command::Submit(_, req))) = workers[i]
                                .commands
                                .send(Command::Submit(identity_epochs[i], req))
                            {
                                d.response(i, &req.thread, &req.client, State::NotSent);
                            }
                        }
                    }
                }
                Update::Offline | Update::Locked => {
                    requested_metadata.retain(|route| route.0 != i);
                    d.observe(i, None)
                }
                Update::Sent(id, client, state) => {
                    let failed_direct = matches!(state, State::NotSent)
                        && d.routes.iter().enumerate().any(|(slot, (owner, t))| {
                            *owner == i
                                && t == id
                                && d.pending_direct(slot)
                                && d.client(slot) == Some(client.as_str())
                        });
                    d.response(i, id, client, state.clone());
                    if failed_direct && !exit_when_idle {
                        warn(hwnd,"No se inició el turno directo. Revisa el borrador, el escritor activo, la cola y los permisos del hilo.");
                    }
                    if exit_when_idle && matches!(state, State::NotSent | State::WrongOwner) {
                        exit_when_idle = false;
                        if let Some(icon) = tray.as_ref() {
                            icon.show();
                        }
                        warn(
                            hwnd,
                            "No se envió el mensaje. Revisa el borrador y la cuenta.",
                        );
                    }
                }
                _ => {}
            }
            if matches!(
                &update,
                Update::Offline | Update::Locked | Update::Sent(_, _, State::WrongOwner)
            ) {
                identity_epochs[i] += 1;
                if !matches!(update, Update::Offline)
                    && editor.as_ref().is_some_and(|e| d.routes[e.slot].0 == i)
                {
                    editor = None;
                }
                if picker_owner == i {
                    picker = None;
                }
            }
        }
        if matches!(&update, Update::Sent(_, _, State::WrongOwner)) {
            panels[i].apply(Update::Locked)
        }
        let state = match &update {
            Update::Offline => "desconectado",
            Update::Locked => "identidad",
            _ => "ok",
        };
        if !matches!(update, Update::Unchanged) {
            panels[i].apply(update);
            if let Some(d) = desk.as_deref_mut() {
                branches.refresh(d);
            }
            paint(hwnd, panels, desk.as_deref())?;
        }
        if let Some(test) = monitor.as_mut() {
            if test.sample(hwnd, &panels[0].chats, state)? {
                return Ok("ok soak panes=6 clr=false".into());
            }
        }
        if check {
            if Some(&panels[0].chats) != baseline.as_ref()
                || panels[0].chats.iter().any(|(_, m)| m.is_empty())
            {
                return Err("pérdida de historial");
            }
            rounds += 1;
            if rounds == 4 {
                return Ok(format!(
                    "ok panes={} messages={} reconnect=true retained=true unchanged=true clr={}",
                    panels[0].chats.len(),
                    panels[0].chats.iter().map(|c| c.1.len()).sum::<usize>(),
                    crate::has_clr()
                ));
            }
        }
    }
    if check || monitor.is_some() {
        Err("cierre inesperado")
    } else {
        Ok(String::new())
    }
}
pub unsafe fn run(
    exe: PathBuf,
    profiles: Vec<Profile>,
    mode: &str,
    mut desk: Option<Desk>,
) -> Result<String> {
    if desk.is_some() {
        sync::validate_desk(&profiles)?
    } else {
        sync::validate(&profiles)?
    }
    let check = mode == "--check-watch";
    let monitor = if matches!(mode, "--soak" | "--check-soak") {
        if profiles.len() != 1 || profiles[0].ids.len() != 6 || desk.is_some() {
            return Err("se requieren seis hilos de ensayo");
        }
        Some(crate::soak::Test::new(mode == "--check-soak")?)
    } else {
        None
    };
    let testing = monitor.is_some();
    let mut panels = profiles
        .iter()
        .enumerate()
        .map(|(i, p)| Panel {
            account: Account {
                alias: format!("Cuenta {}", i + 1),
                quota: "Cuota sin datos".into(),
            },
            chats: p.ids.iter().map(|id| (id.clone(), vec![])).collect(),
            status: "Conectando",
        })
        .collect::<Vec<_>>();
    let writable = desk.is_some();
    let hwnd = native::create_matrix(receive, (check || mode == "--check-soak") as i32);
    if writable && SetTimer(hwnd, 71, 300, 0) == 0 {
        return Err("temporizador de guardado");
    }
    desk::activate(writable);
    SetWindowTextW(
        hwnd,
        (if writable {
            "CodexKeep · Rust\0"
        } else {
            "CodexKeep · Lectura sincronizada\0"
        })
        .encode_utf16()
        .collect::<Vec<_>>()
        .as_ptr(),
    );
    paint(hwnd, &panels, desk.as_ref())?;
    let (tx, rx) = mpsc::channel();
    let startup = if desk.is_some() && profiles.len() == 1 && profiles[0].home.is_none() {
        crate::startup::Startup::new(&exe)
    } else {
        None
    };
    let homes: Vec<_> = profiles.iter().map(|p| p.home.clone()).collect();
    let workers = profiles
        .into_iter()
        .enumerate()
        .map(|(i, p)| {
            spawn(
                hwnd,
                i,
                exe.clone(),
                p,
                homes.clone(),
                tx.clone(),
                mode,
                desk.as_ref().map(|d| hidden(d, i)).unwrap_or_default(),
            )
        })
        .collect::<Vec<_>>();
    drop(tx);
    let res = pump(
        hwnd,
        &mut panels,
        rx,
        check,
        &workers,
        monitor,
        desk.as_mut(),
        &exe,
        startup,
    );
    desk::activate(false);
    for w in &workers {
        let _ = w.commands.send(Command::Stop);
    }
    for w in workers {
        let _ = w.join.join();
    }
    if check || (testing && res.as_ref().is_ok_and(|v| !v.is_empty())) {
        native::destroy_matrix()
    }
    res
}
#[test]
fn retain_only_on_transport_loss() {
    let mut panel = Panel {
        account: Account {
            alias: "A".into(),
            quota: "ok".into(),
        },
        chats: vec![("t".into(), vec![(true, "draft".into())])],
        status: "",
    };
    panel.apply(Update::Offline);
    assert_eq!(panel.chats[0].1.len(), 1);
    panel.apply(Update::Locked);
    assert!(panel.chats[0].1.is_empty());
    panel.apply(Update::Ready(Snapshot {
        quota: "ok".into(),
        chats: vec![("other".into(), vec![(true, "wrong".into())])],
    }));
    assert!(panel.chats[0].1.is_empty());
}

#[test]
fn two_profiles_same_id_live_updates() {
    let make = |alias: &str| Panel {
        account: Account {
            alias: alias.to_owned(),
            quota: "Cuota sin datos".into(),
        },
        chats: vec![("synthetic-private-id".into(), vec![])],
        status: "Conectando",
    };
    let mut panels = [make("A"), make("B")];
    let event = |v: &str, quota: &str| {
        Update::Ready(Snapshot {
            quota: quota.to_owned(),
            chats: vec![(
                "synthetic-private-id".into(),
                vec![(true, "Q".into()), (false, v.to_owned())],
            )],
        })
    };
    panels[0].apply(event("partial", "70%"));
    panels[1].apply(event("neighbor", "30%"));
    let initial = frame(&panels, None);
    assert!(!initial.contains("synthetic-private-id"));
    assert!(initial.contains("A · 70%") && initial.contains("B · 30%"));
    let before = initial.split("\nC\t").last().unwrap();
    panels[0].apply(event("complete", "65%"));
    let after = frame(&panels, None);
    assert_eq!(before, after.split("\nC\t").last().unwrap());
    assert!(after.contains("complete") && !after.contains("partial"));
    panels[0].apply(Update::Locked);
    let locked = frame(&panels, None);
    assert!(!locked.contains("complete") && !locked.contains("65%"));
    assert_eq!(before, locked.split("\nC\t").last().unwrap());
}

#[cfg(test)]
unsafe fn drop_test_files(hwnd: H, x: i32, y: i32, files: &[String]) {
    #[link(name = "kernel32")]
    extern "system" {
        fn GlobalAlloc(flags: u32, bytes: usize) -> H;
        fn GlobalLock(mem: H) -> *mut u16;
        fn GlobalUnlock(mem: H) -> i32;
    }
    // DROPFILES has five 32-bit fields followed by a double-NUL UTF-16 list.
    let header = [20i32, x, y, 0, 1];
    let paths: Vec<u16> = files
        .iter()
        .flat_map(|s| s.encode_utf16().chain([0]))
        .chain([0])
        .collect();
    let mem = GlobalAlloc(2, 20 + paths.len() * 2);
    assert_ne!(mem, 0);
    let data = GlobalLock(mem);
    assert!(!data.is_null());
    std::ptr::copy_nonoverlapping(header.as_ptr(), data.cast(), header.len());
    std::ptr::copy_nonoverlapping(paths.as_ptr(), data.byte_add(20), paths.len());
    GlobalUnlock(mem);
    // WM_DROPFILES transfers ownership to the window, which calls DragFinish.
    SendMessageW(hwnd, 0x233, mem, 0);
}

#[test]
fn native_drag_discard_and_undo_keep_editors_isolated() {
    use std::{env, fs};
    let root = env::temp_dir().join(format!("CodexKeep-drag-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let ids = [
        "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa",
        "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb",
    ];
    let config = serde_json::json!([{"userId":"test","chatgptAccountId":"test","threads":ids}]);
    let (_, mut d) = Desk::load(&root, Some(config)).unwrap();
    d.observe(0, Some(History::new()));
    d.draft(0, "draft A".into());
    d.draft(1, "draft B".into());
    d.set_detail(0, Detail::Alias, "title A").unwrap();
    d.set_detail(0, Detail::Note, "private note").unwrap();
    let files = ["uno ñ.txt", "dos.txt"].map(|name| {
        let path = root.join(name);
        fs::write(&path, b"test").unwrap();
        path.to_str().unwrap().to_owned()
    });
    let mut panels = [Panel {
        account: Account {
            alias: "A".into(),
            quota: "70%".into(),
        },
        chats: vec![
            (ids[0].into(), vec![(true, "A".into())]),
            (
                ids[1].into(),
                vec![(true, "B".into()), (false, "answer".into())],
            ),
        ],
        status: "ok",
    }];
    unsafe {
        let hwnd = native::create_matrix(receive, 1);
        desk::activate(true);
        paint(hwnd, &panels, Some(&d)).unwrap();
        let x = native::inspect_matrix(1, 0) + 12;
        let y = native::inspect_matrix(1, 1) + 35;
        let click = (x | (y << 16)) as H;
        SendMessageW(hwnd, 0x201, 1, click);
        SendMessageW(hwnd, 0x202, 0, click);
        assert_eq!(desk::actions(), [("repo".to_owned(), 1, String::new())]);
        let bottom = native::inspect_matrix(1, 3);
        let attach = (x | ((bottom - 18) << 16)) as H;
        SendMessageW(hwnd, 0x201, 1, attach);
        SendMessageW(hwnd, 0x202, 0, attach);
        assert_eq!(desk::actions(), [("attach".to_owned(), 1, String::new())]);
        for (action, value) in [("copy", "texto 🧩"), ("link", "https://example.org/")] {
            let cmd = action.encode_utf16().chain([0]).collect::<Vec<_>>();
            let data = value.encode_utf16().chain([0]).collect::<Vec<_>>();
            receive(cmd.as_ptr(), 1, data.as_ptr());
            assert_eq!(desk::actions(), [(action.to_owned(), 1, value.to_owned())]);
        }
        let edit = GetDlgItem(hwnd, 100);
        let extra: Vec<_> = " extra\0".encode_utf16().collect();
        SendMessageW(edit, 0xc2, 1, extra.as_ptr() as H);
        assert_ne!(SendMessageW(edit, 0xc6, 0, 0), 0);
        let point = |i| {
            let x = native::inspect_matrix(i, 0) + 12;
            let y = native::inspect_matrix(i, 1) + 12;
            (x | (y << 16)) as H
        };
        SendMessageW(hwnd, 0x201, 1, point(0));
        SendMessageW(hwnd, 0x202, 0, point(1));
        let events = desk::actions();
        assert!(events
            .iter()
            .any(|(a, i, v)| a == "move" && *i == 0 && v == "1"));
        for (action, i, v) in events {
            match action.as_str() {
                "draft" => d.draft(d.slot_at(i).unwrap(), v),
                "move" => d.move_card(i, v.parse().unwrap()).unwrap(),
                _ => panic!("unexpected action"),
            }
        }
        paint(hwnd, &panels, Some(&d)).unwrap();
        assert_eq!(native::inspect_matrix(0, 7), 2);
        assert_eq!(native::inspect_matrix(1, 7), 1);
        assert_eq!(SendMessageW(edit, 0xc6, 0, 0), 0);
        let mut text = [0u16; 32];
        let n = SendMessageW(edit, 13, 32, text.as_mut_ptr() as H);
        assert_eq!(String::from_utf16(&text[..n as usize]).unwrap(), "draft B");
        drop_test_files(hwnd, -1, -1, &files);
        assert!(desk::actions().is_empty());
        let x = native::inspect_matrix(0, 0) + 15;
        let y = native::inspect_matrix(0, 1) + 40;
        drop_test_files(hwnd, x, y, &files);
        let events = desk::actions();
        assert_eq!(events, [("drop".to_owned(), 0, files.join("\n"))]);
        let (_, pos, payload) = &events[0];
        let paths: Vec<_> = payload.lines().map(str::to_owned).collect();
        d.attach(d.slot_at(*pos).unwrap(), &paths).unwrap();
        assert!(d.files(0).is_empty());
        assert_eq!(d.files(1), files);
        paint(hwnd, &panels, Some(&d)).unwrap();
        let rendered = frame(&panels, Some(&d));
        assert!(!rendered.contains("private note"));
        assert!(rendered.find("draft B").unwrap() < rendered.find("title A").unwrap());
        let (stop, commands) = mpsc::channel();
        let workers = [Worker {
            pid: Default::default(),
            commands: stop,
            join: thread::spawn(|| {}),
        }];
        for remaining in [1, 0] {
            let x = native::inspect_matrix(0, 2) - 12;
            let y = native::inspect_matrix(0, 1) + 12;
            SendMessageW(hwnd, 0x201, 1, (x | (y << 16)) as H);
            let actions = desk::actions();
            assert_eq!(actions.len(), 1);
            assert_eq!(actions[0].0, "discard");
            apply_layout(
                &mut d,
                LayoutAction::Discard(actions[0].1),
                &workers,
                &mut panels,
            )
            .unwrap();
            assert!(
                matches!(commands.try_recv(),Ok(Command::SetThreads(_,ids)) if ids.len()==2-remaining)
            );
            paint(hwnd, &panels, Some(&d)).unwrap();
            assert_eq!(native::inspect_matrix(remaining, 7), -1);
        }
        assert!(!frame(&panels, Some(&d)).contains("draft"));
        let scale = GetDpiForSystem() as H;
        let mut bounds = Rect::default();
        GetClientRect(hwnd, &mut bounds);
        let header = (bounds.2 as H - 20 * scale / 96) | ((20 * scale / 96) << 16);
        SendMessageW(hwnd, 0x201, 1, header);
        assert_eq!(desk::actions(), [("diag".to_owned(), 0, String::new())]);
        let center = (bounds.2 as H / 2) | (((bounds.3 as H / 2) + 40 * scale / 96) << 16);
        SendMessageW(hwnd, 0x201, 1, center);
        assert_eq!(desk::actions()[0].0, "add");
        for count in [1, 2] {
            SendMessageW(hwnd, 0x201, 1, 300 * scale / 96 | ((20 * scale / 96) << 16));
            assert_eq!(desk::actions()[0].0, "undo");
            apply_layout(&mut d, LayoutAction::Undo, &workers, &mut panels).unwrap();
            assert!(
                matches!(commands.try_recv(),Ok(Command::SetThreads(_,ids)) if ids.len()==2-count)
            );
            paint(hwnd, &panels, Some(&d)).unwrap();
            assert_eq!(d.visible_count(), count);
        }
        assert_eq!(frame(&panels, Some(&d)), rendered);
        desk::activate(false);
        native::destroy_matrix();
    }
    drop(d);
    let (_, mut reopened) = Desk::load(&root, None).unwrap();
    reopened.observe(0, Some(History::new()));
    assert_eq!(reopened.slot_at(0), Some(1));
    assert!(reopened.files(0).is_empty());
    assert_eq!(reopened.files(1), files);
    drop(reopened);
    for file in files {
        fs::remove_file(file).unwrap();
    }
    for name in ["workspace.dpapi", "workspace.lock"] {
        fs::remove_file(root.join(name)).unwrap();
    }
    fs::remove_dir(root).unwrap();
}

#[test]
fn add_to_earlier_profile_preserves_neighbor_and_routes_reads() {
    use std::{env, fs};
    let root = env::temp_dir().join(format!("CodexKeep-add-{}", std::process::id()));
    let a = root.join("a");
    let b = root.join("b");
    fs::create_dir_all(&a).unwrap();
    fs::create_dir_all(&b).unwrap();
    let first = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    let second = "bbbbbbbb-bbbb-bbbb-bbbb-bbbbbbbbbbbb";
    let config = serde_json::json!([
        {"home":a,"userId":"A","chatgptAccountId":"workspace","threads":[first]},
        {"home":b,"userId":"B","chatgptAccountId":"workspace","threads":[first]}
    ]);
    let (_, mut d) = Desk::load(&root, Some(config)).unwrap();
    let mut panels = Vec::new();
    let mut workers = Vec::new();
    let mut receivers = Vec::new();
    for i in 0..2 {
        d.observe(i, Some(History::from([(first.to_owned(), Vec::new())])));
        panels.push(Panel {
            account: Account {
                alias: format!("Account {i}"),
                quota: "70%".into(),
            },
            chats: vec![(first.to_owned(), vec![(false, format!("answer {i}"))])],
            status: "ok",
        });
        let (commands, rx) = mpsc::channel();
        workers.push(Worker {
            pid: Default::default(),
            commands,
            join: thread::spawn(|| {}),
        });
        receivers.push(rx);
    }
    d.draft(1, "neighbor".into());
    let add = || {
        LayoutAction::Add(
            0,
            Chat {
                id: second.into(),
                title: "Test title".into(),
                cwd: "folder".into(),
            },
        )
    };
    apply_layout(&mut d, add(), &workers, &mut panels).unwrap();
    assert!(apply_layout(&mut d, add(), &workers, &mut panels).is_err());
    assert!(
        matches!(receivers[0].try_recv(),Ok(Command::SetThreads(ids,hidden)) if ids==[first,second] && hidden.is_empty())
    );
    assert!(receivers[1].try_recv().is_err());
    let rendered = frame(&panels, Some(&d));
    assert!(rendered.contains("Test title\tfolder"));
    assert!(rendered.find("answer 1").unwrap() < rendered.find("Test title").unwrap());
    let request = d.prepare(d.slot_at(1).unwrap(), "neighbor").unwrap();
    assert_eq!(request.owner.0, "B");
    assert_eq!(request.thread, first);
    d.branches
        .insert((0, first.into()), ("project / topic".into(), true));
    d.branches
        .insert((1, first.into()), ("other / dev".into(), true));
    let lines = frame(&panels, Some(&d));
    assert!(lines.contains("project / topic"));
    assert!(!lines.contains("other / dev"));
    assert!(lines.contains("Pendiente · neighbor"));
    d.observe(0, None);
    assert!(!frame(&panels, Some(&d)).contains("project / topic"));
    assert_eq!(panels[0].chats.len(), 2);
    assert_eq!(panels[1].chats.len(), 1);
    drop(d);
    for name in ["workspace.dpapi", "workspace.lock"] {
        fs::remove_file(root.join(name)).unwrap();
    }
    for dir in [a, b, root] {
        fs::remove_dir(dir).unwrap()
    }
}

#[test]
fn six_native_controls_route_partial_and_confirmed_replies_after_reorder() {
    use serde_json::json;
    use std::{env, fs};
    let root = env::temp_dir().join(format!("CodexKeep-routing-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    let mut config = Vec::new();
    let mut panels = Vec::new();
    // The same thread identifier deliberately appears in every profile.
    let id = "aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa";
    for i in 0..6 {
        let home = root.join(i.to_string());
        fs::create_dir(&home).unwrap();
        let alias = format!("account-{i}");
        config.push(json!({"userId":alias,"chatgptAccountId":"team","home":home,"threads":[id]}));
        panels.push(Panel {
            account: Account {
                alias,
                quota: "70%".into(),
            },
            chats: vec![(id.into(), vec![])],
            status: "ok",
        });
    }
    let (_, mut d) = Desk::load(&root, Some(json!(config))).unwrap();
    for i in 0..6 {
        d.observe(i, Some(History::from([(id.to_owned(), vec![])])));
        d.toggle_direct(i).unwrap();
        d.draft(i, format!("message-{i}"));
    }
    unsafe {
        let hwnd = native::create_matrix(receive, 1);
        desk::activate(true);
        paint(hwnd, &panels, Some(&d)).unwrap();
        let mut senders = Vec::new();
        let mut clients = std::collections::HashSet::new();
        for i in 0..6 {
            let x = native::inspect_matrix(i, 2) - 15;
            let y = native::inspect_matrix(i, 3) - 18;
            for _ in 0..2 {
                SendMessageW(hwnd, 0x201, 1, (x | (y << 16)) as H);
                SendMessageW(hwnd, 0x202, 0, (x | (y << 16)) as H);
            }
            let actions = desk::actions();
            assert_eq!(actions.len(), 2);
            let (action, position, text) = &actions[0];
            assert_eq!((action.as_str(), *position), ("send", i));
            let slot = d.slot_at(*position).unwrap();
            let req = d.prepare(slot, text).unwrap();
            assert_eq!(req.owner.0, format!("account-{i}"));
            assert_eq!(req.text, format!("message-{i}"));
            assert!(req.direct && clients.insert(req.client.clone()));
            assert!(d.prepare(slot, &actions[1].2).is_err());
            let turn = format!("turn-{i}");
            d.response(i, id, &req.client, State::Started(turn.clone()));
            let pipe = crate::stream::Stream::default();
            d.streams.insert(
                req.client.clone(),
                crate::stream::Live::new(id.into(), turn.clone(), pipe.clone()),
            );
            senders.push((pipe, turn, req.client));
            d.draft(slot, format!("next-{i}"));
        }
        d.move_card(5, 0).unwrap();
        for part in ["partial", " complete"] {
            for (i, (pipe, turn, _)) in senders.iter().enumerate().rev() {
                pipe.ingest(&json!({"method":"item/agentMessage/delta","params":{"threadId":id,"turnId":turn,"itemId":"agent","delta":format!("{part}-{i}")}}));
            }
            for live in d.streams.values_mut() {
                assert!(live.refresh());
            }
            paint(hwnd, &panels, Some(&d)).unwrap();
            let view = frame(&panels, Some(&d));
            for position in 0..6 {
                let slot = d.slot_at(position).unwrap();
                let expected = if part == "partial" {
                    format!("partial-{slot}")
                } else {
                    format!("partial-{slot} complete-{slot}")
                };
                let card = view
                    .lines()
                    .filter(|s| s.starts_with("A\t"))
                    .nth(position)
                    .unwrap();
                assert_eq!(card, format!("A\t{expected}"));
                assert_eq!(native::inspect_matrix(position, 7), 1);
                assert_eq!(d.fields(slot, false).0, format!("next-{slot}"));
            }
        }
        for (i, (_, turn, client)) in senders.into_iter().enumerate().rev() {
            let page = json!({"data":[{"id":turn,"clientTurnId":client,"status":"completed","items":[{"type":"agentMessage","id":"agent"}]}]});
            d.observe(
                i,
                Some(History::from([(id.into(), crate::outbox::turns(&page))])),
            );
            panels[i].chats[0].1 = vec![
                (true, format!("message-{i}")),
                (false, format!("confirmed-{i}")),
            ];
            paint(hwnd, &panels, Some(&d)).unwrap();
            assert!(d.preview(i).is_none() && d.pending_text(i).is_none());
            assert_eq!(native::inspect_matrix(d.position_of(i).unwrap(), 7), 2);
        }
        desk::activate(false);
        native::destroy_matrix();
    }
    drop(d);
    let (_, mut reopened) = Desk::load(&root, None).unwrap();
    assert_eq!(reopened.slot_at(0), Some(5));
    for i in 0..6 {
        reopened.observe(i, Some(History::new()));
        assert!(!reopened.direct(i));
        assert_eq!(reopened.fields(i, false).0, format!("next-{i}"));
    }
    drop(reopened);
    for i in 0..6 {
        fs::remove_dir(root.join(i.to_string())).unwrap();
    }
    for file in ["workspace.dpapi", "workspace.lock"] {
        fs::remove_file(root.join(file)).unwrap();
    }
    fs::remove_dir(root).unwrap();
}
