//! Modeless, one-shot consent. Only a click on the specific Allow control may
//! authorize the request. The worker still rechecks the request and identity.
use crate::{native::win::*, GetDlgItem, SetWindowTextW};
use std::{
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

const RESOURCE: H = 204;
const BODY: i32 = 1001;
const DENY: i32 = 2;
const ALLOW: i32 = 1006;
const TIMER: usize = 76;
const DECISION: u32 = 0x8000 + 76;
const GWLP_USERDATA: i32 = -21;
const WM_COMMAND: u32 = 0x111;
const WM_CLOSE: u32 = 0x10;
const WM_TIMER: u32 = 0x113;

#[link(name = "user32")]
extern "system" {
    fn CreateDialogParamW(
        module: H,
        resource: H,
        owner: H,
        proc: unsafe extern "system" fn(H, u32, H, H) -> H,
        param: H,
    ) -> H;
    fn IsDialogMessageW(hwnd: H, msg: &mut Msg) -> i32;
    fn IsChild(parent: H, child: H) -> i32;
    fn DestroyWindow(hwnd: H) -> i32;
    fn PostMessageW(hwnd: H, msg: u32, w: H, l: H) -> i32;
    fn GetWindowLongPtrW(hwnd: H, index: i32) -> H;
    fn SetWindowLongPtrW(hwnd: H, index: i32, value: H) -> H;
    fn SetTimer(hwnd: H, id: usize, ms: u32, callback: H) -> usize;
    fn KillTimer(hwnd: H, id: usize) -> i32;
}

unsafe extern "system" fn dialog(hwnd: H, msg: u32, w: H, l: H) -> H {
    let decision = match msg {
        WM_COMMAND if w == ALLOW as H && l != 0 && l == GetDlgItem(hwnd, ALLOW) => ALLOW,
        WM_COMMAND if w == DENY as H || w == 1 => DENY,
        WM_CLOSE => DENY,
        _ => return 0,
    };
    // Store on this HWND, not the queued message. A late wake-up cannot
    // authorize a new dialog that happens to reuse the same window handle.
    if GetWindowLongPtrW(hwnd, GWLP_USERDATA) == 0 {
        SetWindowLongPtrW(hwnd, GWLP_USERDATA, decision as H);
        PostMessageW(hwnd, DECISION, 0, 0);
    }
    1
}

pub struct Approval {
    handle: H,
    reply: Option<Sender<bool>>,
    deadline: Instant,
}
impl Approval {
    unsafe fn create(
        hwnd: H,
        title: &str,
        body: &str,
        reply: Sender<bool>,
        deadline: Instant,
    ) -> Option<Self> {
        let now = Instant::now();
        if deadline <= now
            || title.trim().is_empty()
            || body.trim().is_empty()
            || title.contains('\0')
            || body.contains('\0')
        {
            let _ = reply.send(false);
            return None;
        }
        let h = CreateDialogParamW(GetModuleHandleW(0), RESOURCE, hwnd, dialog, 0);
        if h == 0 {
            let _ = reply.send(false);
            return None;
        }
        let prompt = Self {
            handle: h,
            reply: Some(reply),
            deadline: deadline.min(now + Duration::from_secs(60)),
        };
        let edit = GetDlgItem(h, BODY);
        if edit == 0 || GetDlgItem(h, DENY) == 0 || GetDlgItem(h, ALLOW) == 0 {
            return None;
        }
        // Include the full context inside the scrollable control as well.
        let caption: Vec<_> = title.encode_utf16().chain([0]).collect();
        let contents: Vec<_> = format!("{title}\r\n\r\n{body}")
            .encode_utf16()
            .chain([0])
            .collect();
        SendMessageW(edit, 0xc5, 0, 0);
        if SetWindowTextW(h, caption.as_ptr()) == 0
            || SetWindowTextW(edit, contents.as_ptr()) == 0
            || SendMessageW(edit, 14, 0, 0) != contents.len() as H - 1
        {
            return None;
        }
        let ms = prompt
            .deadline
            .saturating_duration_since(Instant::now())
            .as_millis();
        if ms == 0 || SetTimer(h, TIMER, ms as u32, 0) == 0 {
            return None;
        }
        Some(prompt)
    }

    pub unsafe fn open(
        hwnd: H,
        title: &str,
        body: &str,
        reply: Sender<bool>,
        deadline: Instant,
    ) -> Option<Self> {
        let prompt = Self::create(hwnd, title, body, reply, deadline)?;
        ShowWindow(prompt.handle, 5);
        SetFocus(GetDlgItem(prompt.handle, DENY));
        Some(prompt)
    }

    fn decide(&mut self, yes: bool) {
        if let Some(reply) = self.reply.take() {
            let _ = reply.send(yes && Instant::now() < self.deadline);
        }
    }

    pub fn finished(&self) -> bool {
        self.reply.is_none() || Instant::now() >= self.deadline
    }

    pub unsafe fn handle(&mut self, msg: &mut Msg) -> bool {
        let h = self.handle;
        let belongs = msg.0 == h || IsChild(h, msg.0) != 0;
        if self.finished() {
            self.decide(false);
            return belongs;
        }
        if !belongs {
            return false;
        }
        // A focused pushbutton becomes the temporary default in a dialog.
        // Catch Return before IsDialogMessageW can turn it into BN_CLICKED.
        if matches!(msg.1, 0x100 | 0x102 | 0x104 | 0x106) && matches!(msg.2, 13 | 27)
            || msg.1 == WM_CLOSE
            || (msg.1 == WM_TIMER && msg.2 == TIMER as H)
        {
            self.decide(false);
        } else if msg.0 == h && msg.1 == DECISION {
            let choice = GetWindowLongPtrW(h, GWLP_USERDATA);
            if choice != 0 {
                self.decide(choice == ALLOW as H)
            }
        } else if IsDialogMessageW(h, msg) == 0 {
            TranslateMessage(msg);
            DispatchMessageW(msg);
        }
        true
    }
}
impl Drop for Approval {
    fn drop(&mut self) {
        self.decide(false);
        unsafe {
            KillTimer(self.handle, TIMER);
            DestroyWindow(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{channel, Receiver};

    unsafe fn fixture() -> (Approval, Receiver<bool>) {
        let (tx, rx) = channel();
        let body = "Comando de prueba\r\n".to_string() + &"abc Ñ 🧩 ".repeat(100);
        let dialog = Approval::create(
            0,
            "Prueba",
            &body,
            tx,
            Instant::now() + Duration::from_secs(120),
        )
        .unwrap();
        assert_eq!(IsWindowVisible(dialog.handle), 0);
        assert!(dialog.deadline <= Instant::now() + Duration::from_secs(60));
        (dialog, rx)
    }

    #[test]
    fn return_on_allow_and_expired_or_dropped_prompts_refuse() {
        unsafe {
            for mode in 0..3 {
                let (mut dialog, rx) = fixture();
                let mut msg = Msg::default();
                msg.0 = GetDlgItem(dialog.handle, ALLOW);
                msg.1 = 0x100;
                msg.2 = 13;
                if mode == 0 {
                    assert!(dialog.handle(&mut msg));
                    assert!(dialog.finished());
                } else if mode == 1 {
                    dialog.deadline = Instant::now();
                    assert!(dialog.finished());
                }
                drop(dialog);
                assert!(!rx.try_recv().unwrap());
                assert!(rx.try_recv().is_err());
            }
        }
    }

    #[test]
    fn hidden_dialog_consumes_only_its_own_click_once() {
        unsafe {
            let (mut dialog, rx) = fixture();
            let mut msg = Msg::default();
            assert!(!dialog.handle(&mut msg));
            let h = dialog.handle;
            SendMessageW(GetDlgItem(h, ALLOW), 0xf5, 0, 0);
            assert_ne!(PeekMessageW(&mut msg, h, DECISION, DECISION, 1), 0);
            assert!(dialog.handle(&mut msg));
            assert!(rx.try_recv().unwrap());
            assert!(dialog.finished());
            drop(dialog);
            assert!(rx.try_recv().is_err());
        }
    }
}
