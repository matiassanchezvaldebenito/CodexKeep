//! Offline UI workload shared with Rust/wpf and Next/Host --bench.
use crate::{append_messages, diagnostics, native, native::win::*, reader::Result, Messages};
use std::{
    fs::File,
    io::Write,
    path::Path,
    time::{Duration, Instant},
};

#[link(name = "user32")]
extern "system" {
    fn MsgWaitForMultipleObjectsEx(
        count: u32,
        handles: *const H,
        timeout: u32,
        mask: u32,
        flags: u32,
    ) -> u32;
}

// Keep dispatching paints as the WPF dispatcher does during Task.Delay.
// Blocking on the message queue avoids adding a polling loop to idle CPU.
unsafe fn wait(ms: u64) -> Result<()> {
    let until = Instant::now() + Duration::from_millis(ms);
    let mut msg = Msg::default();
    loop {
        while PeekMessageW(&mut msg, 0, 0, 0, 1) != 0 {
            if msg.1 == 0x12 {
                return Err("Medición interrumpida");
            }
            TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
        let Some(left) = until.checked_duration_since(Instant::now()) else {
            return Ok(());
        };
        let timeout = left.as_nanos().div_ceil(1_000_000) as u32;
        // QS_ALLINPUT, MWMO_INPUTAVAILABLE
        if MsgWaitForMultipleObjectsEx(0, std::ptr::null(), timeout, 0x04ff, 4) == u32::MAX {
            return Err("Error al esperar eventos de la ventana");
        }
    }
}

fn fill(messages: &mut Messages, turns: usize) {
    while messages.len() < turns * 2 {
        let index = messages.len();
        messages.push((true, "¿Qué falta revisar en móvil?".into()));
        messages.push((false, format!("## Pruebas {index}\n**Control** con `código` y [enlace](https://example.com).\n\n|Prueba|Estado|\n|---|---|\n|Basal|OK|\n```csharp\nvar a = 1;\n```\nAcá termina la respuesta.")));
    }
}

unsafe fn publish(cards: &mut [Messages; 6], turns: usize) {
    let mut data = String::from("Modo sin conexión · Datos de prueba\t0\n");
    for (i, messages) in cards.iter_mut().enumerate() {
        fill(messages, turns);
        let mut fields = vec![String::new(); 17];
        fields[0] = format!("fake-{i}");
        fields[1] = format!("Historial de ejemplo {i}");
        fields[3] = "En espera".into();
        fields[10] = "1".into();
        fields[16] = "desktopQueue".into();
        append_messages(&mut data, &fields, messages);
    }
    let wide: Vec<_> = data.encode_utf16().chain([0]).collect();
    native::update_matrix(wide.as_ptr());
}

const METRICS: &str = "No se pudieron medir los recursos del proceso";
const WRITE: &str = "No se pudo escribir la medición";

pub unsafe fn run(path: &Path) -> Result<String> {
    let clock = Instant::now();
    let mut previous = diagnostics::benchmark_sample().ok_or(METRICS)?.2;
    if !path
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("csv"))
    {
        return Err("Usa un archivo CSV");
    }
    let mut csv = File::create_new(path).map_err(|_| "Usa una ruta CSV nueva y válida")?;
    writeln!(
        csv,
        "stage,ws_mib,private_mib,cpu_ms,elapsed_ms,cpu_phase_ms"
    )
    .map_err(|_| WRITE)?;
    let mut sample = |stage: &str, delay: u64| -> Result<()> {
        wait(delay)?;
        let (resident, committed, ticks) = diagnostics::benchmark_sample().ok_or(METRICS)?;
        let elapsed = clock.elapsed().as_secs_f64() * 1000.0;
        let phase = ticks.checked_sub(previous).ok_or(METRICS)?;
        previous = ticks;
        // summary.ps1 subtracts cumulative CPU timestamps. Keep those intact.
        writeln!(
            csv,
            "{stage},{:.3},{:.3},{:.3},{elapsed:.3},{:.3}",
            resident as f64 / 1048576.0,
            committed as f64 / 1048576.0,
            ticks as f64 / 10000.0,
            phase as f64 / 10000.0,
        )
        .map_err(|_| WRITE)
    };
    if native::create_matrix(crate::receive, 1) == 0 {
        return Err("No se pudo crear la ventana de medición");
    }
    let result = (|| -> Result<String> {
        let mut cards: [Messages; 6] = Default::default();
        publish(&mut cards, 0);
        for count in [4, 12, 24] {
            publish(&mut cards, count);
            sample(&count.to_string(), 1000)?;
            if (0..6).any(|i| {
                native::inspect_matrix(i, 7) != 2 * count as i32
                    || native::inspect_matrix(i, 8) != count as i32
            }) {
                return Err("Historial de medición incompleto");
            }
        }
        sample("idle", 3000)?;
        let bottom = native::inspect_matrix(0, 5);
        if bottom < 3000 || native::inspect_matrix(0, 4) != bottom {
            return Err("Distribución de medición incorrecta");
        }
        if std::env::var("MATRIX_LAB_PAUSE").as_deref() == Ok("1") {
            for stage in ["pause1", "pause2", "pause3"] {
                sample(stage, 10000)?;
            }
        } else {
            for _ in 0..4 {
                for step in [-150, 150] {
                    for _ in 0..20 {
                        native::scroll_matrix(step);
                        wait(25)?;
                    }
                    let expected = if step < 0 { bottom - 3000 } else { bottom };
                    if native::inspect_matrix(0, 4) != expected {
                        return Err("Desplazamiento de medición incorrecto");
                    }
                }
            }
            sample("scroll", 1000)?;
        }
        Ok("Medición de interfaz completada".into())
    })();
    native::destroy_matrix();
    result
}
