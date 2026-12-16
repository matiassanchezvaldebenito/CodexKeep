//! Explicit history actions. No shell command line or clipboard reads.
use crate::{native::win::H, reader::Result};
use std::ptr::null;

const COPY_ERROR: &str = "No se pudo copiar la selección.";
const LINK_ERROR: &str = "No se pudo abrir el enlace.";

#[link(name = "kernel32")]
extern "system" {
    fn GlobalAlloc(flags: u32, bytes: usize) -> H;
    fn GlobalLock(memory: H) -> *mut u16;
    fn GlobalUnlock(memory: H) -> i32;
    fn GlobalFree(memory: H) -> H;
}
#[link(name = "user32")]
extern "system" {
    fn OpenClipboard(hwnd: H) -> i32;
    fn EmptyClipboard() -> i32;
    fn SetClipboardData(format: u32, memory: H) -> H;
    fn CloseClipboard() -> i32;
    fn MessageBoxW(hwnd: H, text: *const u16, title: *const u16, flags: u32) -> i32;
}
#[link(name = "shell32")]
extern "system" {
    fn ShellExecuteW(
        hwnd: H,
        operation: *const u16,
        file: *const u16,
        params: *const u16,
        dir: *const u16,
        show: i32,
    ) -> H;
}

struct Memory(H);
impl Drop for Memory {
    fn drop(&mut self) {
        unsafe {
            GlobalFree(self.0);
        }
    }
}
struct Clipboard;
impl Drop for Clipboard {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}

fn unicode_text(text: &str) -> Result<Vec<u16>> {
    if text.is_empty() || text.contains('\0') {
        return Err(COPY_ERROR);
    }
    let mut out = Vec::with_capacity(text.len() + 1);
    let mut cr = false;
    for unit in text.encode_utf16() {
        if cr && unit != 10 {
            out.push(10);
        }
        if unit == 10 && !cr {
            out.push(13);
        }
        out.push(unit);
        cr = unit == 13;
    }
    if cr {
        out.push(10);
    }
    out.push(0);
    Ok(out)
}

pub unsafe fn copy(hwnd: H, text: &str) -> Result<()> {
    const GMEM_MOVEABLE: u32 = 2;
    const CF_UNICODETEXT: u32 = 13;
    if hwnd == 0 {
        return Err(COPY_ERROR);
    }
    // Finish conversion and allocation before replacing the previous clipboard.
    let data = unicode_text(text)?;
    let handle = GlobalAlloc(GMEM_MOVEABLE, std::mem::size_of_val(data.as_slice()));
    if handle == 0 {
        return Err(COPY_ERROR);
    }
    let memory = Memory(handle);
    let target = GlobalLock(handle);
    if target.is_null() {
        return Err(COPY_ERROR);
    }
    std::ptr::copy_nonoverlapping(data.as_ptr(), target, data.len());
    GlobalUnlock(handle);
    if OpenClipboard(hwnd) == 0 {
        return Err(COPY_ERROR);
    }
    let _clipboard = Clipboard;
    if EmptyClipboard() == 0 || SetClipboardData(CF_UNICODETEXT, handle) == 0 {
        return Err(COPY_ERROR);
    }
    std::mem::forget(memory); // Windows owns the handle after SetClipboardData.
    Ok(())
}

/// Display the exact destination passed to ShellExecuteW. No is the default.
pub unsafe fn link(hwnd: H, url: &str) -> Result<()> {
    if !crate::native::history::web(url) {
        return Err("No se admite este formato de enlace.");
    }
    const MB_YESNO: u32 = 4;
    const MB_ICONQUESTION: u32 = 0x20;
    const MB_DEFBUTTON2: u32 = 0x100;
    const IDYES: i32 = 6;
    let wide = |s: &str| s.encode_utf16().chain([0]).collect::<Vec<_>>();
    let destination = wide(url);
    let answer = MessageBoxW(
        hwnd,
        destination.as_ptr(),
        wide("¿Abrir en el navegador?").as_ptr(),
        MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2,
    );
    if answer == 0 {
        return Err(LINK_ERROR);
    }
    if answer == IDYES
        && ShellExecuteW(
            hwnd,
            wide("open").as_ptr(),
            destination.as_ptr(),
            null(),
            null(),
            1,
        ) <= 32
    {
        return Err(LINK_ERROR);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn unicode_clipboard_text_preserves_selection_and_terminates_once() {
        let units = unicode_text("Ñ 🧩\na\r\nb\rc\r").unwrap();
        assert_eq!(
            String::from_utf16(&units).unwrap(),
            "Ñ 🧩\r\na\r\nb\r\nc\r\n\0"
        );
        assert!(unicode_text("texto\0oculto").is_err());
        assert!(unicode_text("").is_err());
    }

    #[test]
    fn accepts_unambiguous_web_destinations() {
        for url in [
            "https://example.org",
            "HTTP://localhost:8080/a%20b?x=42&y=2#here",
            "https://127.0.0.1:443/",
            "http://[::1]/",
            "https://[2001:db8::1]:8443/a",
            "https://xn--bcher-kva.example/%C3%B1",
        ] {
            assert!(crate::native::history::web(url), "{url}");
        }
    }

    #[test]
    fn rejects_credentials_and_ambiguous_destinations() {
        for url in [
            "file:///C:/demo",
            "javascript:alert(1)",
            "codex://threads/id",
            "https:///x",
            "https://?x",
            "https://user:password@example.org",
            "https://@example.org",
            "https://x%40a",
            "https://x\\@a",
            "https://x:65536",
            "https://x:+2",
            "http://[::1]x",
            "http://[::1]@host",
            "https://x..test",
            "https://.test",
            "https://127.1",
            "https://0127.0.0.1",
            "https://0x7f000001",
            "https://x/a b",
            "https://x/\0",
            "https://x/\n",
            "https://x/\u{202e}abc",
            "https://x/\u{200b}",
            "https://x/\"x",
            "https://x/%0d",
            "https://x/%zz",
        ] {
            assert!(!crate::native::history::web(url), "{url}");
        }
    }
}
