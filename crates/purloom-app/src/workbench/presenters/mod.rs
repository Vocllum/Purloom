pub(super) mod arrangement;
pub(super) mod commercial;
pub(super) mod detail;
pub(super) mod shell;
pub(super) mod transport;

pub(super) use detail::DetailState;

use purloom_core::AssetId;
use purloom_ui::waveform::ColumnCache;

use super::view::WaveSource;
use crate::studio::Studio;
use crate::waveforms::PyramidState;

pub(super) struct Waves<'a> {
    pub(super) studio: &'a Studio,
    pub(super) cache: &'a mut ColumnCache,
}

impl WaveSource for Waves<'_> {
    fn state(&self, asset: AssetId) -> Option<PyramidState> {
        self.studio.waveform_state(asset).cloned()
    }

    fn cache(&mut self) -> &mut ColumnCache {
        self.cache
    }
}
