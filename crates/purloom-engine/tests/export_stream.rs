mod compile_common;
mod export_common;

use std::io::{self, Write};

use compile_common::{Studio, BUDGET};
use export_common::{float_settings, noise, registry, RATE};
use purloom_engine::{export_project, ExportSettings, Tail};

#[derive(Default)]
struct Recorder {
    writes: Vec<(usize, usize)>,
    total: usize,
}

impl Write for Recorder {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.writes.push((buf.as_ptr() as usize, buf.len()));
        self.total += buf.len();
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

#[test]
fn a_long_export_reaches_the_sink_in_block_sized_writes_from_one_buffer() {
    let mut studio = Studio::new();
    let asset = studio.float("a.wav", &noise(2 * 4_000, 41), 2, RATE);
    let track = studio.track();
    studio.clip(track, asset, 0, 0, 4_000);
    let tail = 1_000_000_u64;
    let settings = ExportSettings {
        tail: Tail::Frames(tail),
        ..float_settings()
    };
    let mut recorder = Recorder::default();
    let report = export_project(
        &studio.project,
        &mut studio.store(BUDGET),
        &registry(),
        RATE,
        &settings,
        &mut recorder,
    )
    .unwrap();
    let frames = 4_000 + tail;
    assert_eq!(report.frames, frames);
    assert_eq!(recorder.total as u64, 58 + frames * 8);
    assert_eq!(recorder.writes[0].1, 58);
    let data = &recorder.writes[1..];
    assert_eq!(data.len() as u64, frames.div_ceil(4_096));
    assert!(data.iter().all(|&(_, length)| length <= 4_096 * 8));
    assert!(data.iter().all(|&(address, _)| address == data[0].0));
}
