use std::sync::Arc;

use purloom_audio_io::Pcm;

#[test]
fn whole_mono_and_stereo_frames_are_accepted() {
    let mono = Pcm::new(1, vec![0.25, -0.5, 1.5].into_boxed_slice()).unwrap();
    assert_eq!((mono.channels, mono.frames), (1, 3));
    assert_eq!(&*mono.samples, [0.25, -0.5, 1.5]);

    let stereo = Pcm::new(2, vec![0.1, 0.2, 0.3, 0.4].into_boxed_slice()).unwrap();
    assert_eq!((stereo.channels, stereo.frames), (2, 2));
    assert_eq!(&*stereo.samples, [0.1, 0.2, 0.3, 0.4]);
}

#[test]
fn an_empty_buffer_is_zero_frames() {
    for channels in [1, 2] {
        let empty = Pcm::new(channels, Box::default()).unwrap();
        assert_eq!(
            (empty.channels, empty.frames, empty.samples.len()),
            (channels, 0, 0)
        );
    }
}

#[test]
fn other_channel_counts_and_partial_frames_are_refused() {
    for channels in [0u8, 3, 4, 8, 128, u8::MAX] {
        assert!(
            Pcm::new(channels, vec![0.0; 24].into_boxed_slice()).is_none(),
            "{channels}"
        );
    }
    assert!(Pcm::new(2, vec![0.0; 3].into_boxed_slice()).is_none());
    assert!(Pcm::new(2, vec![0.0; 1].into_boxed_slice()).is_none());
    assert!(Pcm::new(1, vec![0.0; 3].into_boxed_slice()).is_some());
}

#[test]
fn the_fields_are_public_and_the_value_is_shareable() {
    fn assert_thread_safe<T: Send + Sync>() {}
    assert_thread_safe::<Pcm>();
    let shared = Arc::new(Pcm {
        channels: 2,
        frames: 1,
        samples: Box::new([0.5, -0.5]),
    });
    assert_eq!(shared.clone(), shared);
    assert_eq!(Arc::strong_count(&shared), 1);
}

#[test]
fn debug_output_does_not_print_the_samples() {
    let pcm = Pcm::new(2, vec![0.123_456; 2_000_000].into_boxed_slice()).unwrap();
    let text = format!("{pcm:?}");
    assert!(text.len() < 200, "{}", text.len());
    assert!(text.contains("1000000"), "{text}");
}
