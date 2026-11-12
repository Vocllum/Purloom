use purloom_audio_io::{Dither, OutputFormat};

/// 16-bit stereo PCM WAV bytes without dither; panics on a partial frame, a rate outside 8-192 kHz or more than 4 GiB of audio.
pub fn encode_wav(interleaved: &[f32], sample_rate: u32) -> Vec<u8> {
    purloom_audio_io::encode_wav(
        interleaved,
        2,
        sample_rate,
        OutputFormat::Pcm16,
        Dither::None,
    )
    .unwrap_or_else(|error| panic!("cannot encode the WAV file: {error}"))
}
