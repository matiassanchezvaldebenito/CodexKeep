#![allow(dead_code)]
pub(crate) mod history;
#[path = "../win.rs"]
pub(crate) mod win;
use std::cell::{Cell, RefCell};
use win::*;
#[link(name = "user32")]
extern "system" {
    fn SetWindowLongPtrW(h: H, i: i32, v: H) -> H;
    fn CallWindowProcW(p: H, h: H, m: u32, a: H, b: H) -> H;
    fn GetKeyState(k: i32) -> i16;
    fn DestroyWindow(h: H) -> i32;
    fn CreatePopupMenu() -> H;
    fn AppendMenuW(h: H, flags: u32, id: H, t: *const u16) -> i32;
    fn DestroyMenu(h: H) -> i32;
    fn TrackPopupMenu(h: H, f: u32, x: i32, y: i32, z: i32, w: H, p: H) -> i32;
    fn GetCursorPos(p: &mut [i32; 2]) -> i32;
    fn SetCapture(h: H) -> H;
    fn ReleaseCapture() -> i32;
    fn GetFocus() -> H;
    fn GetDC(h: H) -> H;
    fn ReleaseDC(h: H, d: H) -> i32;
    fn IsClipboardFormatAvailable(f: u32) -> i32;
    fn PostMessageW(h: H, m: u32, a: H, b: H) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn DragAcceptFiles(h: H, b: i32);
    fn DragQueryFileW(drop: H, i: u32, p: *mut u16, n: u32) -> u32;
    fn DragQueryPoint(drop: H, p: &mut [i32; 2]) -> i32;
    fn DragFinish(drop: H);
}
type Callback = unsafe extern "C" fn(*const u16, i32, *const u16);
thread_local! {
static UI:RefCell<Ui>=Default::default();
static HOST:Cell<Option<Callback>>=Cell::new(None);
static WINDOW:Cell<H>=Cell::new(0);
static OLD:Cell<H>=Cell::new(0);
static SYNC:Cell<bool>=Cell::new(false);
}
fn ui<T>(f: impl FnOnce(&mut Ui) -> T) -> T {
    UI.with(|s| f(&mut s.borrow_mut()))
}
fn emit(action: &str, i: usize, value: &str) {
    if let Some(cb) = HOST.get() {
        unsafe { cb(wide(action).as_ptr(), i as i32, wide(value).as_ptr()) }
    }
}
fn redraw() {
    unsafe {
        InvalidateRect(WINDOW.get(), std::ptr::null(), 0);
    }
}
fn unescape(s: &str) -> String {
    let mut chars = s.chars();
    let mut result = String::new();
    while let Some(c) = chars.next() {
        if c == '\\' {
            result.push(match chars.next() {
                Some('n') => '\n',
                Some('r') => '\r',
                Some('t') => '\t',
                Some(c) => c,
                None => '\\',
            })
        } else {
            result.push(c)
        }
    }
    result
}
#[derive(Default)]
struct Card {
    fields: Vec<String>,
    messages: Vec<(bool, String)>,
    history: history::History,
    area: Rect,
    scroll: i32,
    max: i32,
    follow: bool,
    prepend: bool,
    hidden: bool,
}
impl Card {
    fn get(&self, n: usize) -> &str {
        self.fields.get(n).map_or("", String::as_str)
    }
    fn yes(&self, n: usize) -> bool {
        self.get(n) == "1"
    }
    fn top(&self) -> i32 {
        self.area.1 + 52
    }
    fn bottom(&self) -> i32 {
        self.area.3 - 67
    }
    fn local(&self, x: i32, y: i32) -> (i32, i32) {
        (x - self.area.0 - 12, y - self.top() + self.scroll)
    }
    fn scroll(&mut self, delta: i32) {
        self.scroll = (self.scroll + delta).clamp(0, self.max);
        self.follow = self.scroll == self.max;
    }
}
#[derive(Default)]
struct Ui {
    cards: Vec<Card>,
    notice: String,
    quota: String,
    undo: bool,
    can_start: bool,
    zoom: Option<String>,
    edit: [H; 6],
    fonts: [H; 4],
    brush: H,
    drag: Option<usize>,
    selection: Option<usize>,
    current: Option<usize>,
    bench: bool,
}
impl Ui {
    fn hit(&self, x: i32, y: i32) -> Option<usize> {
        self.cards.iter().position(|c| {
            let Rect(l, t, r, b) = c.area;
            x >= l && x < r && y >= t && y < b
        })
    }
    fn sync(&mut self, raw: &str) {
        let mut lines = raw.lines();
        let mut meta = lines.next().unwrap_or("").split('\t');
        self.notice = unescape(meta.next().unwrap_or(""));
        self.undo = meta.next() == Some("1");
        self.quota = unescape(meta.next().unwrap_or(""));
        self.can_start = meta.next() == Some("1");
        let mut next = Vec::<Card>::new();
        for line in lines {
            let Some((role, body)) = line.split_once('\t') else {
                continue;
            };
            if role == "C" {
                if next.len() >= 6 {
                    break;
                }
                next.push(Card {
                    fields: body.split('\t').map(unescape).collect(),
                    follow: true,
                    ..Default::default()
                });
            } else if let Some(c) = next.last_mut() {
                c.messages.push((role == "U", unescape(body)));
            }
        }
        for c in &mut next {
            if let Some(pos) = self.cards.iter().position(|prev| prev.get(0) == c.get(0)) {
                let prev = self.cards.remove(pos);
                // layout() skips a zero-width client while minimized.
                c.area = prev.area;
                c.history = prev.history;
                c.max = prev.max;
                c.scroll = prev.scroll;
                c.follow = prev.follow;
                if prev.messages == c.messages {
                    continue;
                }
                c.prepend = !prev.messages.is_empty()
                    && c.messages.len() > prev.messages.len()
                    && c.messages.ends_with(&prev.messages);
            }
            c.history.set(c.messages.clone());
        }
        self.cards = next;
        if !self
            .cards
            .iter()
            .any(|c| Some(c.get(0)) == self.zoom.as_deref())
        {
            self.zoom = None;
        }
    }
    fn arrange(&mut self, w: i32, h: i32) -> [(H, Rect); 6] {
        let n = if self.zoom.is_some() {
            1
        } else {
            self.cards.len() as i32
        };
        let cols = if w < 660 {
            1
        } else if w >= 990 && n >= 5 {
            3
        } else {
            2
        };
        let rows = ((n + cols - 1) / cols).max(1);
        let (ww, hh) = (w - 12, h - 60);
        let mut result = self.edit.map(|e| (e, Rect::default()));
        for (idx, c) in self.cards.iter_mut().enumerate() {
            if self.zoom.as_deref().is_some_and(|id| id != c.get(0)) {
                c.area = Rect::default();
                continue;
            }
            let j = if n == 1 { 0 } else { idx as i32 };
            let row = j / cols;
            let width = ww / (n - row * cols).min(cols);
            let height = hh / rows;
            let (x, y, cw, ch) = if n == 3 && cols > 1 {
                if j == 0 {
                    (0, 0, ww / 2, hh)
                } else {
                    (ww / 2, (j - 1) * hh / 2, ww / 2, hh / 2)
                }
            } else {
                (j % cols * width, row * height, width, height)
            };
            c.area = Rect(x + 10, y + 56, x + cw + 1, y + ch + 47);
            result[idx].1 = c.area;
        }
        result
    }
}
fn edit_text(e: H) -> String {
    unsafe {
        let mut s = vec![0u16; SendMessageW(e, 14, 0, 0).max(0) as usize + 1];
        let n = SendMessageW(e, 13, s.len() as H, s.as_mut_ptr() as H);
        String::from_utf16_lossy(&s[..n as usize])
    }
}
unsafe fn layout() {
    let h = WINDOW.get();
    if h == 0 {
        return;
    }
    let mut r = Rect::default();
    GetClientRect(h, &mut r);
    if r.2 == 0 {
        return;
    }
    let items = ui(|u| u.arrange(dip(r.2), dip(r.3)));
    SYNC.set(true);
    for (i, (e, Rect(l, _, r, b))) in items.into_iter().enumerate() {
        if e == 0 {
            continue;
        }
        if r > 0 {
            let draft = ui(|u| {
                u.cards[i]
                    .get(4)
                    .replace("\r\n", "\n")
                    .replace('\n', "\r\n")
            });
            if edit_text(e) != draft {
                SendMessageW(e, 12, 0, wide(&draft).as_ptr() as H);
                SendMessageW(e, 0xb1, -1, -1);
            }
            MoveWindow(e, px(l + 32), px(b - 38), px(r - l - 80), px(35), 1);
            ShowWindow(e, 8);
        } else {
            ShowWindow(e, 0);
        }
    }
    SYNC.set(false);
    redraw();
}
#[no_mangle]
pub unsafe extern "C" fn update_matrix(data: *const u16) {
    if data.is_null() || WINDOW.get() == 0 {
        return;
    }
    let mut n = 0;
    while *data.add(n) != 0 {
        n += 1
    }
    let raw = String::from_utf16_lossy(std::slice::from_raw_parts(data, n));
    let focus = GetFocus();
    let (changed, refocus) = ui(|u| {
        let old: Vec<_> = u.cards.iter().map(|c| c.get(0).to_owned()).collect();
        u.sync(&raw);
        let mut changed = Vec::new();
        let mut refocus = None;
        for (i, &edit) in u.edit.iter().enumerate() {
            let owner = old.get(i).map(String::as_str);
            if owner != u.cards.get(i).map(|c| c.get(0)) {
                changed.push(edit);
                if edit == focus {
                    refocus = Some(u.cards.iter().position(|c| Some(c.get(0)) == owner)
                        .map_or(WINDOW.get(), |j| u.edit[j]));
                }
            }
        }
        if !changed.is_empty() {
            u.current = u.current.and_then(|i| old.get(i))
                .and_then(|owner| u.cards.iter().position(|c| c.get(0) == owner));
            u.selection = None;
            u.drag = None;
        }
        (changed, refocus)
    });
    // Even identical drafts can have different private undo histories.
    SYNC.set(true);
    for edit in changed {
        SendMessageW(edit, 12, 0, wide("").as_ptr() as H);
        SendMessageW(edit, 0xcd, 0, 0); // EM_EMPTYUNDOBUFFER
    }
    SYNC.set(false);
    layout();
    if let Some(target) = refocus {
        SetFocus(target);
    }
    UpdateWindow(WINDOW.get());
}
#[no_mangle]
pub unsafe extern "C" fn scroll_matrix(delta: i32) {
    scroll_by(0, delta);
    UpdateWindow(WINDOW.get());
}
#[link(name = "gdi32")]
extern "system" {
    fn SetViewportOrgEx(dc: H, x: i32, y: i32, prev: H) -> i32;

}
unsafe fn scroll_by(index: usize, delta: i32) {
    if let Some(Rect(l, t, r, b)) = ui(|u| {
        let c = u.cards.get_mut(index)?;
        c.scroll(delta);
        Some(c.area)
    }) {
        InvalidateRect(WINDOW.get(), &Rect(px(l), px(t + 50), px(r), px(b - 45)), 0);
    }
}
#[no_mangle]
pub unsafe extern "C" fn destroy_matrix() {
    if WINDOW.get() != 0 {
        DestroyWindow(WINDOW.get());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}
fn rgb(c: u32) -> u32 {
    c.swap_bytes() >> 8
}
const BG: u32 = 0x171b24;
const CARD: u32 = 0x202631;
const LINE: u32 = 0x394357;
const TXT: u32 = 0xedf2fb;
const DIM: u32 = 0xb1bfd6;
const BLUE: u32 = 0xa8c7ff;
unsafe fn fill(d: H, r: Rect, c: u32, radius: i32) {
    let b = CreateSolidBrush(rgb(c));
    if radius == 0 {
        FillRect(d, &r, b);
    } else {
        let old = SelectObject(d, b);
        RoundRect(d, r.0, r.1, r.2, r.3, radius, radius);
        SelectObject(d, old);
    }
    DeleteObject(b);
}
fn first_chat_button(width: i32, height: i32) -> Rect {
    let (x, y) = (width / 2, height / 2 + 24);
    Rect(x - 82, y, x + 82, y + 34)
}
impl Ui {
    unsafe fn draw(&mut self, d: H, r: Rect, dirty: Rect) {
        SelectObject(d, GetStockObject(8));
        SetBkMode(d, 1);
        let text = |x, y, w, s: &str, c, font: usize| {
            SelectObject(d, self.fonts[font]);
            SetTextColor(d, rgb(c));
            DrawTextW(
                d,
                wide(s).as_ptr(),
                -1,
                &mut Rect(x, y, x + w, y + 21),
                0x8824,
            );
        };
        fill(d, r, BG, 0);

        text(15, 12, 128, "Chats activos", TXT, 1);
        fill(d, Rect(133, 8, 253, 40), 0x293a5f, 10);
        text(
            144,
            13,
            108,
            "+ Añadir chat",
            if self.cards.len() < 6 { BLUE } else { DIM },
            0,
        );
        if self.can_start && self.cards.is_empty() {
            let button = first_chat_button(r.2, r.3);
            fill(d, button, 0x293a5f, 10);
            for (label, y, font, color) in [
                ("¿Qué quieres retomar?", button.1 - 38, 1, TXT),
                ("Añadir el primer chat", button.1 + 6, 0, BLUE),
            ] {
                SelectObject(d, self.fonts[font]);
                SetTextColor(d, rgb(color));
                DrawTextW(d, wide(label).as_ptr(), -1, &mut Rect(0, y, r.2, y + 22), 0x825);
            }
        }
        if self.undo {
            text(268, 13, 75, "Deshacer", BLUE, 0);
        }
        let reserved = if self.quota.is_empty() { 0 } else { 180 };
        if reserved > 0 {
            text(r.2 - 220, 13, 180, &self.quota, TXT, 2);
        }
        if r.2 > 396 + reserved {
            text(350, 13, r.2 - 396 - reserved, &self.notice, BLUE, 2);
        }
        text(r.2 - 36, 12, 28, "⋯", DIM, 1);
        for (i, c) in self.cards.iter_mut().enumerate() {
            let Rect(l, t, b, z) = c.area;
            if b == 0 || b <= dirty.0 || l >= dirty.2 || z <= dirty.1 || t >= dirty.3 {
                continue;
            }
            let border = if c.yes(8) {
                0x77afff
            } else if c.yes(9) {
                0xe7b668
            } else {
                LINE
            };
            fill(d, c.area, border, 16);
            fill(d, Rect(l + 1, t + 1, b - 1, z - 1), CARD, 15);
            text(l + 12, t + 4, b - l - 108, c.get(1), TXT, 1);
            text(
                l + 12,
                t + 25,
                b - l - 23,
                c.get(2),
                if c.yes(9) { 0xf4c281 } else { DIM },
                2,
            );
            text(b - 84, t + 6, 26, "⋯", DIM, 1);
            text(
                b - 55,
                t + 6,
                24,
                if self.zoom.is_some() { "↙" } else { "↗" },
                BLUE,
                1,
            );
            text(b - 27, t + 6, 24, "×", DIM, 1);
            for y in [t + 49, z - 45] {
                fill(d, Rect(l + 1, y, b - 1, y + 1), LINE, 0);
            }
            let height = c.bottom() - c.top();
            let width = b - l - 26;
            if height > 0 {
                let max = (c.history.height(d, width) - height).max(0);
                if c.prepend {
                    c.scroll = (c.scroll + max - c.max).clamp(0, max);
                    c.prepend = false;
                } else if c.follow {
                    c.scroll = max;
                } else {
                    c.scroll = c.scroll.min(max);
                }
                c.max = max;
                let sv = SaveDC(d);
                c.history.draw(d, l + 12, c.top(), width, height, c.scroll);
                RestoreDC(d, sv);
                if max > 0 {
                    let thumb = (height * height / (height + max)).max(16).min(height);
                    let sy =
                        c.top() + ((height - thumb) as i64 * c.scroll as i64 / max as i64) as i32;
                    fill(d, Rect(b - 8, sy, b - 4, sy + thumb), 0x56657d, 4);
                }
            }
            if c.scroll < c.max {
                text(b - 30, z - 66, 23, "↓", BLUE, 1);
            }
            let mut status = String::new();
            if c.yes(10) {
                status.push_str("↑ Más   ")
            }
            if !c.get(5).is_empty() {
                status.push_str("Nota   ")
            }
            if c.yes(11) {
                status.push_str("En cola · Recuperar   ")
            }
            if c.yes(12) {
                status.push_str("Revisar envío   ")
            }
            if !c.get(15).is_empty() {
                status.push_str(c.get(15));
                status.push_str("  ")
            }
            if !c.get(17).is_empty() {
                status.push_str(c.get(17));
                status.push_str("   ");
            }
            status.push_str(c.get(3));
            status.push(' ');
            status.push_str(c.get(14));
            text(
                l + 10,
                z - 66,
                b - l - 50,
                &status,
                if c.yes(6) { 0x70dabc } else { BLUE },
                2,
            );
            text(l + 9, z - 33, 20, "＋", BLUE, 1);
            fill(d, Rect(b - 40, z - 39, b - 7, z - 6), 0x293a5f, 12);
            text(
                b - 30,
                z - 34,
                23,
                if c.yes(12) {
                    "?"
                } else if c.yes(6) {
                    "+"
                } else {
                    "↑"
                },
                BLUE,
                1,
            );
            let _ = i;
        }
    }
}
unsafe fn submit(i: usize) {
    let Some((e, id, act)) = ui(|u| {
        u.cards.get(i).map(|c| {
            (
                u.edit[i],
                c.get(0).to_owned(),
                if c.yes(12) {
                    "resolve"
                } else if c.yes(6) {
                    "queue"
                } else {
                    "send"
                },
            )
        })
    }) else {
        return;
    };
    let text = edit_text(e);
    if ui(|u| u.cards.get(i).is_some_and(|c| c.get(0) == id)) {
        emit(act, i, &text);
    }
}
unsafe fn menu(i: usize) {
    let Some((id, desktop, more, busy, next, uncertain, files)) = ui(|u| {
        u.cards.get(i).map(|c| {
            (
                c.get(0).to_owned(),
                c.yes(13),
                c.yes(10),
                c.yes(6) || c.yes(7),
                c.yes(11),
                c.yes(12),
                c.get(15).to_owned(),
            )
        })
    }) else {
        return;
    };
    let (queued_mode,direct_mode,can_interrupt) = ui(|u| {
        let mode=u.cards[i].get(16);
        (mode=="desktopQueue",matches!(mode,"direct"|"directActive"),mode=="directActive")
    });
    let mut opts = Vec::<(&str, String, String)>::new();
    for (act, t, show) in [
        ("open", "Ver en Codex", true),
        ("more", "Cargar anteriores", more),
        ("rename", "Renombrar", true),
        ("note", "Nota privada", true),
        ("repo", "Repositorios", true),
        ("desktop", "Usar Codex con terminal", !queued_mode && !direct_mode),
        ("direct", if direct_mode {"Volver a la cola de Codex"} else {"Usar modo directo…"}, (queued_mode || direct_mode) && !busy && !uncertain && !next),
        ("interrupt","Detener turno directo…",can_interrupt),
        ("withdraw", "Retirar de la cola de Codex…", queued_mode && (busy || uncertain)),
        ("stop", if ui(|u| u.cards[i].yes(6)) { "Detener" } else { "Detener en Codex" }, busy && !queued_mode && !direct_mode),
        ("cancelNext", "Recuperar mensaje en cola", next),
        ("resolve", "Revisar envío", uncertain),
        ("attach", "Adjuntar archivo", true),
    ] {
        if show {
            opts.push((act, t.into(), String::new()));
        }
    }
    for (k, f) in files.split('|').filter(|s| !s.is_empty()).enumerate() {
        opts.push((
            "removeFile",
            format!("Quitar {}", f.replace('&', "&&")),
            k.to_string(),
        ));
    }
    let m = CreatePopupMenu();
    for (k, (act, t, _)) in opts.iter().enumerate() {
        AppendMenuW(
            m,
            if desktop && *act == "desktop" { 8 } else { 0 },
            k as H + 1,
            wide(t).as_ptr(),
        );
    }
    let mut p = [0; 2];
    GetCursorPos(&mut p);
    let choice = TrackPopupMenu(m, 0x102, p[0], p[1], 0, WINDOW.get(), 0);
    DestroyMenu(m);
    if let Some((act, _, value)) = opts.get((choice - 1) as usize) {
        if let Some(index) = ui(|u| u.cards.iter().position(|c| c.get(0) == id)) {
            emit(act, index, value)
        }
    }
}
unsafe fn edit_idx(e: H) -> Option<usize> {
    ui(|u| u.edit.iter().take(u.cards.len()).position(|v| *v == e))
}
unsafe extern "system" fn edit_proc(e: H, m: u32, a: H, b: H) -> H {
    if let Some(i) = edit_idx(e) {
        match m {
            0x100 if a == 27 => {
                ui(|u| u.zoom = None);
                layout();
                return 0;
            }
            0x100 if a == 13 && GetKeyState(16) >= 0 => {
                if b & (1 << 30) == 0 && GetKeyState(17) >= 0 {
                    submit(i);
                }
                return 0;
            }
            0x102 if a == 13 && GetKeyState(16) >= 0 => return 0,
            0x100 if GetKeyState(17) < 0 && a == 65 => {
                SendMessageW(e, 0xb1, 0, -1);
                return 0;
            }
            // Ctrl+V may arrive as WM_CHAR instead of WM_PASTE.
            0x302 | 0x102 if (m == 0x302 || a == 0x16)
                && (IsClipboardFormatAvailable(15) != 0 || IsClipboardFormatAvailable(8) != 0 || IsClipboardFormatAvailable(2) != 0) => {
                emit("paste", i, "");
                return 0;
            }
            0x20a => return SendMessageW(WINDOW.get(), m, a, b),
            7 if !SYNC.get() => {
                emit("read", i, "");
            }
            _ => {}
        }
    }
    CallWindowProcW(OLD.get(), e, m, a, b)
}
unsafe fn click(h: H, m: u32, x: i32, y: i32) {
    if y < 50 {
        let mut r = Rect::default();
        GetClientRect(h, &mut r);
        if (133..254).contains(&x) && ui(|u| u.cards.len() < 6) {
            emit("add", 0, "");
        } else if (264..345).contains(&x) && ui(|u| u.undo) {
            emit("undo", 0, "");
        } else if x > dip(r.2) - 46 {
            emit("diag", 0, "");
        }
        return;
    }
    if m == 0x201 && ui(|u| u.can_start && u.cards.is_empty()) {
        let mut client = Rect::default();
        GetClientRect(h, &mut client);
        let Rect(l, t, r, b) = first_chat_button(dip(client.2), dip(client.3));
        if (l..r).contains(&x) && (t..b).contains(&y) {
            emit("add", 0, "");
        }
        return;
    }
    let Some((i, Rect(l, t, r, z))) = ui(|u| u.hit(x, y).map(|i| (i, u.cards[i].area))) else {
        return;
    };
    if m == 0x204 {
        menu(i);
        return;
    }
    if y < t + 26 {
        if x >= r - 32 {
            emit("discard", i, "");
        } else if x >= r - 61 {
            ui(|u| {
                u.zoom = if u.zoom.is_some() {
                    None
                } else {
                    Some(u.cards[i].get(0).into())
                }
            });
            layout();
        } else if x >= r - 94 {
            menu(i);
        } else if m == 0x203 {
            emit("rename", i, "");
        } else {
            ui(|u| u.drag = Some(i));
            SetCapture(h);
        }
    } else if y < t + 50 {
        emit("repo", i, "");
    } else if y >= z - 45 {
        if x >= r - 44 {
            submit(i)
        } else if x < l + 32 {
            emit("attach", i, "")
        } else {
            SetFocus(ui(|u| u.edit[i]));
        }
    } else if y >= z - 67 {
        if x > r - 40 {
            ui(|u| {
                let c = &mut u.cards[i];
                c.scroll = c.max;
                c.follow = true;
            });
            redraw();
            return;
        }
        let act = ui(|u| {
            let c = &u.cards[i];
            if x < l + 55 && c.yes(10) {
                "more"
            } else if c.yes(12) {
                "resolve"
            } else if c.yes(11) {
                "cancelNext"
            } else if !c.get(5).is_empty() {
                "note"
            } else {
                "open"
            }
        });
        emit(act, i, "");
    } else {
        SetFocus(h);
        SetCapture(h);
        ui(|u| {
            u.current = Some(i);
            u.selection = Some(i);
            for c in &mut u.cards {
                c.history.clear();
            }
            let c = &mut u.cards[i];
            let (a, b) = c.local(x, y);
            c.history.begin(a, b);
        });
        emit("read", i, "");
        redraw();
    }
}
unsafe extern "system" fn proc(h: H, m: u32, a: H, b: H) -> H {
    let (x, y) = (dip(b as i16 as i32), dip((b >> 16) as i16 as i32));
    match m {
        2 => {
            WINDOW.set(0);
            emit("closed", 0, "");
        }
        16 => emit("closing", 0, ""),
        5 => layout(),
        0x24 => {
            let p = b as *mut i32;
            *p.add(6) = px(680);
            *p.add(7) = px(650);
        }
        0x133 => {
            return ui(|u| {
                SetBkColor(a, rgb(CARD));
                SetTextColor(a, rgb(TXT));
                u.brush
            })
        }
        0x111 if a >> 16 == 0x300 && !SYNC.get() => {
            if let Some(i) = edit_idx(b) {
                let value = edit_text(b);
                ui(|u| u.cards[i].fields[4] = value.clone());
                emit("draft", i, &value);
            }
        }
        0x201 | 0x203 | 0x204 => click(h, m, x, y),
        0x200 if a & 1 != 0 => {
            if ui(|u| {
                let Some(c) = u.selection.and_then(|i| u.cards.get_mut(i)) else {
                    return false;
                };
                let (a, b) = c.local(x, y);
                c.history.drag(a, b);
                true
            }) {
                redraw();
            }
        }
        0x202 => {
            let (drag, sel, dest) = ui(|u| (u.drag.take(), u.selection.take(), u.hit(x, y)));
            ReleaseCapture();
            if let (Some(i), Some(j)) = (drag, dest) {
                if i != j {
                    emit("move", i, &j.to_string());
                }
            }
            if let Some(i) = sel {
                let link = ui(|u| {
                    let c = u.cards.get(i)?;
                    let (a, b) = c.local(x, y);
                    if c.history.selected().is_empty() {
                        c.history.hit(a, b)
                    } else {
                        None
                    }
                });
                if let Some(url) = link {
                    emit("link", i, &url);
                }
            }
        }
        0x215 => ui(|u| {
            u.drag = None;
            u.selection = None;
        }),
        0x20a => {
            let mut p = [b as i16 as i32, (b >> 16) as i16 as i32];
            ScreenToClient(h, &mut p);
            if let Some(i) = ui(|u| u.hit(dip(p[0]), dip(p[1]))) {
                scroll_by(i, -((a >> 16) as i16 as i32));
            }
        }
        0x100 if a == 27 => {
            ui(|u| u.zoom = None);
            layout();
        }
        0x100 if GetKeyState(17) < 0 => {
            let s = ui(|u| {
                let i = u.current?;
                let c = u.cards.get_mut(i)?;
                if a == 65 {
                    c.history.select_all();
                }
                if a == 67 {
                    Some((i, c.history.selected()))
                } else {
                    None
                }
            });
            if let Some((i, t)) = s.filter(|(_, s)| !s.is_empty()) {
                emit("copy", i, &t)
            }
            redraw();
        }
        0x233 => {
            let mut p = [0; 2];
            DragQueryPoint(a, &mut p);
            let mut paths = Vec::new();
            let count = DragQueryFileW(a, u32::MAX, std::ptr::null_mut(), 0);
            for k in 0..count {
                let len = DragQueryFileW(a, k, std::ptr::null_mut(), 0);
                if !(1..32768).contains(&len) {
                    break;
                }
                let mut buf = vec![0; len as usize + 1];
                if DragQueryFileW(a, k, buf.as_mut_ptr(), len + 1) != len {
                    break;
                }
                let Ok(path) = String::from_utf16(&buf[..len as usize]) else {
                    break;
                };
                if path.contains(['\0', '\n', '\r']) {
                    break;
                }
                paths.push(path);
            }
            DragFinish(a);
            if paths.len() == count as usize {
                if let Some(i) = ui(|u| u.hit(dip(p[0]), dip(p[1]))) {
                    emit("drop", i, &paths.join("\n"));
                }
            }
        }

        15 | 0x317 | 0x318 => {
            let mut damage = Rect::default();
            let partial = m == 15 && GetUpdateRect(h, &mut damage, 0) != 0;
            let mut ps = [0usize; 16];
            let dc = if m == 15 {
                BeginPaint(h, ps.as_mut_ptr())
            } else {
                a
            };
            let mut r = Rect::default();
            GetClientRect(h, &mut r);
            let d = CreateCompatibleDC(dc);
            if !partial {
                damage = r;
            }
            if m == 15 {}
            let Rect(x0, y0, x1, y1) = damage;
            let (w, ht) = ((x1 - x0).max(1), (y1 - y0).max(1));
            let bmp = CreateCompatibleBitmap(dc, w, ht);
            let old = SelectObject(d, bmp);
            let saved = SaveDC(d);
            SetMapMode(d, 8);
            SetWindowExtEx(d, 96, 96, 0);
            SetViewportExtEx(d, dpi(), dpi(), 0);
            SetViewportOrgEx(d, -x0, -y0, 0);
            ui(|u| {
                u.draw(
                    d,
                    Rect(0, 0, dip(r.2), dip(r.3)),
                    Rect(dip(x0), dip(y0), dip(x1), dip(y1)),
                )
            });
            RestoreDC(d, saved);
            BitBlt(dc, x0, y0, w, ht, d, 0, 0, 0xcc0020);
            SelectObject(d, old);
            DeleteObject(bmp);
            DeleteDC(d);
            if m == 15 {
                EndPaint(h, ps.as_mut_ptr());
            }
        }
        _ => return DefWindowProcW(h, m, a, b),
    }
    0
}
#[no_mangle]
pub unsafe extern "C" fn create_matrix(cb: Callback, mode: i32) -> H {
    HOST.set(Some(cb));
    let bench = mode == 1;
    ui(|u| u.bench = bench);
    let inst = GetModuleHandleW(0);
    let name = wide("MatrixNextNative");
    // Window classes belong to the process, even when each window has its own UI thread.
    static REGISTER: std::sync::Once = std::sync::Once::new();
    REGISTER.call_once(|| {
        assert_ne!(
            RegisterClassW(&Class(
                11,
                proc,
                0,
                0,
                inst,
                0,
                LoadCursorW(0, 32512),
                0,
                0,
                name.as_ptr()
            )),
            0
        );
    });
    let pos = if bench { -8500 } else { 70 };
    let h = CreateWindowExW(
        if bench { 0x08000080 } else { 0 },
        name.as_ptr(),
        wide("CodexKeep · Rust con motor 1.2").as_ptr(),
        0x02cf0000,
        pos,
        pos,
        px(1100),
        px(710),
        0,
        0,
        inst,
        0,
    );
    WINDOW.set(h);
    DragAcceptFiles(h, 1);
    assert_ne!(h, 0);
    let fonts = [
        (14, 400, "Segoe UI"),
        (15, 600, "Segoe UI"),
        (13, 400, "Segoe UI"),
        (14, 400, "Consolas"),
    ]
    .map(|(s, w, n)| CreateFontW(-s, 0, 0, 0, w, 0, 0, 0, 1, 0, 0, 5, 0, wide(n).as_ptr()));
    UI.with(|u| {
        let mut ui = u.borrow_mut();
        ui.fonts = fonts;
        ui.brush = CreateSolidBrush(rgb(CARD));
    });
    for i in 0..6 {
        let e = CreateWindowExW(
            0,
            wide("EDIT").as_ptr(),
            wide("").as_ptr(),
            0x40011044,
            0,
            0,
            0,
            0,
            h,
            100 + i as H,
            inst,
            0,
        );
        assert_ne!(e, 0);
        SendMessageW(
            e,
            0x30,
            CreateFontW(
                -px(14),
                0,
                0,
                0,
                400,
                0,
                0,
                0,
                1,
                0,
                0,
                5,
                0,
                wide("Segoe UI").as_ptr(),
            ),
            0,
        );
        SendMessageW(e, 0xc5, 1000000, 0);
        OLD.set(SetWindowLongPtrW(e, -4, edit_proc as *const () as H));
        SendMessageW(e, 0x1501, 1, wide("Escribir en este chat…").as_ptr() as H);
        UI.with(|u| u.borrow_mut().edit[i] = e);
    }
    layout();
    ShowWindow(h, if bench { 4 } else { 5 });
    if bench && IsWindowVisible(h) == 0 {
        ShowWindow(h, 4);
    }
    assert_ne!(IsWindowVisible(h), 0);
    UpdateWindow(h);
    h
}
fn dpi() -> i32 {
    static DPI: std::sync::OnceLock<i32> = std::sync::OnceLock::new();
    *DPI.get_or_init(|| unsafe { GetDpiForSystem() })
}
fn px(v: i32) -> i32 {
    (v * dpi() + 48) / 96
}
fn dip(v: i32) -> i32 {
    (v * 96 + dpi() / 2) / dpi()
}
#[no_mangle]
pub extern "C" fn inspect_matrix(i: usize, f: i32) -> i32 {
    ui(|u| {
        let Some(c) = u.cards.get(i) else { return -1 };
        match f {
            0 => px(c.area.0),
            1 => px(c.area.1),
            2 => px(c.area.2),
            3 => px(c.area.3),
            4 => c.scroll,
            5 => c.max,
            6 => dpi(),
            7 => c.messages.len() as i32,
            9 => i32::from(!u.quota.is_empty()),
            10 => i32::from(!c.get(17).is_empty()),
            8 => c.messages.iter().filter(|(user, _)| *user).count() as i32,
            _ => -1,
        }
    })
}
#[link(name = "user32")]
extern "system" {
    fn GetUpdateRect(h: H, r: &mut Rect, e: i32) -> i32;
}



#[test]
fn refresh_without_layout_keeps_pane_areas() {
    let mut state = Ui::default();
    state.sync("\nC\ta\nC\tb\n");
    state.arrange(1200, 800);
    let first = state.cards[0].area;
    let second = state.cards[1].area;
    assert!(first.2 > first.0 && second.0 > first.0);
    // A minimized window can receive several updates before the next arrange.
    for _ in 0..2 {
        state.sync("\nC\tb\nA\tupdated\nC\ta\n");
        assert_eq!(state.hit(first.0, first.1), Some(1));
        assert_eq!(state.hit(second.2 - 1, second.3 - 1), Some(0));
    }
}
