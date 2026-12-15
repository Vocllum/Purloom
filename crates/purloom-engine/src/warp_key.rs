use crate::warp_player::{ClipWarpSource, WarpLoop, WarpMode, WarpedAudioPlayer};

#[derive(Clone, Copy, PartialEq)]
pub(crate) struct WarpKey {
    source_start: u64,
    source_frames: u64,
    reverse: bool,
    sample_rate: u32,
    map_source_frames: u64,
    nominal_bpm: f64,
    playback_bpm: f64,
    algorithm: WarpMode,
    pitch_semitones: f32,
    loop_region: Option<WarpLoop>,
    player_gain: f32,
    anchors: [u8; 32],
}

impl WarpKey {
    /// Built on the control thread; real-time matching never scans the anchor table.
    pub(crate) fn new(player: &WarpedAudioPlayer<ClipWarpSource>, anchors: [u8; 32]) -> Self {
        let source = player.source();
        let map = player.warp_map();
        Self {
            source_start: source.start,
            source_frames: source.frames,
            reverse: source.reverse,
            sample_rate: map.sample_rate(),
            map_source_frames: map.source_frames(),
            nominal_bpm: map.nominal_bpm(),
            playback_bpm: player.tempo_bpm(),
            algorithm: player.mode(),
            pitch_semitones: player.pitch_semitones(),
            loop_region: player.loop_region(),
            player_gain: player.gain(),
            anchors,
        }
    }

    /// The caller separately checks the PCM Arc identity and contiguous transport position.
    pub(crate) fn compatible(&self, other: &Self) -> bool {
        self == other
    }
}
