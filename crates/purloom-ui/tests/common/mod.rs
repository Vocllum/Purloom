#![allow(dead_code)]

use purloom_gfx::Color;
use purloom_ui::views::{
    ChannelView, ComponentView, DeviceChainView, DeviceView, ModulatorShape, ModulatorView,
    ParamView, Target,
};

fn param(label: &str, value: f32) -> ParamView {
    ParamView {
        label: label.to_owned(),
        value,
        default: 0.5,
        bipolar: false,
        modulation: None,
        display: format!("{value:.2}"),
    }
}

pub fn view(selected_modulator: Option<usize>) -> DeviceChainView {
    DeviceChainView {
        track: "Bass".to_owned(),
        color: Color::rgb(0x8E, 0x9B, 0x88),
        component: Some(ComponentView {
            name: "Night".to_owned(),
            variations: vec!["A".to_owned(), "B".to_owned()],
            selected: 1,
            morph: param("Morph", 0.4),
            macros: vec![param("Tone", 0.6), param("Motion", 0.3)],
        }),
        devices: vec![DeviceView {
            name: "Polysynth".to_owned(),
            kind: "Instrument".to_owned(),
            enabled: true,
            columns: 2,
            params: vec![param("Shape", 0.2), param("Cutoff", 0.5)],
        }],
        modulators: vec![
            ModulatorView {
                name: "LFO 1".to_owned(),
                detail: "Sine".to_owned(),
                shape: ModulatorShape::Sine,
                targets: vec![
                    Target::Param {
                        device: 0,
                        param: 1,
                    },
                    Target::Morph,
                    Target::Param {
                        device: 3,
                        param: 0,
                    },
                ],
            },
            ModulatorView {
                name: "Env 2".to_owned(),
                detail: "ADSR".to_owned(),
                shape: ModulatorShape::Envelope,
                targets: vec![Target::Macro(1)],
            },
        ],
        selected_modulator,
        channel: ChannelView {
            volume: 0.7,
            volume_default: 0.75,
            volume_display: "-4.5 dB".to_owned(),
            pan: param("Pan", 0.5),
            meter_db: [-12.0, -10.0],
        },
    }
}

pub struct SplitMix64(pub u64);

impl SplitMix64 {
    pub fn word(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    pub fn below(&mut self, bound: usize) -> usize {
        (self.word() % bound as u64) as usize
    }
}
