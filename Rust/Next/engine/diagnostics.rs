//! On-demand, local resource snapshot. No process enumeration, files or RPCs.
use crate::native::win::{GetProcessTimes, K32GetProcessMemoryInfo, H};

#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(access: u32, inherit: i32, pid: u32) -> H;
    fn CloseHandle(handle: H) -> i32;
}

// PROCESS_MEMORY_COUNTERS_EX2 in psapi.h. Older Windows accepts the EX prefix.
#[repr(C)]
#[derive(Default)]
struct Counters {
    size: u32,
    faults: u32,
    peak: usize,
    resident: usize,
    _quota_and_pagefile: [usize; 6],
    committed: usize,
    private_resident: usize,
    _shared_commit: u64,
}
struct Sample {
    memory: Option<Counters>,
    cpu_ticks: Option<u64>,
}

fn sample(handle: H) -> Sample {
    let memory = [
        std::mem::size_of::<Counters>(),
        std::mem::offset_of!(Counters, private_resident),
    ]
    .into_iter()
    .find_map(|size| {
        let mut data = Counters {
            size: size as u32,
            ..Default::default()
        };
        let ptr = std::ptr::addr_of_mut!(data).cast::<usize>();
        (unsafe { K32GetProcessMemoryInfo(handle, ptr, size as u32) } != 0).then_some(data)
    });
    let (mut start, mut end, mut kernel, mut user) = (0, 0, 0, 0);
    let ok = unsafe { GetProcessTimes(handle, &mut start, &mut end, &mut kernel, &mut user) };
    Sample {
        memory,
        cpu_ticks: (ok != 0).then_some(kernel.saturating_add(user)),
    }
}

pub(crate) fn benchmark_sample() -> Option<(usize, usize, u64)> {
    let s = sample(-1);
    let m = s.memory?;
    Some((m.resident, m.committed, s.cpu_ticks?))
}

fn server(pid: u32) -> Option<Sample> {
    const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle == 0 {
        return None;
    }
    let value = sample(handle);
    unsafe {
        CloseHandle(handle);
    }
    Some(value)
}

fn number(value: f64) -> String {
    format!("{value:.2}").replace('.', ",")
}

fn line(value: Sample) -> String {
    let mib = |bytes: usize| number(bytes as f64 / 1_048_576.0);
    let mut parts = Vec::new();
    if let Some(memory) = value.memory {
        parts.push(format!("Residente {} MiB", mib(memory.resident)));
        if memory.private_resident != 0 {
            parts.push(format!(
                "residente privada {} MiB",
                mib(memory.private_resident)
            ));
        }
        parts.push(format!(
            "comprometida privada {} MiB",
            mib(memory.committed)
        ));
    }
    if let Some(ticks) = value.cpu_ticks {
        parts.push(format!("CPU {} s", number(ticks as f64 / 10_000_000.0)));
    }
    if parts.is_empty() {
        "Medición no disponible".into()
    } else {
        parts.join(" · ")
    }
}

fn render(ui: Sample, servers: &[u32], mut read: impl FnMut(u32) -> Option<Sample>) -> String {
    let mut rows = vec!["CodexKeep · Interfaz y motor nativo".to_owned(), line(ui)];
    for (i, &pid) in servers.iter().enumerate() {
        rows.push(format!("\r\nServidor de Codex {}", i + 1));
        rows.push(if pid == 0 {
            "Sin conexión".into()
        } else {
            read(pid)
                .map(line)
                .unwrap_or_else(|| "Medición no disponible".into())
        });
    }
    if servers.is_empty() {
        rows.push("\r\nSin servidores de Codex".into());
    }
    rows.push("\r\nMemoria actual y CPU acumulada desde el inicio de cada proceso.".into());
    rows.join("\r\n")
}

/// Pass one live child PID per reader, or zero while disconnected. The result
/// is plain text for MessageBoxW. Only the caller adds the UTF-16 terminator.
pub fn report(servers: &[u32]) -> String {
    // GetCurrentProcess pseudo-handle is never closed.
    render(sample(-1), servers, server)
}

#[cfg(test)]
mod tests {
    use super::*;
    fn fixture() -> Sample {
        Sample {
            memory: Some(Counters {
                resident: 3 << 20,
                private_resident: 1 << 19,
                committed: 2 << 20,
                ..Default::default()
            }),
            cpu_ticks: Some(12_500_000),
        }
    }

    #[test]
    fn current_process_reports_resident_memory_and_cpu() {
        let text = report(&[std::process::id()]);
        assert_eq!(text.matches("Residente ").count(), 2);
        assert_eq!(text.matches(" · CPU ").count(), 2);
    }
    #[test]
    fn server_failures_are_isolated_and_identifiers_are_not_displayed() {
        let text = render(fixture(), &[0, 123456, 654321], |pid| {
            assert_ne!(pid, 0);
            (pid == 654321).then(fixture)
        });
        assert_eq!(text.matches("CPU 1,25 s").count(), 2);
        assert_eq!(text.matches("residente privada 0,50 MiB").count(), 2);
        assert!(text.contains("Residente 3,00 MiB"));
        assert!(text.contains("comprometida privada 2,00 MiB"));
        assert!(text.contains("Servidor de Codex 1\r\nSin conexión"));
        assert!(text.contains("Servidor de Codex 2\r\nMedición no disponible"));
        assert!(!text.contains("123456") && !text.contains("654321") && !text.contains('\0'));
    }

    #[test]
    fn missing_private_resident_data_does_not_imply_zero() {
        let mut value = fixture();
        value.memory.as_mut().unwrap().private_resident = 0;
        value.cpu_ticks = None;
        let text = render(value, &[], |_| panic!("no reader"));
        assert!(text.contains("Sin servidores"));
        assert!(!text.contains("residente privada") && !text.contains("CPU 0,00"));
    }

    #[test]
    #[cfg(target_pointer_width = "64")]
    fn memory_counters_match_windows_x64() {
        use std::mem::{offset_of, size_of};
        assert_eq!(offset_of!(Counters, resident), 16);
        assert_eq!(offset_of!(Counters, committed), 72);
        assert_eq!(offset_of!(Counters, private_resident), 80);
        assert_eq!(size_of::<Counters>(), 96);
    }
}
