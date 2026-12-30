//! "Measure speed": times the selection screen and each capture method, and writes a report.

use crate::{capture, editor, overlay};
use std::fmt::Write;
use std::time::{Duration, Instant};
use windows::Win32::Foundation::HWND;
use windows::Win32::System::ProcessStatus::*;
use windows::Win32::System::Threading::GetCurrentProcess;

const ROUNDS: usize = 10;

fn stats(mut ms: Vec<f64>) -> String {
    ms.sort_by(f64::total_cmp);
    format!(
        "median {:6.1} ms   fastest {:6.1}   slowest {:6.1}",
        ms[ms.len() / 2],
        ms[0],
        ms[ms.len() - 1]
    )
}

fn timings(t: &[overlay::Timing]) -> String {
    let median = |part: fn(&overlay::Timing) -> f64| {
        let mut v: Vec<f64> = t.iter().map(part).collect();
        v.sort_by(f64::total_cmp);
        v[v.len() / 2]
    };
    format!(
        "{}\r\n    of which: capture {:.1}, dim {:.1}, find windows {:.1}, paint {:.1}, wait for display {:.1}",
        stats(t.iter().map(overlay::Timing::total).collect()),
        median(|t| t.capture),
        median(|t| t.dim),
        median(|t| t.find),
        median(|t| t.paint),
        median(|t| t.display),
    )
}

/// (private memory, working set) in MB
fn memory() -> (f64, f64) {
    let mut c = PROCESS_MEMORY_COUNTERS_EX::default();
    let size = size_of_val(&c) as u32;
    unsafe {
        let _ = GetProcessMemoryInfo(GetCurrentProcess(), (&raw mut c).cast(), size);
    }
    (c.PrivateUsage as f64 / 1048576.0, c.WorkingSetSize as f64 / 1048576.0)
}

fn gpu_line(name: &str, f: impl Fn() -> windows::core::Result<capture::GpuFrame>) -> String {
    let mut times = Vec::new();
    let mut last = None;
    for _ in 0..ROUNDS {
        let t = Instant::now();
        match f() {
            Ok(frame) => {
                times.push(t.elapsed().as_secs_f64() * 1000.0);
                last = Some(frame);
            }
            Err(e) => return format!("{name}: failed, {e}"),
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let f = last.unwrap();
    let note = if f.has_content { "" } else { "   WARNING: picture was all black" };
    format!("{name}: {}   ({}x{}){note}", stats(times), f.w, f.h)
}

pub fn run(hwnd: HWND, real_uses: &[overlay::Timing]) -> String {
    let mut r = String::new();
    let (private, working) = memory();
    let (x, y, w, h) = capture::virtual_screen();
    let _ = writeln!(r, "Snapich {} speed report\r", env!("CARGO_PKG_VERSION"));
    let _ = writeln!(r, "Windows build {}, desktop {w}x{h}\r\n\r", windows_build());
    let _ = writeln!(r, "Idle memory: {private:.1} MB private, {working:.1} MB working set\r\n\r");

    let mut shown = Vec::new();
    for _ in 0..ROUNDS {
        match overlay::show(hwnd, false) {
            Ok(timing) => shown.push(timing),
            Err(e) => {
                let _ = writeln!(r, "Selection screen failed: {e}\r");
                break;
            }
        }
        overlay::hide(hwnd);
        std::thread::sleep(Duration::from_millis(50));
    }
    if !shown.is_empty() {
        let _ = writeln!(r, "Trigger to selection screen visible: {}\r", timings(&shown));
    }
    if !real_uses.is_empty() {
        let _ = writeln!(r, "Same, from your {} real captures: {}\r", real_uses.len(), timings(real_uses));
    }

    if let Ok((draw, show)) = editor::measure_change(w, h) {
        let _ = writeln!(r, "Editor, one change to a picture of {w}x{h}: draw {draw:.1} ms, show {show:.1} ms\r");
    }
    if let Ok((draw, show)) = editor::measure_change(5120, 1600) {
        let _ = writeln!(r, "Editor, one change to a picture of 5120x1600: draw {draw:.1} ms, show {show:.1} ms\r");
    }

    let _ = writeln!(r, "\r\nCapture methods, picture only:\r");
    let mut times = Vec::new();
    for _ in 0..ROUNDS {
        let t = Instant::now();
        if capture::gdi(x, y, w, h).is_ok() {
            times.push(t.elapsed().as_secs_f64() * 1000.0);
        }
    }
    if !times.is_empty() {
        let _ = writeln!(r, "GDI (in use): {}   ({w}x{h})\r", stats(times));
    }
    if let Ok(img) = capture::gdi(x, y, w, h) {
        let mut times = Vec::new();
        for _ in 0..ROUNDS {
            let t = Instant::now();
            if capture::gdi_into(&img, x, y).is_ok() {
                times.push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        if !times.is_empty() {
            let _ = writeln!(r, "GDI, memory reused: {}\r", stats(times));
        }
    }
    let t = Instant::now();
    match capture::Gpu::new() {
        Ok(gpu) => {
            let _ = writeln!(r, "Graphics setup, once: {:.1} ms on {}\r", t.elapsed().as_secs_f64() * 1000.0, gpu.adapter);
            let _ = writeln!(r, "{}\r", gpu_line("Desktop Duplication", || gpu.duplication()));
            let _ = writeln!(r, "{}\r", gpu_line("Windows Graphics Capture", || gpu.graphics_capture()));
        }
        Err(e) => {
            let _ = writeln!(r, "Graphics setup failed: {e}\r");
        }
    }
    r
}

fn windows_build() -> String {
    // GetVersionEx reports a compatibility version without a manifest; the registry is accurate.
    use windows::core::w;
    use windows::Win32::System::Registry::*;
    let mut buf = [0u16; 32];
    let mut len = size_of_val(&buf) as u32;
    let ok = unsafe {
        RegGetValueW(
            HKEY_LOCAL_MACHINE,
            w!("SOFTWARE\\Microsoft\\Windows NT\\CurrentVersion"),
            w!("CurrentBuildNumber"),
            RRF_RT_REG_SZ,
            None,
            Some(buf.as_mut_ptr().cast()),
            Some(&mut len),
        )
    };
    if ok.is_err() {
        return "unknown".into();
    }
    String::from_utf16_lossy(&buf[..(len as usize / 2).saturating_sub(1)])
}
