#![allow(non_snake_case)]
pub type H = isize;
#[repr(C)]
#[derive(Default, Clone, Copy)]
pub struct Rect(pub i32, pub i32, pub i32, pub i32);
#[repr(C)]
#[derive(Default)]
pub struct Msg(
    pub H,
    pub u32,
    pub H,
    pub H,
    pub u32,
    pub i32,
    pub i32,
    pub u32,
);
#[repr(C)]
pub struct Class(
    pub u32,
    pub unsafe extern "system" fn(H, u32, H, H) -> H,
    pub i32,
    pub i32,
    pub H,
    pub H,
    pub H,
    pub H,
    pub H,
    pub *const u16,
);
#[link(name = "user32")]
extern "system" {
    pub fn RegisterClassW(c: &Class) -> u16;
    pub fn LoadCursorW(h: H, id: H) -> H;
    pub fn CreateWindowExW(
        ex: u32,
        c: *const u16,
        n: *const u16,
        s: u32,
        x: i32,
        y: i32,
        w: i32,
        h: i32,
        p: H,
        m: H,
        i: H,
        a: H,
    ) -> H;
    pub fn DefWindowProcW(h: H, m: u32, a: H, b: H) -> H;
    pub fn ShowWindow(h: H, i: i32) -> i32;
    pub fn GetClientRect(h: H, r: &mut Rect) -> i32;
    pub fn MoveWindow(h: H, x: i32, y: i32, w: i32, l: i32, b: i32) -> i32;
    pub fn PeekMessageW(m: &mut Msg, h: H, f: u32, t: u32, r: u32) -> i32;
    pub fn GetMessageW(m: &mut Msg, h: H, f: u32, t: u32) -> i32;
    pub fn TranslateMessage(m: &Msg) -> i32;
    pub fn DispatchMessageW(m: &Msg) -> H;
    pub fn SendMessageW(h: H, m: u32, a: H, b: H) -> H;
    pub fn InvalidateRect(h: H, r: *const Rect, e: i32) -> i32;
    pub fn UpdateWindow(h: H) -> i32;
    pub fn BeginPaint(h: H, s: *mut usize) -> H;
    pub fn EndPaint(h: H, s: *mut usize) -> i32;
    pub fn DrawTextW(d: H, t: *const u16, l: i32, r: &mut Rect, f: u32) -> i32;
    pub fn FillRect(d: H, r: &Rect, b: H) -> i32;
    pub fn ScreenToClient(h: H, p: &mut [i32; 2]) -> i32;
    pub fn SetFocus(h: H) -> H;
    pub fn PostQuitMessage(c: i32);
    pub fn SetProcessDPIAware() -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    pub fn CreateSolidBrush(c: u32) -> H;
    pub fn CreateFontW(
        size: i32,
        w: i32,
        e: i32,
        o: i32,
        weight: i32,
        i: u32,
        u: u32,
        s: u32,
        c: u32,
        a: u32,
        b: u32,
        q: u32,
        p: u32,
        n: *const u16,
    ) -> H;
    pub fn SelectObject(d: H, h: H) -> H;
    pub fn DeleteObject(h: H) -> i32;
    pub fn SetTextColor(d: H, c: u32) -> u32;
    pub fn SetBkColor(d: H, c: u32) -> u32;
    pub fn SetBkMode(d: H, m: i32) -> i32;
    pub fn GetStockObject(i: i32) -> H;
    pub fn RoundRect(d: H, x: i32, y: i32, r: i32, b: i32, a: i32, f: i32) -> i32;
    pub fn CreateCompatibleDC(h: H) -> H;
    pub fn CreateCompatibleBitmap(h: H, w: i32, l: i32) -> H;
    pub fn BitBlt(d: H, x: i32, y: i32, w: i32, h: i32, s: H, a: i32, b: i32, c: u32) -> i32;
    pub fn DeleteDC(h: H) -> i32;
    pub fn SaveDC(d: H) -> i32;
    pub fn RestoreDC(d: H, i: i32) -> i32;
    pub fn IntersectClipRect(d: H, x: i32, y: i32, r: i32, b: i32) -> i32;
}
#[link(name = "kernel32")]
extern "system" {
    pub fn GetModuleHandleW(n: H) -> H;
    pub fn K32GetProcessMemoryInfo(p: H, info: *mut usize, n: u32) -> i32;
    pub fn GetProcessTimes(p: H, c: &mut u64, e: &mut u64, k: &mut u64, u: &mut u64) -> i32;
}
#[link(name = "user32")]
extern "system" {
    pub fn GetDpiForSystem() -> i32;
    pub fn IsWindowVisible(h: H) -> i32;
}
#[link(name = "gdi32")]
extern "system" {
    pub fn SetMapMode(d: H, m: i32) -> i32;
    pub fn SetWindowExtEx(d: H, x: i32, y: i32, p: H) -> i32;
    pub fn SetViewportExtEx(d: H, x: i32, y: i32, p: H) -> i32;
}
