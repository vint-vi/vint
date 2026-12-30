// VINT, 2026-12-30. Map the native renderer to VINT's on-screen display.
//! Tests only: made-up figures, and the panel drawn from them over a made-up
//! scene at the usual output sizes, written as PNG files.

use std::path::Path;

use super::canvas::{Canvas, Ink};
use super::draw;
use super::figures::{About, Battery, Charge, Figures, Frames, Held, Holds, Load, Memory, Pipelines};
use super::parts::Parts;
use super::times::Minute;

fn gb(v: f64) -> u64 {
    (v * (1u64 << 30) as f64) as u64
}

/// A minute of frames around `ms`, with a hitch now and then.
fn frames(ms: f32, hitch: f32, slices: usize) -> Frames {
    let mut minute = Minute::default();
    let (mut seed, mut sum, mut n) = (7u32, 0.0f32, 0);
    while sum < 63_000.0 {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let noise = (seed >> 16) as f32 / 65_535.0;
        let wave = (sum / 1_700.0).sin() * 0.05 + (sum / 230.0).sin() * 0.03;
        let mut t = ms * (0.95 + wave + noise * 0.1);
        if n % 397 == 396 {
            t = hitch * (0.6 + noise * 0.4);
        }
        minute.add(t);
        sum += t;
        n += 1;
    }
    let mut out = Frames::default();
    minute.now(&mut out, slices);
    minute.lows(&mut out);
    out
}

/// Play as it should be.
pub fn normal(slices: usize) -> Figures {
    Figures {
        about: About {
            compact: false,
            opacity: 0.8,
            render: (1707, 960),
            output: (2560, 1440),
            upscaler: "FSR 4 Quality".into(),
            vsync: false,
            wanted: 1440.0 / 1080.0,
            margin: 21,
            far: (false, false),
        },
        frames: frames(8.9, 21.0, slices),
        load: Load {
            gpu: Some(97.0),
            program: Some(41.0),
            pc: Some(48.0),
            thread: Some(74.0),
            thread_name: "RenderThread".into(),
        },
        memory: Memory {
            vram: gb(12.4),
            vram_budget: gb(19.3),
            vram_card: gb(24.0),
            held: Held { textures: gb(4.6), buffers: gb(2.3), ray_tracing: gb(1.1), targets: gb(2.7) },
            shared: gb(2.2),
            ram: gb(9.3),
            ram_free: gb(12.8),
            ram_total: gb(32.0),
            commit: gb(21.6),
            commit_left: gb(18.9),
        },
        pipelines: Pipelines { ready: 12_720, compiling: 0 },
        holds: Holds { cap: Some(240.0), ..Holds::default() },
        parts: Parts { gpu: "AMD Radeon RX 7900 XTX".into(), cpu: "AMD Ryzen 7 7800X3D".into(), disk: "NVMe SSD" },
        pad: None,
    }
}

/// The card's share taken by another program, and other programs on the
/// processors.
pub fn short_of_memory(slices: usize) -> Figures {
    let mut f = normal(slices);
    f.frames = frames(17.8, 96.0, slices);
    f.load = Load { gpu: Some(71.0), program: Some(38.0), pc: Some(100.0), thread: Some(66.0), ..f.load };
    f.memory.vram = gb(12.4);
    f.memory.vram_budget = gb(10.9);
    f.memory.shared = gb(4.6);
    f.memory.ram_free = gb(3.1);
    f.memory.commit_left = gb(7.4);
    f.pad = Some(Battery { percent: 100, charge: Charge::Charging });
    f
}

fn compact(slices: usize) -> Figures {
    let mut f = normal(slices);
    f.about.compact = true;
    f
}

/// 27 frames a second behind one thread, the panel just opened.
pub fn slow(slices: usize) -> Figures {
    let mut f = normal(slices);
    f.about = About { render: (3840, 2160), output: (3840, 2160), upscaler: "Native".into(), ..f.about };
    f.frames = frames(36.6, 240.0, slices);
    (f.frames.covered, f.frames.low_01) = (23.0, None);
    f.load = Load { gpu: Some(58.0), program: Some(33.0), pc: Some(39.0), thread: Some(99.0), ..f.load };
    f.pipelines = Pipelines { ready: 6_204, compiling: 0 };
    f.parts = Parts { gpu: "NVIDIA GeForce RTX 4080 Laptop GPU".into(), cpu: "13th Gen Intel Core i9-13980HX".into(), disk: "HDD" };
    f.pad = Some(Battery { percent: 15, charge: Charge::Discharging });
    f
}

/// The panel over the scene at `output` on a monitor at `windows` scaling.
fn screen(figures: fn(usize) -> Figures, output: (u32, u32), windows: f32) -> Vec<u8> {
    // What the settings ask at the medium size.
    let scale = draw::scale(output, (output.1 as f32 / 1080.0).max(windows));
    let (mut canvas, mut ink) = (Canvas::default(), Ink::new().expect("a drawing context"));
    draw::draw(&mut canvas, &mut ink, &figures(draw::graph_slices(scale)), "2.0.0  AMD", scale);
    let (w, h) = (output.0 as usize, output.1 as usize);
    let margin = (16.0 * scale).round() as usize;
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            // A bright sky with bands, and dark ground: both are hard on text.
            let (u, v) = (x as f32 / w as f32, y as f32 / h as f32);
            let band = ((u * 9.0 + v * 14.0).sin() * 0.5 + 0.5) * 0.35;
            let scene = if v < 0.55 { [0.55 + band, 0.68 + band * 0.8, 0.80 + band * 0.5] } else { [0.12 + band, 0.14 + band, 0.10 + band * 0.6] };
            let inside = x >= margin && y >= margin && x - margin < canvas.width && y - margin < canvas.height;
            let over = if inside { canvas.pixels[(y - margin) * canvas.width + x - margin] } else { 0 };
            let keep = 255 - (over >> 24);
            for (i, part) in scene.into_iter().enumerate() {
                let below = (part.min(1.0) * 255.0) as u32;
                out.push(((over >> (8 * i) & 0xFF) + below * keep / 255).min(255) as u8);
            }
            out.push(0xFF);
        }
    }
    out
}

/// Writes every state at every size into `folder`.
pub fn write_all(folder: &Path) {
    let states: [(&str, fn(usize) -> Figures); 4] = [("normal", normal), ("compact", compact), ("memory", short_of_memory), ("slow", slow)];
    let outputs = [("1080p", (1920, 1080), 1.0), ("1080p-150", (1920, 1080), 1.5), ("1440p", (2560, 1440), 1.0), ("4k-150", (3840, 2160), 1.5)];
    for (state, figures) in states {
        for (name, output, windows) in outputs {
            let picture = enginehook_contract::screen::png(&screen(figures, output, windows), output.0, output.1);
            std::fs::write(folder.join(format!("panel-{state}-{name}.png")), picture).expect("the picture is written");
        }
    }
}
