use super::{StretchCache, StretchFailure, CACHE_BYTES, CACHE_ENTRIES};
use crate::{ContentDigest, Pcm};
use std::sync::{Arc, Weak};

pub(super) struct Entry {
    source: Weak<Pcm>,
    rendered: Weak<Pcm>,
    bytes: u64,
    work: u64,
}

impl StretchCache {
    pub(super) fn make_room(&mut self, bytes: u64) -> Result<(), StretchFailure> {
        if bytes > CACHE_BYTES {
            return Err(StretchFailure::PcmBudget {
                needed: bytes,
                limit: CACHE_BYTES,
            });
        }
        let full = |cache: &Self| {
            cache.bytes + bytes > CACHE_BYTES
                || cache.entries.len() + cache.launcher.len() >= CACHE_ENTRIES
        };
        if full(self) {
            self.launcher.retain(|_, entry| {
                if entry.rendered.strong_count() != 0 {
                    return true;
                }
                self.bytes -= entry.bytes;
                false
            });
        }
        while full(self) {
            let unused = self
                .entries
                .iter()
                .position(|e| Arc::strong_count(&e.output) == 1);
            let Some(entry) = unused.and_then(|i| self.entries.remove(i)) else {
                return Err(StretchFailure::CacheBusy);
            };
            self.bytes -= entry.output.samples.len() as u64 * 4;
        }
        Ok(())
    }

    pub(crate) fn launcher_warp_pcm(
        &mut self,
        source: &Arc<Pcm>,
        key: ContentDigest,
        frames: u64,
        render: impl FnOnce() -> Result<(Pcm, u64), StretchFailure>,
    ) -> Result<(Arc<Pcm>, u64), StretchFailure> {
        let bytes = frames.saturating_mul(8);
        let key = (Arc::as_ptr(source) as usize, key);
        if let Some(entry) = self.launcher.get(&key) {
            if entry.bytes != bytes || !std::ptr::eq(entry.source.as_ptr(), Arc::as_ptr(source)) {
                return Err(StretchFailure::InvalidPcm);
            }
            if let Some(pcm) = entry.rendered.upgrade() {
                return Ok((pcm, entry.work));
            }
            if let Some(stale) = self.launcher.remove(&key) {
                self.bytes -= stale.bytes;
            }
        }
        self.make_room(bytes)?;
        let (pcm, work) = render()?;
        if pcm.channels != 2 || pcm.frames != frames || pcm.samples.len() as u64 != frames * 2 {
            return Err(StretchFailure::InvalidPcm);
        }
        let output = Arc::new(pcm);
        self.launcher.insert(
            key,
            Entry {
                source: Arc::downgrade(source),
                rendered: Arc::downgrade(&output),
                bytes,
                work,
            },
        );
        self.bytes += bytes;
        Ok((output, work))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::StretchMap;
    fn pcm() -> Pcm {
        Pcm::new(2, vec![0.125; 16].into_boxed_slice()).unwrap()
    }

    #[test]
    fn stale_sources_do_not_evict_a_live_render_or_pin_its_samples() {
        let mut cache = StretchCache::default();
        let source = Arc::new(pcm());
        let stale = Arc::downgrade(&source);
        let key = ContentDigest::from_bytes(b"render");
        let (live, _) = cache
            .launcher_warp_pcm(&source, key, 8, || Ok((pcm(), 123)))
            .unwrap();
        let result = Arc::downgrade(&live);
        assert_eq!(
            cache
                .launcher_warp_pcm(&source, key, 8, || panic!())
                .unwrap()
                .1,
            123
        );
        drop(source);
        assert!(stale.upgrade().is_none());
        assert_eq!(cache.make_room(CACHE_BYTES), Err(StretchFailure::CacheBusy));
        drop(live);
        assert!(result.upgrade().is_none());
        cache.make_room(CACHE_BYTES).unwrap();
        assert_eq!(cache.bytes, 0);
        assert!(cache.launcher.is_empty());
    }

    #[test]
    fn failed_or_unaffordable_render_leaves_no_cache_charge() {
        let mut cache = StretchCache::default();
        let source = Arc::new(pcm());
        let key = ContentDigest::from_bytes(b"render");
        assert!(matches!(
            cache.launcher_warp_pcm(&source, key, u64::MAX, || panic!()),
            Err(StretchFailure::PcmBudget { .. })
        ));
        assert!(matches!(
            cache.launcher_warp_pcm(&source, key, 8, || Err(StretchFailure::Allocation)),
            Err(StretchFailure::Allocation)
        ));
        assert!(matches!(
            cache.launcher_warp_pcm(&source, key, 4, || Ok((pcm(), 0))),
            Err(StretchFailure::InvalidPcm)
        ));
        assert_eq!(cache.bytes, 0);
    }

    #[test]
    fn ordinary_stretch_and_warp_use_one_entry_limit_and_reclaim_inactive_samples() {
        let mut cache = StretchCache::default();
        let source = Arc::new(Pcm::new(1, vec![0.1; 1600].into_boxed_slice()).unwrap());
        let map = StretchMap::new(48_000, 0, 1600, Box::new([(0, 0), (2000, 80)])).unwrap();
        let regular = cache.get_or_build(&source, &map).unwrap();
        let mut held = Vec::new();
        for n in 1..CACHE_ENTRIES {
            let key = ContentDigest::from_bytes(&n.to_le_bytes());
            held.push(
                cache
                    .launcher_warp_pcm(&source, key, 8, || Ok((pcm(), 0)))
                    .unwrap()
                    .0,
            );
        }
        let key = ContentDigest::from_bytes(b"extra");
        assert_eq!(
            cache.launcher_warp_pcm(&source, key, 8, || panic!()),
            Err(StretchFailure::CacheBusy)
        );
        drop(regular);
        held.push(
            cache
                .launcher_warp_pcm(&source, key, 8, || Ok((pcm(), 0)))
                .unwrap()
                .0,
        );
        assert_eq!(cache.bytes, CACHE_ENTRIES as u64 * 64);
        assert_eq!(
            cache.get_or_build(&source, &map),
            Err(StretchFailure::CacheBusy)
        );
        held.pop();
        assert!(cache.get_or_build(&source, &map).is_ok());
        assert_eq!(cache.launcher.len(), CACHE_ENTRIES - 1);
    }
}
