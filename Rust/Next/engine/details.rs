//! Modeless Win32 dialogs keep profile updates flowing through the main pump.
use crate::{desk::Detail, native::win::*, GetDlgItem, SetWindowTextW};
const TEXT: i32 = 1001;
const ERROR: i32 = 1002;
const SAVE: H = 1;
const CANCEL: H = 2;
const DECISION: u32 = 0x8000 + 72;
const WM_COMMAND: u32 = 0x111;
const WM_CLOSE: u32 = 0x10;
const EM_SETSEL: u32 = 0xb1;
const EM_SETLIMITTEXT: u32 = 0xc5;
const WM_GETTEXTLENGTH: u32 = 14;
const WM_GETTEXT: u32 = 13;
#[link(name = "user32")]
extern "system" {
    fn CreateDialogParamW(
        module: H,
        resource: H,
        owner: H,
        proc: unsafe extern "system" fn(H, u32, H, H) -> H,
        param: H,
    ) -> H;
    fn IsDialogMessageW(h: H, msg: &mut Msg) -> i32;
    fn EnableWindow(h: H, enabled: i32) -> i32;
    fn DestroyWindow(h: H) -> i32;
    fn PostMessageW(h: H, msg: u32, w: H, l: H) -> i32;
}
unsafe extern "system" fn dialog(h: H, msg: u32, w: H, _: H) -> H {
    let button = match msg {
        WM_COMMAND if w == SAVE || w == CANCEL => w,
        WM_CLOSE => CANCEL,
        _ => return 0,
    };
    PostMessageW(h, DECISION, button, 0);
    1
}
unsafe fn set_text(h: H, text: &str) -> bool {
    let data: Vec<_> = text.encode_utf16().chain([0]).collect();
    SetWindowTextW(h, data.as_ptr()) != 0
}
pub struct Editor {
    handle: H,
    owner: H,
    pub slot: usize,
    pub field: Detail,
}
impl Editor {
    unsafe fn create(owner: H, slot: usize, field: Detail, current: &str) -> Option<Self> {
        let resource = match field {
            Detail::Alias => 201,
            Detail::Note => 202,
        };
        let h = CreateDialogParamW(GetModuleHandleW(0), resource, owner, dialog, 0);
        if h == 0 {
            return None;
        }
        let editor = Self {
            handle: h,
            owner,
            slot,
            field,
        };
        let edit = GetDlgItem(h, TEXT);
        if edit == 0 {
            return None;
        }
        // Validate the complete input on save, including pasted Unicode titles.
        SendMessageW(edit, EM_SETLIMITTEXT, 0, 0);
        if !set_text(edit, current) {
            return None;
        }
        if field == Detail::Alias {
            SendMessageW(edit, EM_SETSEL, 0, -1);
        }
        Some(editor)
    }
    pub unsafe fn open(
        owner: H,
        slot: usize,
        field: Detail,
        current: &str,
        title: &str,
    ) -> Option<Self> {
        let editor = Self::create(owner, slot, field, current)?;
        let label = match field {
            Detail::Alias => "Título local",
            Detail::Note => "Nota privada",
        };
        set_text(editor.handle, &format!("{label} · {title}"));
        EnableWindow(owner, 0);
        ShowWindow(editor.handle, 5);
        SetFocus(GetDlgItem(editor.handle, TEXT));
        Some(editor)
    }
    pub unsafe fn handle(
        &self,
        msg: &mut Msg,
        save: impl FnOnce(&str) -> crate::reader::Result<()>,
    ) -> Outcome {
        if msg.0 == self.handle && msg.1 == DECISION {
            if msg.2 == SAVE {
                let edit = GetDlgItem(self.handle, TEXT);
                if edit == 0 {
                    return Outcome::Handled;
                }
                let len = SendMessageW(edit, WM_GETTEXTLENGTH, 0, 0);
                let mut buffer = vec![0u16; len as usize + 1];
                let n = SendMessageW(
                    edit,
                    WM_GETTEXT,
                    buffer.len() as H,
                    buffer.as_mut_ptr() as H,
                );
                let result = if n != len || n < 0 {
                    Err("No se pudo leer el texto.")
                } else {
                    String::from_utf16(&buffer[..n as usize])
                        .map_err(|_| "Texto no válido")
                        .and_then(|v| save(&v))
                };
                if let Err(e) = result {
                    set_text(GetDlgItem(self.handle, ERROR), e);
                    return Outcome::Handled;
                }
            }
            return Outcome::Close;
        }
        if IsDialogMessageW(self.handle, msg) != 0 {
            Outcome::Handled
        } else {
            Outcome::Pass
        }
    }
}
impl Drop for Editor {
    fn drop(&mut self) {
        unsafe {
            if self.owner != 0 {
                EnableWindow(self.owner, 1);
            }
            DestroyWindow(self.handle);
        }
    }
}
#[derive(Debug, PartialEq)]
pub enum Outcome {
    Pass,
    Handled,
    Close,
}
#[cfg(test)]
mod tests {
    use super::*;
    use crate::desk::Desk;
    use std::fs;
    #[link(name = "user32")]
    extern "system" {
        fn PeekMessageW(msg: &mut Msg, h: H, first: u32, last: u32, remove: u32) -> i32;
    }
    unsafe fn click(editor: &Editor, button: H) -> Msg {
        const BM_CLICK: u32 = 0xf5;
        let control = GetDlgItem(editor.handle, button as i32);
        assert_ne!(control, 0);
        SendMessageW(control, BM_CLICK, 0, 0);
        let mut msg = Msg::default();
        assert_ne!(
            PeekMessageW(&mut msg, editor.handle, DECISION, DECISION, 1),
            0
        );
        assert_eq!(msg.2, button);
        msg
    }

    #[test]
    fn failed_save_preserves_the_edit_until_cancel() {
        unsafe {
            let editor = Editor::create(0, 0, Detail::Note, "Texto privado").unwrap();
            let mut msg = click(&editor, SAVE);
            let result = editor.handle(&mut msg, |_| Err("Error de prueba"));
            assert_eq!(result, Outcome::Handled);
            let edit = GetDlgItem(editor.handle, TEXT);
            assert_eq!(SendMessageW(edit, WM_GETTEXTLENGTH, 0, 0), 13);
            let mut msg = click(&editor, CANCEL);
            assert_eq!(
                editor.handle(&mut msg, |_| panic!("unexpected save")),
                Outcome::Close
            );
        }
    }

    #[test]
    fn native_save_buttons_persist_private_details_after_restart() {
        let root = std::env::temp_dir().join(format!("CodexKeep-editors-{}", std::process::id()));
        fs::create_dir(&root).unwrap();
        let profile = serde_json::json!([{"userId":"test","chatgptAccountId":"workspace","threads":["aaaaaaaa-aaaa-aaaa-aaaa-aaaaaaaaaaaa"]}]);
        let (_, mut desk) = Desk::load(&root, Some(profile)).unwrap();
        desk.observe(0, Some(Default::default()));
        let cases = [
            (Detail::Alias, "Diseño 🧩"),
            (Detail::Note, "Primera línea\r\nSegunda línea"),
        ];
        for (field, value) in cases {
            unsafe {
                let editor = Editor::create(0, 0, field, "").unwrap();
                assert!(set_text(GetDlgItem(editor.handle, TEXT), value));
                let mut msg = click(&editor, SAVE);
                assert_eq!(
                    editor.handle(&mut msg, |text| desk.set_detail(
                        editor.slot,
                        editor.field,
                        text
                    )),
                    Outcome::Close
                );
            }
        }
        drop(desk);
        let (_, mut reopened) = Desk::load(&root, None).unwrap();
        reopened.observe(0, Some(Default::default()));
        for (field, value) in cases {
            assert_eq!(reopened.detail(0, field), Some(value));
        }
        drop(reopened);
        for name in ["workspace.dpapi", "workspace.lock"] {
            fs::remove_file(root.join(name)).unwrap();
        }
        fs::remove_dir(root).unwrap();
    }
}
