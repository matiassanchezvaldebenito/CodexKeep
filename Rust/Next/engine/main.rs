#![cfg_attr(not(test), windows_subsystem = "windows")]
mod accounts;
mod approval;
mod attachments;
mod benchmark;
mod branches;
mod catalog;
mod clipboard_files;
mod create;
mod desk;
mod details;
mod diagnostics;
mod direct;
mod discovery;
mod folder;
mod history_actions;
mod limits;
#[path = "../native.rs"]
mod native;
mod outbox;
mod picker;
mod reader;
mod repo;
mod repo_menu;
mod requests;
mod soak;
mod startup;
mod stream;
mod sync;
mod tray;
mod vault;
mod watch;
mod withdraw;
mod writer;
use limits::Account;
use native::win::*;
use reader::Result;
use std::{
    env, fs,
    path::Path,
    time::{SystemTime, UNIX_EPOCH},
};

#[link(name = "user32")]
extern "system" {
    fn GetDlgItem(h: H, id: i32) -> H;
    fn SetWindowTextW(h: H, s: *const u16) -> i32;
}
unsafe extern "C" fn receive(action: *const u16, index: i32, value: *const u16) {
    let mut n = 0;
    while *action.add(n) != 0 {
        n += 1
    }
    let action = String::from_utf16_lossy(std::slice::from_raw_parts(action, n));
    if desk::capture(&action, index, value) {
        return;
    }
    match action.as_str() {
        "closing" => native::destroy_matrix(),
        "closed" => PostQuitMessage(0),
        _ => (),
    }
}
fn clean(s: &str) -> String {
    s.replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\r', "\\r")
        .replace('\n', "\\n")
        .replace('\0', "�")
}
type Messages = Vec<(bool, String)>;
fn append_card(
    data: &mut String,
    accounts: &[Account],
    owner: usize,
    key: &str,
    messages: &Messages,
    status: &str,
) {
    let fields = card_fields(accounts, owner, key, status);
    append_messages(data, &fields, messages);
}
fn card_fields(accounts: &[Account], owner: usize, key: &str, status: &str) -> Vec<String> {
    let mut fields = vec![String::new(); 18];
    fields[0] = clean(key);
    fields[1] = format!("Hilo {}", key);
    fields[2] = status.into();
    fields[3] = "Solo lectura".into();
    fields[17] = clean(&limits::pane(accounts, owner));
    fields
}
fn append_messages(data: &mut String, fields: &[String], messages: &Messages) {
    data.push_str(&format!("C\t{}\n", fields.join("\t")));
    for (user, t) in messages {
        data.push_str(if *user { "U\t" } else { "A\t" });
        data.push_str(&clean(t));
        data.push('\n');
    }
}
fn render(accounts: &[Account], panes: &[(usize, Messages)]) -> String {
    let mut data = format!("Solo lectura\t0\t{}\n", clean(limits::header(accounts)));
    for (i, (owner, messages)) in panes.iter().enumerate() {
        append_card(
            &mut data,
            accounts,
            *owner,
            &(i + 1).to_string(),
            messages,
            "Lectura de historial",
        );
    }
    data
}
fn demo(multi: bool) -> (Vec<Account>, Vec<(usize, Messages)>) {
    let mut accounts = vec![Account {
        alias: "A".into(),
        quota: "Libre 5h 70% · 7d 35%".into(),
    }];
    if multi {
        accounts.push(Account {
            alias: "B".into(),
            quota: "Libre 5h 15% · 7d 90%".into(),
        })
    }
    let panes = (0..6)
        .map(|i| {
            (
                i % accounts.len(),
                vec![
                    (true, format!("Ensayo {}", i + 1)),
                    (false, "Datos simulados · Sin conexión".into()),
                ],
            )
        })
        .collect();
    (accounts, panes)
}
fn live(exe: &str, path: &str) -> Result<(Vec<Account>, Vec<(usize, Messages)>)> {
    let raw = fs::read_to_string(path).map_err(|_| "archivo de ensayo")?;
    let ids: Vec<_> = raw.lines().collect();
    if ids.len() != 6
        || ids.iter().enumerate().any(|(i, id)| {
            id.len() != 36
                || !id.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
                || ids[..i].contains(id)
        })
    {
        return Err("hilos de ensayo inválidos");
    }
    let mut rpc = reader::Reader::open(Path::new(exe))?;
    let now = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_err(|_| "reloj")?
        .as_secs() as i64;
    let quota = limits::quota(&rpc.limits()?, now);
    let mut panes = vec![];
    for id in ids {
        let messages = rpc.history(id)?;
        if messages.len() < 2 || !messages.iter().any(|(u, _)| *u) || messages.last().unwrap().0 {
            return Err("historial incompleto");
        }
        panes.push((0, messages));
    }
    Ok((
        vec![Account {
            alias: "Actual".into(),
            quota,
        }],
        panes,
    ))
}
unsafe fn display(accounts: &[Account], panes: &[(usize, Messages)], check: bool) -> Result<()> {
    let hwnd = native::create_matrix(receive, check as i32);
    let title: Vec<u16> = "CodexKeep · Piloto de lectura\0".encode_utf16().collect();
    SetWindowTextW(hwnd, title.as_ptr());
    let data: Vec<u16> = render(accounts, panes).encode_utf16().chain([0]).collect();
    native::update_matrix(data.as_ptr());
    for (i, (_, m)) in panes.iter().enumerate() {
        let edit = GetDlgItem(hwnd, 100 + i as i32);
        if edit == 0
            || SendMessageW(edit, 0xcf, 1, 0) == 0
            || native::inspect_matrix(i, 2) <= native::inspect_matrix(i, 0)
            || native::inspect_matrix(i, 9) != i32::from(accounts.len() == 1)
            || native::inspect_matrix(i, 10) != i32::from(accounts.len() > 1)
            || native::inspect_matrix(i, 7) != m.len() as i32
            || native::inspect_matrix(i, 8) != m.iter().filter(|(u, _)| *u).count() as i32
        {
            native::destroy_matrix();
            return Err("panel nativo");
        }
    }
    if check {
        native::destroy_matrix();
        return Ok(());
    }
    let mut msg = Msg::default();
    while GetMessageW(&mut msg, 0, 0, 0) > 0 {
        TranslateMessage(&msg);
        DispatchMessageW(&msg);
    }
    Ok(())
}
fn run(args: &[String]) -> Result<String> {
    if let [flag, path] = args {
        if flag == "--bench" {
            return unsafe { benchmark::run(Path::new(path)) };
        }
    }
    if args.is_empty()
        || matches!(args,[flag] if flag=="--keep")
        || matches!(args,[flag,_] if flag=="--import")
    {
        let cli = discovery::installed()?;
        let mut start = vec![
            "--keep".into(),
            cli.to_str().ok_or("Ruta de Codex no válida")?.to_owned(),
        ];
        if let [_, file] = args {
            start.push(file.clone());
        }
        return run(&start);
    }
    if args.first().is_some_and(|s| s == "--keep") {
        let (exe, profiles, desk) = desk::open(args)?;
        let result = unsafe { watch::run(exe.clone(), profiles, "--keep", Some(desk)) }?;
        if result == "restart" {
            let fail = "Cuentas guardadas. Vuelve a abrir CodexKeep sin importar datos.";
            std::process::Command::new(env::current_exe().map_err(|_| fail)?)
                .arg("--keep")
                .arg(exe)
                .spawn()
                .map_err(|_| fail)?;
        }
        return Ok(String::new());
    }
    if let [flag, exe, path] = args {
        if matches!(
            flag.as_str(),
            "--watch" | "--check-watch" | "--watch-profiles" | "--soak" | "--check-soak"
        ) {
            let profiles = if flag == "--watch-profiles" {
                sync::profiles(Path::new(path))?
            } else {
                let ids = fs::read_to_string(path)
                    .map_err(|_| "archivo de hilos")?
                    .lines()
                    .map(str::to_owned)
                    .collect();
                vec![sync::Profile {
                    home: None,
                    ids,
                    owner: None,
                }]
            };
            return unsafe { watch::run(exe.into(), profiles, flag, None) };
        }
    }
    let (accounts, panes) = match args {
        [flag]
            if matches!(
                flag.as_str(),
                "--demo" | "--check" | "--check-one" | "--demo-multi"
            ) =>
        {
            demo(flag == "--check" || flag == "--demo-multi")
        }
        [flag, exe, path] if flag == "--check-live" => live(exe, path)?,
        _ => return Err("modo requerido"),
    };
    unsafe { display(&accounts, &panes, args[0].starts_with("--check"))? };
    Ok(format!(
        "ok panes={} messages={} accounts={} quota={} clr={}",
        panes.len(),
        panes.iter().map(|(_, m)| m.len()).sum::<usize>(),
        accounts.len(),
        limits::header(&accounts) != "Cuota sin datos" && !limits::header(&accounts).is_empty(),
        unsafe { has_clr() }
    ))
}
unsafe fn has_clr() -> bool {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetModuleHandleA(name: *const u8) -> H;
    }
    GetModuleHandleA(b"coreclr.dll\0".as_ptr()) != 0 || GetModuleHandleA(b"clr.dll\0".as_ptr()) != 0
}
fn main() {
    let args: Vec<_> = env::args().skip(1).collect();
    let r = run(&args);
    if args.first().is_some_and(|a| a.starts_with("--check")) {
        let _ = fs::write(
            "check.log",
            match &r {
                Ok(s) => s.as_str(),
                Err(e) => e,
            },
        );
    }
    if let Err(e) = r {
        if args.is_empty()
            || args
                .first()
                .is_some_and(|s| matches!(s.as_str(), "--keep" | "--import"))
        {
            #[link(name = "user32")]
            extern "system" {
                fn MessageBoxW(h: H, text: *const u16, title: *const u16, flags: u32) -> i32;
            }
            unsafe {
                MessageBoxW(
                    0,
                    e.encode_utf16().chain([0]).collect::<Vec<_>>().as_ptr(),
                    "CodexKeep\0".encode_utf16().collect::<Vec<_>>().as_ptr(),
                    16,
                );
            }
        }
        std::process::exit(1)
    }
}
#[test]
fn protocol_escape() {
    let (a, mut p) = demo(false);
    p[0].1[0].1 = "a\nC\tb\0".into();
    let raw = render(&a, &p);
    assert_eq!(raw.lines().filter(|s| s.starts_with("C\t")).count(), 6);
    assert_eq!(raw.matches("Libre").count(), 1);
    let (a, p) = demo(true);
    assert_eq!(render(&a, &p).matches("Libre").count(), 6);
}
