//! Dedicated read-only test. Never combine timings from different executables.
use crate::{native, native::win::*, reader::Result, GetDlgItem, Messages, SetWindowTextW};
use std::{
    fs::File,
    io::Write,
    time::{SystemTime, UNIX_EPOCH},
};
#[link(name = "kernel32")]
extern "system" {
    fn QueryUnbiasedInterruptTime(t: *mut u64) -> i32;
}
#[link(name = "user32")]
extern "system" {
    fn IsIconic(h: H) -> i32;
}
#[derive(Default)]
struct Clock {
    previous: Option<(u64, u64)>,
    total: u64,
}
impl Clock {
    fn sample(&mut self, wall: u64, active: u64, valid: bool) -> bool {
        let mut gap = false;
        if let Some((w, a)) = self.previous {
            match (wall.checked_sub(w), active.checked_sub(a)) {
                (Some(dw), Some(dt)) if dw <= 60 && dt <= 60_000 => {
                    if valid {
                        self.total += dt
                    }
                }
                _ => gap = true,
            }
        }
        self.previous = valid.then_some((wall, active));
        gap
    }
}
pub struct Test {
    file: File,
    clock: Clock,
    baseline: Option<Vec<(String, Messages)>>,
    last: Option<&'static str>,
    logged: u64,
    short: bool,
}
impl Test {
    pub fn new(short: bool) -> Result<Self> {
        let file = File::create_new(format!("keep-soak-{}.log", std::process::id()))
            .map_err(|_| "registro de ensayo")?;
        Ok(Self {
            file,
            clock: Clock::default(),
            baseline: None,
            last: None,
            logged: 0,
            short,
        })
    }
    pub unsafe fn sample(
        &mut self,
        h: H,
        chats: &[(String, Messages)],
        state: &'static str,
    ) -> Result<bool> {
        let wall = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_err(|_| "reloj")?
            .as_secs();
        let mut tick = 0;
        if QueryUnbiasedInterruptTime(&mut tick) == 0 {
            return Err("reloj activo");
        }
        let complete = chats.len() == 6
            && chats
                .iter()
                .all(|(_, m)| m.len() >= 2 && m.iter().any(|(u, _)| *u) && !m.last().unwrap().0);
        if self.baseline.is_none() && complete && state == "ok" {
            self.baseline = Some(chats.to_vec())
        }
        let controls = chats
            .iter()
            .enumerate()
            .filter(|(i, (_, m))| {
                IsWindowVisible(GetDlgItem(h, 100 + *i as i32)) != 0
                    && native::inspect_matrix(*i, 2) > native::inspect_matrix(*i, 0)
                    && native::inspect_matrix(*i, 7) == m.len() as i32
                    && native::inspect_matrix(*i, 8) == m.iter().filter(|(u, _)| *u).count() as i32
            })
            .count();
        let minimized = IsIconic(h) != 0;
        let reason = if state != "ok" {
            state
        } else if minimized {
            "minimizada"
        } else if IsWindowVisible(h) == 0 || controls != 6 {
            "controles"
        } else if self.baseline.as_deref() != Some(chats) {
            "historial"
        } else {
            "ok"
        };
        let gap = self.clock.sample(wall, tick / 10000, reason == "ok");
        let seconds = self.clock.total / 1000;
        let done = seconds >= if self.short { 6 } else { 8 * 3600 };
        if self.last != Some(reason)
            || wall.saturating_sub(self.logged) >= 30
            || gap
            || done
            || self.short
        {
            let clr = crate::has_clr();
            writeln!(self.file,"utc={wall} active_ms={} state={reason} minimized={minimized} controls={controls} gap={gap} clr={clr} done={done}",self.clock.total).map_err(|_|"registro de ensayo")?;
            if clr {
                return Err("CLR detectado");
            }
            if self.short && (reason != "ok" || gap) {
                return Err("ensayo corto interrumpido");
            }
            self.last = Some(reason);
            self.logged = wall;
        }
        let title=format!("CodexKeep · Rust · PRUEBA VISIBLE · {reason} · {controls}/6 · {:02}:{:02}:{:02} de 08:00:00\0",seconds/3600,seconds/60%60,seconds%60);
        SetWindowTextW(h, title.encode_utf16().collect::<Vec<_>>().as_ptr());
        Ok(done)
    }
}
#[test]
fn skip_sleep_minimized_and_first_recovery() {
    let mut c = Clock::default();
    c.sample(1, 1000, true);
    c.sample(4, 4000, true);
    assert!(c.sample(5000, 5000, true));
    c.sample(5003, 8000, false);
    c.sample(5006, 11000, true);
    assert_eq!(c.total, 3000);
    c.sample(5009, 14000, true);
    assert_eq!(c.total, 6000);
}
