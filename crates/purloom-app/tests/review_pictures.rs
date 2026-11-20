mod lifecycle_support;
mod playback_sim;
mod studio_e2e_support;
mod window_rig;

use std::f32::consts::TAU;
use std::fs;
use std::path::{Path, PathBuf};

use purloom_app::Dialog;
use purloom_audio_io::{encode_wav, Dither, OutputFormat};
use purloom_core::{Command, LoopRange, Tick};
use purloom_gfx::Point;
use purloom_ui::views::header_name_rect;
use purloom_ui::{Event, ImeEvent, Key};
use studio_e2e_support::device::MS;
use window_rig::{primary, Window, SIZE};

fn envelope(t: f32, period: f32, attack: f32, decay: f32) -> f32 {
    let phase = t % period;
    if phase < attack {
        phase / attack
    } else {
        (-(phase - attack) * decay).exp()
    }
}

fn render(rate: u32, seconds: f32, voice: impl Fn(f32) -> f32) -> Vec<f32> {
    let frames = (rate as f32 * seconds) as usize;
    (0..frames).map(|n| voice(n as f32 / rate as f32)).collect()
}

fn kick(t: f32) -> f32 {
    let age = t % 0.5;
    let pitch = 45.0 + 90.0 * (-age * 28.0).exp();
    (TAU * pitch * age).sin() * envelope(t, 0.5, 0.001, 7.0) * 0.9
}

fn hats(t: f32) -> f32 {
    let noise = ((t * 91_337.0).sin() * 43_758.545).fract() * 2.0 - 1.0;
    noise * envelope(t + 0.125, 0.25, 0.0005, 38.0) * 0.45
}

fn bass(t: f32) -> f32 {
    let note = [55.0, 55.0, 65.4, 49.0][((t / 2.0) as usize) % 4];
    let swell = 0.55 + 0.45 * (TAU * 0.5 * t).sin().abs();
    ((TAU * note * t).sin() + 0.35 * (TAU * 2.0 * note * t).sin()) * swell * 0.55
}

fn pad(t: f32) -> f32 {
    let swell = (TAU * t / 8.0).sin().abs().powf(0.7);
    ((TAU * 220.0 * t).sin() + (TAU * 277.2 * t).sin() + (TAU * 329.6 * t).sin()) * swell * 0.22
}

fn lead(t: f32) -> f32 {
    let notes = [440.0, 523.3, 659.3, 587.3, 523.3, 392.0, 440.0, 349.2];
    let step = ((t / 0.25) as usize) % notes.len();
    (TAU * notes[step] * t).sin() * envelope(t, 0.25, 0.01, 6.0) * 0.5
}

fn voice(t: f32) -> f32 {
    let phrase = (TAU * t / 3.0).sin().max(0.0);
    let vibrato = (TAU * 5.5 * t).sin() * 4.0;
    (TAU * (330.0 + vibrato) * t).sin() * phrase * (0.6 + 0.4 * (TAU * 2.2 * t).sin()) * 0.6
}

fn write(path: &Path, rate: u32, seconds: f32, sound: impl Fn(f32) -> f32) {
    let samples = render(rate, seconds, sound);
    let bytes = encode_wav(&samples, 1, rate, OutputFormat::Pcm16, Dither::None).unwrap();
    fs::write(path, bytes).unwrap();
}

fn out_dir() -> PathBuf {
    let dir = std::env::var_os("PURLOOM_REVIEW_DIR").map_or_else(
        || std::env::temp_dir().join("purloom-review"),
        PathBuf::from,
    );
    fs::create_dir_all(&dir).unwrap();
    dir
}

fn save(window: &mut Window, name: &str, size: (u32, u32), scale: f32) {
    let png = window.picture(size, scale);
    fs::write(out_dir().join(name), png).unwrap();
}

type Voice = fn(f32) -> f32;

fn mixed_files(window: &Window) -> Vec<PathBuf> {
    let sounds: [(&str, u32, Voice); 6] = [
        ("kick.wav", 48_000, kick),
        ("hats.wav", 44_100, hats),
        ("bass.wav", 96_000, bass),
        ("pad.wav", 48_000, pad),
        ("lead.wav", 44_100, lead),
        ("voice.wav", 48_000, voice),
    ];
    sounds
        .iter()
        .map(|(name, rate, sound)| {
            let path = window.temp.join(name);
            write(&path, *rate, 8.0, sound);
            path
        })
        .collect()
}

#[test]
#[ignore = "writes review pictures to PURLOOM_REVIEW_DIR or the temp folder"]
fn review_pictures() {
    let mut window = Window::new("review");
    save(&mut window, "01-start.png", SIZE, 1.0);
    save(&mut window, "02-start-small.png", (640, 400), 1.0);
    window.key(Key::N, primary());
    save(&mut window, "05-chooser-new.png", SIZE, 1.0);
    window.text("Night Bass");
    save(&mut window, "05b-chooser-typed.png", SIZE, 1.0);
    window.plain(Key::Enter);
    window.settle();
    save(&mut window, "03-empty-project.png", SIZE, 1.0);
    let files = mixed_files(&window);
    let notes = window.temp.join("notes.txt");
    fs::write(&notes, b"text").unwrap();
    let mut dropped = files;
    dropped.push(notes);
    window.frame(&[Event::FilesHovered(dropped.clone())]);
    save(&mut window, "13-drop-hint.png", SIZE, 1.0);
    window.frame(&[Event::FilesDropped(dropped)]);
    window.settle();
    save(&mut window, "08-report.png", SIZE, 1.0);
    window.plain(Key::Enter);
    window.wb().commit(Command::SetLoopRange(Some(LoopRange {
        start: Tick(3_840),
        end: Tick(11_520),
    })));
    window.audio_ready();
    let ids = window.clip_ids();
    let target = window.clip_center(ids[2]);
    window.click(target);
    save(&mut window, "03-arrangement.png", SIZE, 1.0);
    window.plain(Key::Space);
    let device = window.devices.last().unwrap();
    for _ in 0..40 {
        device.advance(30 * MS);
        device.render(1_024);
        window.tick();
        window.frame(&[]);
    }
    save(&mut window, "03b-playing.png", SIZE, 1.0);
    window.plain(Key::Space);
    let first = window.clip_center(ids[0]);
    window.double_click(first);
    save(&mut window, "09-dock.png", SIZE, 1.0);
    window.menu_item(24.0, 66.0);
    window.plain(Key::Escape);
    window.click(Point::new(24.0, 15.0));
    save(&mut window, "04-menu.png", SIZE, 1.0);
    window.plain(Key::Escape);
    window.click(Point::new(88.0, 15.0));
    save(&mut window, "04b-menu-edit.png", SIZE, 1.0);
    window.plain(Key::Escape);
    let header = window.arrangement().headers[1];
    window.double_click(header_name_rect(header.1).center());
    window.frame(&[Event::Ime(ImeEvent::Enabled)]);
    window.frame(&[Event::Ime(ImeEvent::Preedit {
        text: "dī".to_owned(),
        cursor: Some((0, 3)),
    })]);
    save(&mut window, "12-rename.png", SIZE, 1.0);
    window.frame(&[Event::Ime(ImeEvent::Commit("低音".to_owned()))]);
    window.plain(Key::Enter);
    save(&mut window, "14-renamed.png", SIZE, 1.0);
    save(&mut window, "10-small.png", (640, 400), 1.0);
    save(&mut window, "11-scale2.png", SIZE, 2.0);
    window.menu_item(24.0, 156.0);
    assert_eq!(window.wb().dialog(), Dialog::Export);
    save(&mut window, "06-export.png", SIZE, 1.0);
    window.plain(Key::Escape);
    assert!(!window.content.close_requested());
    save(&mut window, "07-question.png", SIZE, 1.0);
    window.plain(Key::Escape);
}
