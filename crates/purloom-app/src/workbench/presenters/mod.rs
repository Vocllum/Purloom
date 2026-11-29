mod arrange;
mod arrangement;
mod devices;
mod editors;
mod mixer;
mod shell;
mod transport;

use purloom_core::AssetId;
use purloom_ui::waveform::ColumnCache;

pub(in crate::workbench) use editors::DetailState;

use crate::studio::Studio;
use crate::workbench::view::WaveSource;
use crate::PyramidState;

pub(in crate::workbench) struct Waves<'a> {
    pub(in crate::workbench) studio: &'a Studio,
    pub(in crate::workbench) cache: &'a mut ColumnCache,
}

impl WaveSource for Waves<'_> {
    fn state(&self, asset: AssetId) -> Option<PyramidState> {
        self.studio.waveform_state(asset).cloned()
    }

    fn cache(&mut self) -> &mut ColumnCache {
        self.cache
    }
}
