//! Shell integration for --keep. All calls belong on the UI thread.
use crate::native::win::{Msg, ShowWindow, H};

const ICON: H = 1;
const CALLBACK: u32 = 0x8000 + 74;
const FORWARDED: u32 = 0x8000 + 75;
const WM_HOTKEY: u32 = 0x312;
const HOTKEY: i32 = 0x4d52;
const SHORTCUTS: [(&str, u32, u8); 4] = [
    ("Desactivado", 0, 0),
    ("Ctrl + Alt + M", 3, b'M'),
    ("Ctrl + Alt + X", 3, b'X'),
    ("Ctrl + Mayús + M", 6, b'M'),
];
const SHOW: i32 = 1;
const HIDE: i32 = 2;
const ADD: i32 = 20;
const REMOVE: i32 = 30;
const REPORT: i32 = 5;
const STARTUP: i32 = 4;
const EXIT: i32 = 3;
const SHORTCUT: i32 = 10;
const NIM_ADD: u32 = 0;
const NIM_MODIFY: u32 = 1;
const NIM_DELETE: u32 = 2;

#[derive(Debug, PartialEq)]
pub enum Action {
    Pass,
    Handled,
    Add,
    Remove(usize),
    Report,
    Shortcut(usize),
    Exit,
}

// NOTIFYICONDATAW from shellapi.h. Use the legacy callback convention
// (wParam = icon ID, lParam = event), including WM_LBUTTONDBLCLK.
#[repr(C)]
struct Icon {
    size: u32,
    hwnd: H,
    id: u32,
    flags: u32,
    callback: u32,
    icon: H,
    tip: [u16; 128],
    state: u32,
    mask: u32,
    info: [u16; 256],
    timeout: u32,
    title: [u16; 64],
    info_flags: u32,
    guid: [u32; 4],
    balloon_icon: H,
}
#[link(name = "shell32")]
extern "system" {
    fn Shell_NotifyIconW(operation: u32, data: *const Icon) -> i32;
}
type Proc = unsafe extern "system" fn(H, u32, H, H, usize, usize) -> H;
#[link(name = "comctl32")]
extern "system" {
    fn SetWindowSubclass(hwnd: H, proc: Proc, id: usize, data: usize) -> i32;
    fn RemoveWindowSubclass(hwnd: H, proc: Proc, id: usize) -> i32;
    fn DefSubclassProc(hwnd: H, msg: u32, w: H, l: H) -> H;
}
#[link(name = "user32")]
extern "system" {
    fn RegisterWindowMessageW(name: *const u16) -> u32;
    fn LoadIconW(module: H, name: H) -> H;
    fn PostMessageW(hwnd: H, msg: u32, w: H, l: H) -> i32;
    fn IsIconic(hwnd: H) -> i32;
    fn IsWindowEnabled(hwnd: H) -> i32;
    fn GetLastActivePopup(hwnd: H) -> H;
    fn SetForegroundWindow(hwnd: H) -> i32;
    fn GetForegroundWindow() -> H;
    fn RegisterHotKey(hwnd: H, id: i32, modifiers: u32, key: u32) -> i32;
    fn UnregisterHotKey(hwnd: H, id: i32) -> i32;
    fn CreatePopupMenu() -> H;
    fn DestroyMenu(menu: H) -> i32;
    fn AppendMenuW(menu: H, flags: u32, id: H, text: *const u16) -> i32;
    fn TrackPopupMenu(menu: H, flags: u32, x: i32, y: i32, reserved: i32, hwnd: H, rect: H) -> i32;
    fn GetCursorPos(point: &mut [i32; 2]) -> i32;
}

fn put(out: &mut [u16], text: &str) {
    // Only fixed, short strings from this module are accepted.
    for (slot, unit) in out.iter_mut().zip(text.encode_utf16().chain([0])) {
        *slot = unit;
    }
}
fn data(hwnd: H) -> Icon {
    let mut icon: Icon = unsafe { std::mem::zeroed() };
    icon.size = std::mem::size_of::<Icon>() as u32;
    icon.hwnd = hwnd;
    icon.id = ICON as u32;
    icon
}
fn notice(hwnd: H, text: &str) -> Icon {
    let mut icon = data(hwnd);
    icon.flags = 0x10; // NIF_INFO
    icon.info_flags = 1 | 0x10 | 0x80; // NIIF_INFO, NOSOUND, RESPECT_QUIET_TIME
    icon.timeout = 5000;
    put(&mut icon.title, "CodexKeep");
    put(
        &mut icon.info,
        match text {
            "reply" => "Hay una respuesta nueva. Abre CodexKeep para verla.",
            "pending" => "CodexKeep seguirá en la bandeja hasta terminar las tareas.",
            "startup" => "No se pudo cambiar el inicio con Windows.",
            "shortcut" => "No se pudo activar el atajo. Comprueba si ya está en uso.",
            _ => "Hay novedades en CodexKeep.",
        },
    );
    icon
}
unsafe fn install(hwnd: H, operation: u32) -> bool {
    let mut icon = data(hwnd);
    icon.icon = LoadIconW(0, 32512); // Shared IDI_APPLICATION; never DestroyIcon.
    icon.flags = 1 | 2 | 4; // NIF_MESSAGE | NIF_ICON | NIF_TIP

    // The optional integration test registers only a hidden temporary icon.
    #[cfg(test)]
    {
        icon.flags |= 8; // NIF_STATE
        icon.state = 1; // NIS_HIDDEN
        icon.mask = 1;
    }
    icon.callback = CALLBACK;
    put(&mut icon.tip, "CodexKeep");
    icon.icon != 0 && Shell_NotifyIconW(operation, &icon) != 0
}

// A sent broadcast does not pass through GetMessageW. Keep only the registered
// message number in the subclass, never a pointer to the movable Tray object.
unsafe extern "system" fn subclass(hwnd: H, msg: u32, w: H, l: H, id: usize, restart: usize) -> H {
    if msg as usize == restart {
        if !install(hwnd, NIM_ADD) && !install(hwnd, NIM_MODIFY) {
            // A hidden window must stay reachable even if Explorer is unavailable.
            ShowWindow(hwnd, 4);
        }
        return 0;
    }
    if msg == CALLBACK {
        PostMessageW(hwnd, FORWARDED, w, l);
        return 0;
    }
    if msg == 0x82 {
        // WM_NCDESTROY
        RemoveWindowSubclass(hwnd, subclass, id);
    }
    DefSubclassProc(hwnd, msg, w, l)
}

struct Menu(H);
impl Drop for Menu {
    fn drop(&mut self) {
        unsafe {
            DestroyMenu(self.0);
        }
    }
}
impl Menu {
    unsafe fn append(&self, id: i32, flags: u32, text: &str) -> Option<()> {
        let wide: Vec<_> = text.encode_utf16().chain([0]).collect();
        (AppendMenuW(self.0, flags, id as H, wide.as_ptr()) != 0).then_some(())
    }
    unsafe fn choose(
        hwnd: H,
        selected: usize,
        startup: Option<bool>,
        counts: &[usize],
        verifying: bool,
    ) -> Option<i32> {
        let mut point = [0; 2];
        if GetCursorPos(&mut point) == 0 {
            return None;
        }
        let h = CreatePopupMenu();
        if h == 0 {
            return None;
        }
        let menu = Self(h);
        menu.append(SHOW, 0, "Mostrar CodexKeep")?;
        menu.append(HIDE, 0, "Ocultar")?;
        menu.append(0, 0x800, "")?;
        if let Some(on) = startup {
            menu.append(STARTUP, if on { 8 } else { 0 }, "Iniciar con Windows")?;
        }
        menu.append(0, 1, "Atajo global")?;
        for (index, (label, _, _)) in SHORTCUTS.iter().enumerate() {
            menu.append(
                SHORTCUT + index as i32,
                if index == selected { 8 } else { 0 },
                label,
            )?;
        }
        menu.append(0, 0x800, "")?;
        if verifying {
            menu.append(0, 1, "Verificando cuenta…")?;
        } else {
            if counts.len() < crate::sync::MAX_VISIBLE {
                if startup == Some(true) {
                    menu.append(
                        0,
                        1,
                        "Desactiva el inicio con Windows para añadir otra cuenta",
                    )?;
                } else {
                    menu.append(ADD, 0, "Añadir cuenta…")?;
                }
            }
            if counts.len() > 1 {
                for (i, count) in counts.iter().enumerate() {
                    let label = if *count == 0 {
                        format!("Retirar cuenta {}…", i + 1)
                    } else {
                        format!("Cuenta {} · retira primero sus cuadros", i + 1)
                    };
                    menu.append(REMOVE + i as i32, if *count == 0 { 0 } else { 1 }, &label)?;
                }
            }
        }
        menu.append(0, 0x800, "")?;
        menu.append(REPORT, 0, "Diagnóstico local")?;
        menu.append(EXIT, 0, "Salir")?;
        SetForegroundWindow(hwnd);
        let command = TrackPopupMenu(h, 0x182, point[0], point[1], 0, hwnd, 0);
        PostMessageW(hwnd, 0, 0, 0);
        Some(command)
    }
}

pub struct Tray {
    hwnd: H,
    selected: usize,
    startup: Option<crate::startup::Startup>,
}
impl Tray {
    pub unsafe fn new(
        hwnd: H,
        startup: Option<crate::startup::Startup>,
        saved: usize,
    ) -> Option<Self> {
        let name: Vec<_> = "TaskbarCreated".encode_utf16().chain([0]).collect();
        let restart = RegisterWindowMessageW(name.as_ptr());
        if hwnd == 0
            || restart == 0
            || SetWindowSubclass(hwnd, subclass, CALLBACK as usize, restart as usize) == 0
        {
            return None;
        }
        if !install(hwnd, NIM_ADD) {
            RemoveWindowSubclass(hwnd, subclass, CALLBACK as usize);
            return None;
        }
        let mut tray = Self {
            hwnd,
            selected: 0,
            startup,
        };
        tray.select(saved);
        Some(tray)
    }
    pub unsafe fn show(&self) {
        ShowWindow(self.hwnd, if IsIconic(self.hwnd) != 0 { 9 } else { 5 });
        SetForegroundWindow(GetLastActivePopup(self.hwnd));
    }
    pub unsafe fn hide(&self) -> bool {
        if IsWindowEnabled(self.hwnd) == 0
            || !(install(self.hwnd, NIM_MODIFY) || install(self.hwnd, NIM_ADD))
        {
            return false;
        }
        ShowWindow(self.hwnd, 0);
        true
    }
    pub unsafe fn reply(&self) {
        if GetForegroundWindow() != self.hwnd {
            self.notify("reply");
        }
    }
    pub unsafe fn notify(&self, text: &str) {
        Shell_NotifyIconW(NIM_MODIFY, &notice(self.hwnd, text));
    }
    pub unsafe fn select(&mut self, index: usize) {
        let Some(&(_, mods, key)) = SHORTCUTS.get(index) else {
            return;
        };
        if index == self.selected {
            return;
        }
        // A distinct registration ID keeps the previous shortcut on conflict.
        if index != 0
            && RegisterHotKey(self.hwnd, HOTKEY + index as i32, mods | 0x4000, key as u32) == 0
        {
            self.notify("shortcut");
            return;
        }
        if self.selected != 0 {
            UnregisterHotKey(self.hwnd, HOTKEY + self.selected as i32);
        }
        self.selected = index;
    }
    pub unsafe fn handle(&mut self, msg: &Msg, counts: &[usize], verifying: bool) -> Action {
        if msg.0 != self.hwnd {
            return Action::Pass;
        }
        if msg.1 == WM_HOTKEY && self.selected != 0 && msg.2 == (HOTKEY + self.selected as i32) as H
        {
            if GetForegroundWindow() == self.hwnd && IsIconic(self.hwnd) == 0 {
                self.hide();
            } else {
                self.show();
            }
            return Action::Handled;
        }
        if !matches!(msg.1, CALLBACK | FORWARDED) || msg.2 != ICON {
            return Action::Pass;
        }
        match msg.3 {
            0x203 | 0x405 => self.show(), // Double click or balloon click
            0x205 if IsWindowEnabled(self.hwnd) == 0 => self.show(),
            0x205 => {
                let enabled = self.startup.as_ref().and_then(|s| s.enabled().ok());
                match Menu::choose(self.hwnd, self.selected, enabled, counts, verifying) {
                    Some(STARTUP) if !verifying => {
                        if let (Some(s), Some(on)) = (&self.startup, enabled) {
                            if s.toggle(on).is_err() {
                                self.notify("startup");
                            }
                        }
                    }
                    Some(SHOW) => self.show(),
                    Some(HIDE) => {
                        self.hide();
                    }
                    Some(ADD) => return Action::Add,
                    Some(n) if n >= REMOVE => return Action::Remove((n - REMOVE) as usize),
                    Some(REPORT) => return Action::Report,
                    Some(EXIT) => return Action::Exit,
                    Some(cmd) if cmd >= SHORTCUT => {
                        let index = (cmd - SHORTCUT) as usize;
                        self.select(index);
                        if index == self.selected {
                            return Action::Shortcut(index);
                        }
                    }

                    _ => {}
                }
            }
            _ => {}
        }
        Action::Handled
    }
}
impl Drop for Tray {
    fn drop(&mut self) {
        unsafe {
            if self.selected != 0 {
                UnregisterHotKey(self.hwnd, HOTKEY + self.selected as i32);
            }
            RemoveWindowSubclass(self.hwnd, subclass, CALLBACK as usize);
            Shell_NotifyIconW(NIM_DELETE, &data(self.hwnd));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    #[cfg(target_pointer_width = "64")]
    fn notify_icon_layout_matches_windows_x64() {
        use std::mem::{offset_of, size_of};
        assert_eq!(size_of::<Icon>(), 976);
        assert_eq!(offset_of!(Icon, icon), 32);
        assert_eq!(offset_of!(Icon, info), 304);
        assert_eq!(offset_of!(Icon, balloon_icon), 968);
    }
    #[test]
    #[ignore = "requires an interactive Windows shell, uses a temporary hidden icon"]
    fn hidden_shell_icon_round_trip() {
        use crate::native::{
            self,
            win::{IsWindowVisible, PeekMessageW, SendMessageW},
        };
        unsafe {
            let hwnd = native::create_matrix(crate::receive, 1);
            assert_ne!(hwnd, 0);
            let mut tray = Tray::new(hwnd, None, 0).expect("Windows notification area");
            assert_eq!(tray.selected, 0);
            assert!(tray.hide());
            assert_eq!(IsWindowVisible(hwnd), 0);
            let restart: Vec<_> = "TaskbarCreated".encode_utf16().chain([0]).collect();
            // Deliver only to this test window. Never restart Explorer.
            SendMessageW(hwnd, RegisterWindowMessageW(restart.as_ptr()), 0, 0);
            assert!(install(hwnd, NIM_MODIFY));
            SendMessageW(hwnd, CALLBACK, ICON, 0x200);
            let mut msg = Msg::default();
            assert_ne!(PeekMessageW(&mut msg, hwnd, FORWARDED, FORWARDED, 1), 0);
            assert_eq!(tray.handle(&msg, &[0], false), Action::Handled);
            drop(tray);
            assert!(!install(hwnd, NIM_MODIFY));
            native::destroy_matrix();
        }
    }
    #[test]
    #[ignore = "briefly registers Ctrl+Alt+M and Ctrl+Alt+X in the interactive session"]
    fn shortcut_registration_survives_conflict_and_releases_keys() {
        use crate::native;
        // Use a thread registration to emulate another owner. Only release
        // registrations created by this test. Never synthesize keystrokes.
        unsafe fn reserve(index: usize) -> bool {
            let (_, mods, key) = SHORTCUTS[index];
            RegisterHotKey(0, index as i32, mods | 0x4000, key as u32) != 0
        }
        unsafe {
            let hwnd = native::create_matrix(crate::receive, 1);
            assert_ne!(hwnd, 0);
            // No shell icon, so a deliberate conflict cannot display a balloon.
            let mut tray = Tray {
                hwnd,
                selected: 0,
                startup: None,
            };
            tray.select(1);
            assert_eq!(tray.selected, 1, "Ctrl+Alt+M unavailable");
            assert!(reserve(2), "Ctrl+Alt+X unavailable");
            tray.select(2);
            assert_eq!(tray.selected, 1);
            assert!(!reserve(1), "previous shortcut was released on conflict");
            assert_ne!(UnregisterHotKey(0, 2), 0);

            tray.select(2);
            assert_eq!(tray.selected, 2);
            assert!(reserve(1));
            assert_ne!(UnregisterHotKey(0, 1), 0);
            assert!(!reserve(2));
            tray.select(0);
            assert!(reserve(2));
            assert_ne!(UnregisterHotKey(0, 2), 0);
            tray.select(1);
            assert_eq!(tray.selected, 1);
            drop(tray);
            assert!(reserve(1));
            assert_ne!(UnregisterHotKey(0, 1), 0);
            native::destroy_matrix();
        }
    }

    #[test]
    fn notifications_never_echo_caller_content() {
        let payload = notice(17, "private text and a folder");
        let line = |buf: &[u16]| {
            String::from_utf16(&buf[..buf.iter().position(|v| *v == 0).unwrap()]).unwrap()
        };
        assert_eq!(line(&payload.info), "Hay novedades en CodexKeep.");
        assert_eq!(line(&payload.title), "CodexKeep");
        assert!(line(&notice(17, "reply").info).contains("respuesta"));
        assert_ne!(payload.info_flags & 0x10, 0);
    }
}
