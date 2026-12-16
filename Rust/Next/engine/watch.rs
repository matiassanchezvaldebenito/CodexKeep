use crate::{
    desk::{self, Desk, Detail},
    details::{Editor, Outcome},
    outbox::{Command, History, State},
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
    Ready(Snapshot),
    Read(Snapshot, History, std::collections::HashSet<String>),
    Sent(String, String, State),
    Offline,
    Locked,
    Unchanged,
}
struct Worker {
    stop: Sender<Command>,
    join: thread::JoinHandle<()>,
}
fn spawn(
    hwnd: H,
    index: usize,
    exe: PathBuf,
    profile: Profile,
    tx: Sender<(usize, Update)>,
    mode: &str,
    writable: bool,
) -> Worker {
    let check = mode == "--check-watch";
    let monitor = matches!(mode, "--soak" | "--check-soak");
    let (stop, rx) = mpsc::channel();
    let join = thread::spawn(move || {
        let mut guard = Guard::new(&profile);
        let mut rpc = None;
        let mut previous = None;
        let mut last_history = History::new();
        let mut windows = crate::reader::Windows::default();
        let mut failures = 0u32;
        let mut injected = false;
        loop {
            let result = (|| {
                if rpc.is_none() {
                    let mut reader = Reader::profile(&exe, profile.home.as_deref())?;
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
                Ok(Command::Submit(req)) if writable => {
                    let state = rpc
                        .as_mut()
                        .map_or(State::NotSent, |r| req.submit(&profile, r));
                    previous = None;
                    if tx
                        .send((index, Update::Sent(req.thread, req.client, state)))
                        .is_err()
                        || unsafe { PostMessageW(hwnd, UPDATE, 0, 0) } == 0
                    {
                        break;
                    }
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
    Worker { stop, join }
}
struct Panel {
    account: Account,
    chats: Vec<(String, Messages)>,
    status: &'static str,
}
impl Panel {
    fn apply(&mut self, update: Update) {
        match update {
            Update::Sent(_, _, _) => {}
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
fn frame(panels: &[Panel]) -> String {
    let accounts = panels.iter().map(|p| p.account.clone()).collect::<Vec<_>>();
    let mut data = String::new();
    for (owner, p) in panels.iter().enumerate() {
        // Slots are fixed for the duration of this watcher. No session IDs enter the UI.
        for (slot, (_, m)) in p.chats.iter().enumerate() {
            let key = format!("{}.{}", owner + 1, slot + 1);
            crate::append_card(&mut data, &accounts, owner, &key, m, p.status);
        }
    }
    format!(
        "Solo lectura\t0\t{}\n{data}",
        crate::clean(crate::limits::header(&accounts))
    )
}
unsafe fn paint(hwnd: H, panels: &[Panel], desk: Option<&Desk>) -> Result<()> {
    let mut text = frame(panels);
    if let Some(d) = desk {
        let mut out = format!(
            "{}\t0\t{}\n",
            if d.error {
                "Error al guardar"
            } else {
                "CodexKeep"
            },
            if panels.len() == 1 {
                &panels[0].account.quota
            } else {
                ""
            }
        );
        let mut slot = 0;
        for line in text.lines().skip(1) {
            if line.starts_with("C\t") {
                let mut fields: Vec<_> = line.split('\t').map(str::to_owned).collect();
                let (draft, status, pending) = d.fields(slot, !d.enabled(slot));
                let (owner, id) = &d.routes[slot];
                fields[11] = u8::from(d.enabled(slot) && d.more[*owner].contains(id)).to_string();
                fields[4] = if !d.error && (d.queued(slot) || d.uncertain(slot)) {
                    String::new()
                } else {
                    status.into()
                };
                if let Some(text) = d.pending_text(slot) {
                    fields[3] = format!(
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
                    fields[2] = crate::clean(alias);
                }
                // Only the presence flag belongs in the render protocol.
                if d.detail(slot, Detail::Note).is_some_and(|v| !v.is_empty()) {
                    fields[6] = "1".into();
                }
                fields[5] = crate::clean(draft);
                fields[7] = u8::from(pending && !d.uncertain(slot)).to_string();
                fields[12] = u8::from(d.queued(slot)).to_string();
                fields[13] = u8::from(d.uncertain(slot)).to_string();
                out.push_str(&fields.join("\t"));
                slot += 1;
            } else {
                out.push_str(line)
            }
            out.push('\n');
        }
        text = out;
    }
    let data: Vec<_> = text.encode_utf16().chain([0]).collect();
    native::update_matrix(data.as_ptr());
    for (idx, (_, items)) in panels.iter().flat_map(|p| p.chats.iter()).enumerate() {
        let readonly = !desk.is_some_and(|d| d.enabled(idx));
        if native::inspect_matrix(idx, 7) != items.len() as i32
            || native::inspect_matrix(idx, 8) != items.iter().filter(|(u, _)| *u).count() as i32
            || SendMessageW(GetDlgItem(hwnd, 100 + idx as i32), 0xcf, readonly as H, 0) == 0
        {
            return Err("cuadro sin sincronizar");
        }
    }
    Ok(())
}
unsafe fn pump(
    hwnd: H,
    panels: &mut [Panel],
    rx: Receiver<(usize, Update)>,
    check: bool,
    workers: &[Worker],
    mut monitor: Option<crate::soak::Test>,
    mut desk: Option<&mut Desk>,
) -> Result<String> {
    let mut msg = Msg::default();
    let mut rounds = 0;
    let mut baseline = None;
    let mut editor: Option<Editor> = None;
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        if msg.0 != hwnd || msg.1 != UPDATE {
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
                for (action, index, text) in desk::actions() {
                    match action.as_str() {
                        "draft" => d.draft(index, text),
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
                        "queue" => {
                            let _ = d.queue(index, &text);
                            repaint = true;
                        }
                        "cancelNext" => {
                            let _ = d.recover_queue(index);
                            repaint = true;
                        }
                        "send" => {
                            if let Ok(req) = d.prepare(index, &text) {
                                let i = d.routes[index].0;
                                if let Err(mpsc::SendError(Command::Submit(req))) =
                                    workers[i].stop.send(Command::Submit(req))
                                {
                                    d.response(i, &req.thread, &req.client, State::NotSent);
                                }
                            }
                            repaint = true;
                        }
                        "resolve" if d.uncertain(index) => {
                            let body="El mensaje puede haber llegado. Comprueba el hilo antes de volver a enviarlo.\n\nSi ya lo revisaste, puedes recuperar el texto en el borrador sin enviarlo.\n\n¿Recuperar el texto? Elige No para abrir el hilo en Codex.\0".encode_utf16().collect::<Vec<_>>();
                            let title = "CodexKeep · Revisar envío\0"
                                .encode_utf16()
                                .collect::<Vec<_>>();
                            match MessageBoxW(hwnd, body.as_ptr(), title.as_ptr(), 0x233) {
                                6 => {
                                    let _ = d.recover_pending(index);
                                    repaint = true;
                                }
                                7 => {
                                    let (i, id) = &d.routes[index];
                                    let _ = workers[*i].stop.send(Command::Open(id.clone()));
                                }
                                _ => {}
                            }
                        }
                        "more" if d.enabled(index) => {
                            let (i, id) = &d.routes[index];
                            if d.more[*i].remove(id) {
                                let _ = workers[*i].stop.send(Command::More(id.clone()));
                                repaint = true;
                            }
                        }
                        "open" if d.enabled(index) => {
                            let (i, id) = &d.routes[index];
                            let _ = workers[*i].stop.send(Command::Open(id.clone()));
                        }
                        "closing" => {
                            if d.flush().is_ok() {
                                native::destroy_matrix();
                                return Ok(String::new());
                            }
                            repaint = true
                        }
                        _ => {}
                    }
                }
                if msg.1 == 0x113 {
                    let old = d.error;
                    let _ = d.flush();
                    repaint |= old != d.error;
                }
                if repaint {
                    paint(hwnd, panels, Some(d))?
                }
            }
            continue;
        }
        let Ok((i, update)) = rx.try_recv() else {
            continue;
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
                    d.observe(i, Some(h.clone()));
                    for slot in waiting {
                        if let Ok(req) = d.prepare_queued(slot) {
                            if let Err(mpsc::SendError(Command::Submit(req))) =
                                workers[i].stop.send(Command::Submit(req))
                            {
                                d.response(i, &req.thread, &req.client, State::NotSent);
                            }
                        }
                    }
                }
                Update::Offline | Update::Locked => d.observe(i, None),
                Update::Sent(id, client, state) => d.response(i, id, client, *state),
                _ => {}
            }
            if matches!(
                &update,
                Update::Locked | Update::Sent(_, _, State::WrongOwner)
            ) && editor.as_ref().is_some_and(|e| d.routes[e.slot].0 == i)
            {
                editor = None;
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
    sync::validate(&profiles)?;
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
    let workers = profiles
        .into_iter()
        .enumerate()
        .map(|(i, p)| spawn(hwnd, i, exe.clone(), p, tx.clone(), mode, writable))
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
    );
    desk::activate(false);
    for w in &workers {
        let _ = w.stop.send(Command::Stop);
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
    let initial = frame(&panels);
    assert!(!initial.contains("synthetic-private-id"));
    assert!(initial.contains("A · 70%") && initial.contains("B · 30%"));
    let before = initial.split("\nC\t").last().unwrap();
    panels[0].apply(event("complete", "65%"));
    let after = frame(&panels);
    assert_eq!(before, after.split("\nC\t").last().unwrap());
    assert!(after.contains("complete") && !after.contains("partial"));
    panels[0].apply(Update::Locked);
    let locked = frame(&panels);
    assert!(!locked.contains("complete") && !locked.contains("65%"));
    assert_eq!(before, locked.split("\nC\t").last().unwrap());
}
