mod common;

use std::alloc::{GlobalAlloc, Layout, System};
use std::fs::{self, File};
use std::io::{BufWriter, Write};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Mutex, MutexGuard, PoisonError};

use common::{header_only, Encoding, TestDirectory, WavBuilder};
use purloom_audio_io::{import_wav, Error, WavReader};

struct Counting;

static LIVE: AtomicUsize = AtomicUsize::new(0);
static PEAK: AtomicUsize = AtomicUsize::new(0);

// SAFETY: forwards every call to the system allocator unchanged; only bookkeeping is added.
unsafe impl GlobalAlloc for Counting {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        // SAFETY: same layout contract as the caller's.
        let pointer = unsafe { System.alloc(layout) };
        if !pointer.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn alloc_zeroed(&self, layout: Layout) -> *mut u8 {
        // SAFETY: same layout contract as the caller's.
        let pointer = unsafe { System.alloc_zeroed(layout) };
        if !pointer.is_null() {
            let live = LIVE.fetch_add(layout.size(), Ordering::Relaxed) + layout.size();
            PEAK.fetch_max(live, Ordering::Relaxed);
        }
        pointer
    }

    unsafe fn dealloc(&self, pointer: *mut u8, layout: Layout) {
        // SAFETY: `pointer` came from `alloc` above with this layout.
        unsafe { System.dealloc(pointer, layout) };
        LIVE.fetch_sub(layout.size(), Ordering::Relaxed);
    }
}

#[global_allocator]
static ALLOCATOR: Counting = Counting;

const FILE_BYTES: usize = 64 * 1024 * 1024;
const HEAP_LIMIT: usize = 16 * 1024 * 1024;
const SMALL_HEAP_LIMIT: usize = 1024 * 1024;

static EXCLUSIVE: Mutex<()> = Mutex::new(());

fn exclusive() -> MutexGuard<'static, ()> {
    EXCLUSIVE.lock().unwrap_or_else(PoisonError::into_inner)
}

#[test]
fn heap_stays_bounded_for_large_files_and_forged_chunk_sizes() {
    let _exclusive = exclusive();
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("long.wav");
    let builder = WavBuilder::new(2, 96_000, Encoding::Float32);
    let frames = FILE_BYTES / 8;
    {
        let mut header = builder.build(&[]);
        let data_bytes = (frames * 8) as u32;
        let riff_size = (header.len() - 8) as u32 + data_bytes;
        header[4..8].copy_from_slice(&riff_size.to_le_bytes());
        let data_size_at = header.len() - 4;
        header[data_size_at..].copy_from_slice(&data_bytes.to_le_bytes());
        let mut file = BufWriter::new(File::create(&source).unwrap());
        file.write_all(&header).unwrap();
        let mut block = Vec::with_capacity(8 * 4_096);
        for frame in 0..frames {
            let value = ((frame % 97) as f32 / 48.0) - 1.0;
            block.extend_from_slice(&value.to_le_bytes());
            block.extend_from_slice(&(-value).to_le_bytes());
            if block.len() == block.capacity() {
                file.write_all(&block).unwrap();
                block.clear();
            }
        }
        file.write_all(&block).unwrap();
        file.flush().unwrap();
    }

    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let imported = import_wav(project_dir.path(), &source).unwrap();
    let peak = PEAK.load(Ordering::Relaxed) - baseline;

    assert_eq!(imported.frames as usize, frames);
    assert_eq!(imported.sample_rate, 96_000);
    assert!(
        peak < HEAP_LIMIT,
        "peak heap during import was {peak} bytes for a {FILE_BYTES}-byte file"
    );

    let mut forged = builder.build(&[]);
    forged[16..20].copy_from_slice(&0x7FFF_FFF0u32.to_le_bytes());
    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let result = WavReader::new(forged.as_slice());
    let peak = PEAK.load(Ordering::Relaxed) - baseline;
    assert!(matches!(result, Err(Error::Malformed(_))), "{result:?}");
    assert!(
        peak < SMALL_HEAP_LIMIT,
        "a forged fmt size made the header parser allocate {peak} bytes"
    );
}

fn assert_import_rejects_cheaply(bytes: &[u8], is_expected: fn(&Error) -> bool) {
    let _exclusive = exclusive();
    let sources = TestDirectory::new();
    let project_dir = TestDirectory::new();
    let source = sources.path().join("hostile.wav");
    fs::write(&source, bytes).unwrap();

    let baseline = LIVE.load(Ordering::Relaxed);
    PEAK.store(baseline, Ordering::Relaxed);
    let result = import_wav(project_dir.path(), &source);
    let peak = PEAK.load(Ordering::Relaxed) - baseline;

    assert!(
        matches!(&result, Err(error) if is_expected(error)),
        "{result:?}"
    );
    assert!(
        peak < SMALL_HEAP_LIMIT,
        "a rejected header made import_wav allocate {peak} bytes"
    );
    assert!(
        !project_dir.path().join("media").exists(),
        "a rejected header created the media folder"
    );
}

fn is_unsupported_rate(error: &Error) -> bool {
    matches!(error, Error::UnsupportedSampleRate { .. })
}

#[test]
fn a_one_hertz_header_is_rejected_before_any_buffer_is_created() {
    assert_import_rejects_cheaply(&header_only(1, 1), is_unsupported_rate);
}

#[test]
fn a_header_claiming_u32_max_hertz_is_rejected_before_any_buffer_is_created() {
    assert_import_rejects_cheaply(&header_only(1, u32::MAX), is_unsupported_rate);
}

fn is_unsupported_channel_count(error: &Error) -> bool {
    matches!(error, Error::UnsupportedChannelCount { .. })
}

#[test]
fn a_32767_channel_header_at_48_khz_is_rejected_before_any_buffer_is_created() {
    assert_import_rejects_cheaply(&header_only(32_767, 48_000), is_unsupported_channel_count);
}

#[test]
fn a_32767_channel_header_at_44_1_khz_is_rejected_before_any_buffer_is_created() {
    assert_import_rejects_cheaply(&header_only(32_767, 44_100), is_unsupported_channel_count);
}
