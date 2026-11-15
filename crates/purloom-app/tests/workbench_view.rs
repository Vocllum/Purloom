mod workbench_common;

use purloom_app::open_workbench;
use purloom_core::{ClipId, Tick};
use purloom_ui::views::{ClipLook, ClipView};
use workbench_common::{draw_workbench, palette, view_at, Doubles, Scratch, FIT, WIDTH};

fn row(clips: &[ClipView], row: usize) -> Vec<&ClipView> {
    clips.iter().filter(|clip| clip.track == row).collect()
}

fn end_at(clips: &[&ClipView], start: i64) -> Option<i64> {
    clips.iter().find(|c| c.start == start).map(|c| c.end)
}

#[test]
fn the_sample_project_view_matches_the_hand_computed_values() {
    let scratch = Scratch::sample("view");
    let workbench = open_workbench(scratch.path()).unwrap();
    let project = workbench.project();
    let view = view_at(project, &mut Doubles::new(), [0.0, FIT, WIDTH]);

    assert_eq!(view.tracks.len(), 3);
    for (index, track) in view.tracks.iter().enumerate() {
        assert_eq!(track.id, project.tracks()[index].id.0);
        assert_eq!(track.name, ["Drums", "Bass", "Lead"][index]);
        assert_eq!(track.gain, [1.0, 0.9, 0.7][index]);
        assert_eq!(track.pan, [0.0, -0.2, 0.4][index]);
        assert!(!track.mute && !track.solo && !track.selected);
        assert_eq!(track.color, palette()[(track.id % 5) as usize]);
    }

    assert_eq!(view.clips.len(), 88);
    for clip in &view.clips {
        assert_eq!((clip.look, clip.selected), (ClipLook::Normal, false));
        assert_eq!(project.clip_end(ClipId(clip.id)), Some(Tick(clip.end)));
    }
    let [drums, bass, lead] = [0, 1, 2].map(|index| row(&view.clips, index));
    assert_eq!([drums.len(), bass.len(), lead.len()], [32, 8, 48]);
    for (beat, clip) in drums.iter().enumerate() {
        assert_eq!(
            (clip.start, clip.name.as_str()),
            (beat as i64 * 960, "kick.wav")
        );
    }
    let notes = ["a", "a", "c", "a", "a", "a", "c", "a"];
    for (bar, clip) in bass.iter().enumerate() {
        assert_eq!(clip.start, bar as i64 * 3_840);
        assert_eq!(clip.name, format!("bass-{}.wav", notes[bar]));
    }
    let notes = ["e", "g", "a", "g"];
    for (step, clip) in lead.iter().enumerate() {
        assert_eq!(clip.start, 7_680 + 480 * step as i64);
        assert_eq!(clip.name, format!("lead-{}.wav", notes[step % 4]));
    }
    assert_eq!(
        [end_at(&drums, 0), end_at(&drums, 15_360)],
        [Some(480), Some(15_936)]
    );
    assert_eq!(end_at(&bass, 15_360), Some(17_280));
    assert_eq!(end_at(&lead, 7_680), Some(8_640));
    assert_eq!(end_at(&lead, 14_880), Some(15_936));
    assert_eq!(end_at(&lead, 30_240), Some(31_392));

    assert_eq!(view.meters.len(), 1);
    let meter = view.meters[0];
    assert_eq!(
        (meter.start, meter.beats_per_bar, meter.beat_ticks),
        (0, 4, 960)
    );
    assert_eq!(view.content_ticks, 31_392.0);
    assert_eq!((view.loop_range, view.loop_enabled), (None, false));
    assert_eq!((view.playhead, view.play_start), (None, 0));
    let step = |scale| view_at(project, &mut Doubles::new(), [0.0, scale, WIDTH]).grid_step;
    assert_eq!([view.grid_step, step(4.0), step(0.003)], [480, 15, 7_680]);
}

#[test]
fn drawing_the_sample_counts_the_lead_overlaps_a_naive_scan_finds() {
    let scratch = Scratch::sample("draw");
    let mut workbench = open_workbench(scratch.path()).unwrap();
    let output = draw_workbench(&mut workbench);
    assert_eq!(
        (output.layout.rows.width, output.clips.len()),
        (1_208.0, 88)
    );
    let view = view_at(workbench.project(), &mut Doubles::new(), [0.0, FIT, WIDTH]);
    let mut pairs = 0;
    for track in 0..3 {
        let clips = row(&view.clips, track);
        for (index, a) in clips.iter().enumerate() {
            let later = clips[index + 1..].iter();
            pairs += later.filter(|b| a.start < b.end && b.start < a.end).count();
        }
    }
    assert!(pairs > 0);
    assert_eq!(output.overlaps, pairs);
}
