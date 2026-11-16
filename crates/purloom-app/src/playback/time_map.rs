use purloom_core::{RateMap, TempoMap, Tick};

pub struct TimeMap {
    tempo: TempoMap,
    rate: Option<u32>,
    map: Option<RateMap>,
    rebuilds: u64,
}

impl TimeMap {
    pub fn new(tempo: TempoMap) -> Self {
        Self {
            tempo,
            rate: None,
            map: None,
            rebuilds: 0,
        }
    }

    pub fn rate(&self) -> Option<u32> {
        self.rate
    }

    pub fn rebuilds(&self) -> u64 {
        self.rebuilds
    }

    /// True when the cached map was rebuilt.
    pub fn set_rate(&mut self, rate: Option<u32>) -> bool {
        self.rate = rate;
        self.ensure()
    }

    /// True when the tempo map differs from the cached one, whether or not a rate is known.
    pub fn set_tempo(&mut self, tempo: &TempoMap) -> bool {
        let changed = self.tempo != *tempo;
        if changed {
            self.tempo = tempo.clone();
            self.map = None;
            self.ensure();
        }
        changed
    }

    pub fn frame_at(&self, tick: Tick) -> Option<i64> {
        self.current().map(|map| map.frame_at(tick))
    }

    pub fn tick_at(&self, frame: i64) -> Option<Tick> {
        self.current().map(|map| map.tick_at(frame))
    }

    fn current(&self) -> Option<&RateMap> {
        self.rate.and(self.map.as_ref())
    }

    fn ensure(&mut self) -> bool {
        let Some(rate) = self.rate else {
            return false;
        };
        if self.map.as_ref().is_some_and(|map| map.rate() == rate) {
            return false;
        }
        self.map = self.tempo.at_rate(rate).ok();
        self.rebuilds += 1;
        true
    }
}
