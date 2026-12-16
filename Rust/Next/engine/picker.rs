//! Modeless picker. The caller starts the initial query and owns the worker.
use crate::{catalog::Chat, native::win::*, GetDlgItem, SetWindowTextW};

const QUERY: i32 = 1001;
const STATUS: i32 = 1002;
const ACCOUNT: i32 = 1003;
const LIST: i32 = 1004;
const CREATE: i32 = 1005;
const ADD: H = 1;
const CANCEL: H = 2;
const SEARCH: H = 3;
const PREVIEW: H = 4;
const EVENT: u32 = 0x8000 + 73;
const WM_COMMAND: u32 = 0x111;
const WM_TIMER: u32 = 0x113;
const WM_CLOSE: u32 = 0x10;
const CB_GETCURSEL: u32 = 0x147;
const CB_SETCURSEL: u32 = 0x14e;
const CB_ADDSTRING: u32 = 0x143;
const LB_GETCURSEL: u32 = 0x188;
const LB_ADDSTRING: u32 = 0x180;
const LB_RESETCONTENT: u32 = 0x184;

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
    fn SetTimer(h: H, id: usize, ms: u32, callback: H) -> usize;
    fn KillTimer(h: H, id: usize) -> i32;
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain([0]).collect()
}

unsafe fn clear(h: H) {
    EnableWindow(GetDlgItem(h, ADD as i32), 0);
    EnableWindow(GetDlgItem(h, CREATE), 0);
    SendMessageW(GetDlgItem(h, LIST), LB_RESETCONTENT, 0, 0);
    SetWindowTextW(GetDlgItem(h, STATUS), wide("Buscando…").as_ptr());
}

unsafe extern "system" fn dialog(h: H, msg: u32, w: H, _: H) -> H {
    let command = match msg {
        WM_CLOSE => CANCEL,
        WM_TIMER if w == 1 => SEARCH,
        WM_COMMAND => match ((w & 0xffff) as i32, w >> 16) {
            (QUERY, 0x300) => {
                clear(h);
                if SetTimer(h, 1, 300, 0) != 0 {
                    return 1;
                }
                SEARCH
            }
            (ACCOUNT, 1) => {
                clear(h);
                SEARCH
            }
            (LIST, 1) => {
                let selected = SendMessageW(GetDlgItem(h, LIST), LB_GETCURSEL, 0, 0);
                EnableWindow(GetDlgItem(h, ADD as i32), (selected >= 0) as i32);
                PostMessageW(h, EVENT, PREVIEW, 0);
                return 1;
            }
            (LIST, 2) | (1, 0) => ADD,
            (2, 0) => CANCEL,
            (CREATE, 0) => CREATE as H,
            _ => return 0,
        },
        _ => return 0,
    };
    KillTimer(h, 1);
    PostMessageW(h, EVENT, command, 0);
    1
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Pass,
    Handled,
    Close,
    Search(usize, String),
    Select(usize, String),
    Create(usize, std::path::PathBuf),
}

pub struct Picker {
    handle: H,
    owner: H,
    request: (usize, String),
    loading: bool,
    selecting: bool,
    creating: bool,
    items: Vec<Chat>,
    lifetime: std::sync::Arc<()>,
}

impl Picker {
    pub fn lifetime(&self) -> std::sync::Weak<()> {
        std::sync::Arc::downgrade(&self.lifetime)
    }

    unsafe fn create(owner: H, accounts: usize) -> Option<Self> {
        if accounts == 0 {
            return None;
        }
        let h = CreateDialogParamW(GetModuleHandleW(0), 203, owner, dialog, 0);
        if h == 0 {
            return None;
        }
        let picker = Self {
            handle: h,
            owner,
            request: (0, String::new()),
            loading: true,
            selecting: false,
            creating: false,
            items: Vec::new(),
            lifetime: Default::default(),
        };
        let combo = GetDlgItem(h, ACCOUNT);
        for i in 0..accounts {
            let label = wide(&format!("Cuenta {}", i + 1));
            if SendMessageW(combo, CB_ADDSTRING, 0, label.as_ptr() as H) != i as H {
                return None;
            }
        }
        SendMessageW(combo, CB_SETCURSEL, 0, 0);
        SendMessageW(GetDlgItem(h, QUERY), 0xc5, 512, 0);
        clear(h);
        Some(picker)
    }

    pub unsafe fn open(owner: H, accounts: usize) -> Option<Self> {
        let picker = Self::create(owner, accounts)?;
        EnableWindow(owner, 0);
        ShowWindow(picker.handle, 5);
        SetFocus(GetDlgItem(picker.handle, QUERY));
        Some(picker)
    }

    unsafe fn current(&self) -> Option<(usize, String)> {
        let account = SendMessageW(GetDlgItem(self.handle, ACCOUNT), CB_GETCURSEL, 0, 0);
        let mut text = [0u16; 513];
        let n = SendMessageW(
            GetDlgItem(self.handle, QUERY),
            13,
            513,
            text.as_mut_ptr() as H,
        );
        Some((
            account.try_into().ok()?,
            String::from_utf16(text.get(..n as usize)?).ok()?,
        ))
    }

    pub unsafe fn handle(&mut self, msg: &mut Msg) -> Action {
        if msg.0 != self.handle || msg.1 != EVENT {
            return if IsDialogMessageW(self.handle, msg) != 0 {
                Action::Handled
            } else {
                Action::Pass
            };
        }
        if self.creating {
            // thread/start cannot be recalled once dispatched.
            return Action::Handled;
        }
        if msg.2 == CANCEL {
            return Action::Close;
        }
        if self.loading || self.selecting {
            return Action::Handled;
        }
        let Some(query) = self.current() else {
            self.error("Revisa la cuenta y el texto de búsqueda.");
            return Action::Handled;
        };
        if msg.2 == SEARCH {
            self.items.clear();
            clear(self.handle);
            self.request = query.clone();
            self.loading = true;
            return Action::Search(query.0, query.1);
        }
        if msg.2 == CREATE as H {
            if query != self.request {
                PostMessageW(self.handle, EVENT, SEARCH, 0);
                return Action::Handled;
            }
            return self.begin_create(query.0, crate::folder::choose(self.handle));
        }
        if matches!(msg.2, ADD | PREVIEW) && query == self.request {
            let index = SendMessageW(GetDlgItem(self.handle, LIST), LB_GETCURSEL, 0, 0);
            if let Some(chat) = self.items.get(index as usize) {
                if msg.2 == PREVIEW {
                    SetWindowTextW(GetDlgItem(self.handle, STATUS), wide(&chat.cwd).as_ptr());
                    return Action::Handled;
                }
                self.selecting = true;
                for control in [QUERY, ACCOUNT, LIST, ADD as i32, CREATE] {
                    EnableWindow(GetDlgItem(self.handle, control), 0);
                }
                SetWindowTextW(
                    GetDlgItem(self.handle, STATUS),
                    wide("Verificando la conversación…").as_ptr(),
                );
                return Action::Select(query.0, chat.id.clone());
            }
        }
        Action::Handled
    }

    unsafe fn begin_create(
        &mut self,
        account: usize,
        result: crate::reader::Result<Option<std::path::PathBuf>>,
    ) -> Action {
        match result {
            Ok(Some(path)) => {
                self.creating = true;
                for control in [QUERY, ACCOUNT, LIST, ADD as i32, CANCEL as i32, CREATE] {
                    EnableWindow(GetDlgItem(self.handle, control), 0);
                }
                SetWindowTextW(
                    GetDlgItem(self.handle, STATUS),
                    wide("Creando chat en Codex…").as_ptr(),
                );
                Action::Create(account, path)
            }
            Ok(None) => Action::Handled,
            Err(e) => {
                self.error(e);
                Action::Handled
            }
        }
    }

    // Serialize requests. If the input changed while waiting, discard this reply
    // and ask the pump to fetch just the most recent account and query.
    unsafe fn finish(&mut self) -> bool {
        self.loading = false;
        if self.current().as_ref() != Some(&self.request) {
            KillTimer(self.handle, 1);
            PostMessageW(self.handle, EVENT, SEARCH, 0);
            return false;
        }
        true
    }

    pub unsafe fn results(&mut self, account: usize, items: Vec<Chat>) {
        if !self.loading || self.request.0 != account || !self.finish() {
            return;
        }
        let list = GetDlgItem(self.handle, LIST);
        clear(self.handle);
        self.items.clear();
        for chat in items {
            let row = format!("{}   —   {}", chat.title, chat.cwd).replace(['\r', '\n', '\0'], " ");
            if SendMessageW(list, LB_ADDSTRING, 0, wide(&row).as_ptr() as H)
                != self.items.len() as H
            {
                clear(self.handle);
                self.error("No se pudo mostrar la lista.");
                return;
            }
            self.items.push(chat);
        }
        EnableWindow(GetDlgItem(self.handle, CREATE), 1);
        let label = if self.items.is_empty() {
            "Sin resultados.".to_owned()
        } else {
            format!(
                "{} conversaciones. Selecciona una para añadirla.",
                self.items.len()
            )
        };
        SetWindowTextW(GetDlgItem(self.handle, STATUS), wide(&label).as_ptr());
    }

    pub unsafe fn error(&mut self, text: &str) {
        if self.loading && !self.finish() {
            return;
        }
        EnableWindow(GetDlgItem(self.handle, CREATE), 1);
        let notice;
        let text = if self.creating {
            notice = format!("{text}. Antes de repetir, comprueba si el chat ya aparece en Codex.");
            notice.as_str()
        } else {
            text
        };
        if self.selecting || self.creating {
            self.selecting = false;
            self.creating = false;
            for control in [QUERY, ACCOUNT, LIST, CANCEL as i32, CREATE] {
                EnableWindow(GetDlgItem(self.handle, control), 1);
            }
            let selection = SendMessageW(GetDlgItem(self.handle, LIST), LB_GETCURSEL, 0, 0);
            EnableWindow(
                GetDlgItem(self.handle, ADD as i32),
                i32::from(selection >= 0),
            );
        }
        SetWindowTextW(GetDlgItem(self.handle, STATUS), wide(text).as_ptr());
    }
}

impl Drop for Picker {
    fn drop(&mut self) {
        unsafe {
            KillTimer(self.handle, 1);
            if self.owner != 0 {
                EnableWindow(self.owner, 1);
            }
            DestroyWindow(self.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    unsafe fn next(picker: &mut Picker) -> Action {
        let mut msg = Msg::default();
        assert_ne!(PeekMessageW(&mut msg, picker.handle, EVENT, EVENT, 1), 0);
        picker.handle(&mut msg)
    }

    #[test]
    fn hidden_picker_rejects_stale_results_and_double_clicks() {
        unsafe {
            let mut picker = Picker::create(0, 2).unwrap();
            let h = picker.handle;
            assert_eq!(IsWindowVisible(h), 0);
            let combo = GetDlgItem(h, ACCOUNT);
            let list = GetDlgItem(h, LIST);
            let chat = |id: &str| Chat {
                id: id.into(),
                title: "Diseño 🧩".into(),
                cwd: r"C:\Prueba".into(),
            };
            SetWindowTextW(GetDlgItem(h, QUERY), wide("Diseño").as_ptr());
            SendMessageW(combo, CB_SETCURSEL, 1, 0);
            SendMessageW(h, WM_COMMAND, ACCOUNT as H | (1 << 16), combo);
            assert_eq!(next(&mut picker), Action::Handled);
            picker.results(0, vec![chat("old")]);
            assert_eq!(next(&mut picker), Action::Search(1, "Diseño".into()));
            picker.results(0, vec![chat("stale")]);
            assert_eq!(SendMessageW(list, 0x18b, 0, 0), 0);
            picker.results(1, vec![chat("new")]);
            assert_eq!(SendMessageW(list, 0x186, 0, 0), 0);
            SendMessageW(h, WM_COMMAND, LIST as H | (1 << 16), list);
            assert_eq!(next(&mut picker), Action::Handled);
            for _ in 0..2 {
                SendMessageW(GetDlgItem(h, ADD as i32), 0xf5, 0, 0);
            }
            assert_eq!(next(&mut picker), Action::Select(1, "new".into()));
            assert_eq!(next(&mut picker), Action::Handled);
            picker.error("Error de prueba");
            SendMessageW(GetDlgItem(h, CANCEL as i32), 0xf5, 0, 0);
            assert_eq!(next(&mut picker), Action::Close);
        }
    }

    #[test]
    fn cancelled_directory_is_inert_and_creation_cannot_be_dispatched_twice() {
        unsafe {
            let mut picker = Picker::create(0, 2).unwrap();
            picker.results(0, Vec::new());
            assert_eq!(picker.begin_create(0, Ok(None)), Action::Handled);
            assert!(!picker.creating);
            let path = std::path::PathBuf::from(r"C:\Prueba");
            assert_eq!(
                picker.begin_create(0, Ok(Some(path.clone()))),
                Action::Create(0, path)
            );
            for command in [CREATE as H, CANCEL] {
                PostMessageW(picker.handle, EVENT, command, 0);
                assert_eq!(next(&mut picker), Action::Handled);
            }
            picker.error("Prueba");
            assert!(!picker.creating);
            PostMessageW(picker.handle, EVENT, CANCEL, 0);
            assert_eq!(next(&mut picker), Action::Close);
        }
    }

    /// Opt in only with a dedicated, inactive thread in a test directory.
    #[test]
    #[ignore = "requires a signed-in Codex test profile and a dedicated thread"]
    fn select_verified_test_thread_by_directory() -> crate::reader::Result<()> {
        use crate::{catalog, reader::Reader, sync::Profile};
        let exe = std::env::var_os("KEEP_TEST_CODEX").ok_or("KEEP_TEST_CODEX")?;
        let id = std::env::var("KEEP_TEST_THREAD").map_err(|_| "KEEP_TEST_THREAD")?;
        let mut reader = Reader::open(std::path::Path::new(&exe))?;
        let profile = Profile {
            home: None,
            owner: Some(reader.identity()?),
            ids: Vec::new(),
        };
        let expected = catalog::verify(&mut reader, &profile, &id)?;
        if !std::path::Path::new(&expected.cwd).is_absolute() {
            return Err("Falta la carpeta del ensayo");
        }
        let matches = catalog::search(&mut reader, &profile, &expected.cwd)?;
        let row = matches
            .iter()
            .position(|chat| chat.id == id)
            .ok_or("No se encontró el hilo de ensayo")?;
        unsafe {
            let mut picker = Picker::create(0, 1).ok_or("Selector")?;
            let h = picker.handle;
            SetWindowTextW(GetDlgItem(h, QUERY), wide(&expected.cwd).as_ptr());
            picker.request = (0, expected.cwd.clone());
            picker.results(0, matches);
            let list = GetDlgItem(h, LIST);
            assert_eq!(SendMessageW(list, 0x186, row as H, 0), row as H);
            SendMessageW(h, WM_COMMAND, LIST as H | (1 << 16), list);
            assert_eq!(next(&mut picker), Action::Handled);
            SendMessageW(GetDlgItem(h, ADD as i32), 0xf5, 0, 0);
            let Action::Select(0, selected) = next(&mut picker) else {
                return Err("Selección incorrecta");
            };
            if selected != id {
                return Err("El selector cambió el destino");
            }
            let actual = catalog::verify(&mut reader, &profile, &selected)?;
            if actual.cwd != expected.cwd || actual.id != expected.id {
                return Err("El hilo cambió durante la consulta");
            }
        }
        Ok(())
    }
}
