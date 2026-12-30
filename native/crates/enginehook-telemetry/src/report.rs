//! What a window of frames measured, and where it goes.

use std::fs::File;
use std::io::{BufWriter, Write};
use std::path::Path;

/// One counter over one window, per frame.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    pub name: &'static str,
    pub events_avg: f64,
    /// Exact events in the whole window (a rare event reads 0.0 per frame).
    pub events_total: u64,
    pub events_max: u64,
    pub units_avg: f64,
    /// Exact units in the whole window.
    pub units_total: u64,
    pub units_max: u64,
    /// Time inside `timed!`, milliseconds per frame.
    pub ms_avg: f64,
    pub ms_max: f64,
}

/// One window of frames. Counters with no event in the window are left out.
#[derive(Clone, Debug, PartialEq)]
pub struct Report {
    pub frames: u32,
    pub frame_ms_avg: f64,
    pub frame_ms_max: f64,
    /// Reports the reporter thread could not keep up with, so far.
    pub dropped: u64,
    pub rows: Vec<Row>,
}

/// Where reports go. Runs on the reporter thread, never on the frame path.
pub trait Sink: Send {
    fn write(&mut self, report: &Report);
}

/// Tab-separated lines: one `frame` line and one line per counter per window.
pub struct FileSink {
    out: BufWriter<File>,
    window: u64,
}

impl FileSink {
    pub fn create(path: &Path) -> std::io::Result<Self> {
        let mut out = BufWriter::new(File::create(path)?);
        writeln!(
            out,
            "window\tcounter\tevents/frame\tevents max\tunits/frame\tunits max\tms/frame\tms max\tevents total\tunits total"
        )?;
        Ok(Self { out, window: 0 })
    }
}

impl Sink for FileSink {
    fn write(&mut self, r: &Report) {
        let w = self.window;
        self.window += 1;
        // A failed write loses a measurement, not the frame: ignore it.
        let _ = writeln!(
            self.out,
            "{w}\tframe\t{}\t\t\t\t{:.3}\t{:.3}\tdropped={}",
            r.frames, r.frame_ms_avg, r.frame_ms_max, r.dropped
        );
        for row in &r.rows {
            let _ = writeln!(
                self.out,
                "{w}\t{}\t{:.1}\t{}\t{:.1}\t{}\t{:.4}\t{:.4}\t{}\t{}",
                row.name,
                row.events_avg,
                row.events_max,
                row.units_avg,
                row.units_max,
                row.ms_avg,
                row.ms_max,
                row.events_total,
                row.units_total
            );
        }
        let _ = self.out.flush();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rare_event_keeps_its_exact_total() {
        let dir = std::env::temp_dir().join(format!("eh-telemetry-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("frames.tsv");
        let mut sink = FileSink::create(&path).unwrap();
        sink.write(&Report {
            frames: 600,
            frame_ms_avg: 8.0,
            frame_ms_max: 9.0,
            dropped: 0,
            rows: vec![Row {
                name: "rare",
                events_avg: 1.0 / 600.0,
                events_total: 1,
                events_max: 1,
                units_avg: 0.0,
                units_total: 0,
                units_max: 0,
                ms_avg: 0.0,
                ms_max: 0.0,
            }],
        });
        let text = std::fs::read_to_string(&path).unwrap();
        let line = text.lines().find(|l| l.contains("\trare\t")).unwrap();
        let cols: Vec<&str> = line.split('\t').collect();
        assert_eq!(cols[2], "0.0", "the rate rounds to zero");
        assert_eq!(cols[8], "1", "the exact total does not");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
