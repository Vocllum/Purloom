mod common;
#[path = "common/open.rs"]
mod open;

use std::collections::BTreeMap;

use open::open_from_string;
use purloom_core::{save_to_string, Command, ModuleKind, ParamKey, Project, TrackId, TrackMix};

struct SplitMix64(u64);

impl SplitMix64 {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut value = self.0;
        value = (value ^ (value >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        value = (value ^ (value >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        value ^ (value >> 31)
    }

    fn unit_f64(&mut self) -> f64 {
        (self.next() >> 11) as f64 / (1_u64 << 53) as f64
    }

    fn wide_f64(&mut self) -> f64 {
        let exponent = 0x3b0 + self.next() % 0x4f;
        f64::from_bits((exponent << 52) | (self.next() & ((1 << 52) - 1)))
    }

    fn wide_f32(&mut self) -> f32 {
        let exponent = 0x60 + (self.next() % 0x1f) as u32;
        f32::from_bits((exponent << 23) | (self.next() as u32 & ((1 << 23) - 1)))
    }
}

fn param_values(random: &mut SplitMix64) -> Vec<f64> {
    let mut values = vec![
        0.0,
        1.0,
        0.1,
        0.2 + 0.1,
        1.0 / 3.0,
        2.0 / 3.0,
        std::f64::consts::FRAC_1_SQRT_2,
        0.30000000000000004,
        0.9999999999999999,
        1e-300_f64.max(2.2250738585072014e-308),
        f64::EPSILON,
    ];
    for _ in 0..5_000 {
        values.push(random.unit_f64());
    }
    for _ in 0..5_000 {
        values.push(random.wide_f64());
    }
    values
}

fn mix_values(random: &mut SplitMix64) -> Vec<(f32, f32)> {
    let mut values = vec![
        (0.1, -0.1),
        (1.0 / 3.0, 2.0 / 3.0),
        (4.0, -1.0),
        (3.9999998, 0.99999994),
        (0.0, 0.0),
        (f32::EPSILON, -f32::EPSILON),
    ];
    for _ in 0..1_500 {
        let gain = (random.unit_f64() * 4.0) as f32;
        let pan = (random.unit_f64() * 2.0 - 1.0) as f32;
        values.push((gain.min(4.0), pan.clamp(-1.0, 1.0)));
    }
    for _ in 0..1_500 {
        let gain = random.wide_f32().min(4.0);
        let pan = random.wide_f32().min(1.0);
        values.push((gain, if random.next() & 1 == 0 { pan } else { -pan }));
    }
    values
}

fn project_with(params: &[f64], mixes: &[(f32, f32)]) -> Project {
    let mut project = Project::new();
    let carrier = TrackId(project.next_id());
    project
        .apply(Command::AddTrack {
            name: "Carrier".into(),
        })
        .unwrap();
    for (index, chunk) in params.chunks(1_000).enumerate() {
        project
            .apply(Command::AddDevice {
                track: carrier,
                position: index,
                kind: ModuleKind::new("probe").unwrap(),
                module_version: 1,
                enabled: true,
                params: chunk
                    .iter()
                    .enumerate()
                    .map(|(key, value)| (ParamKey::new(format!("p{key:04}")).unwrap(), *value))
                    .collect::<BTreeMap<_, _>>(),
            })
            .unwrap();
    }
    for (gain, pan) in mixes {
        let id = TrackId(project.next_id());
        project
            .apply(Command::AddTrack {
                name: format!("Mix {}", id.0),
            })
            .unwrap();
        project
            .apply(Command::SetTrackMix {
                id,
                mix: TrackMix {
                    gain: *gain,
                    pan: *pan,
                    mute: false,
                    solo: false,
                },
            })
            .unwrap();
    }
    project
}

#[test]
fn f64_params_and_f32_mix_values_survive_save_and_load_bit_for_bit() {
    let mut random = SplitMix64(0x5eed_f10a_7000_0001);
    let params = param_values(&mut random);
    let mixes = mix_values(&mut random);
    let project = project_with(&params, &mixes);
    let bytes = save_to_string(&project);

    let loaded = open_from_string(&bytes).unwrap();

    assert_eq!(save_to_string(&loaded), bytes);
    assert_eq!(loaded, project);
    let stored: Vec<f64> = loaded.tracks()[0]
        .devices
        .iter()
        .flat_map(|device| device.params.values().copied())
        .collect();
    assert_eq!(stored.len(), params.len());
    let mut expected = params.clone();
    let mut actual = stored;
    expected.sort_by(f64::total_cmp);
    actual.sort_by(f64::total_cmp);
    assert!(expected
        .iter()
        .zip(&actual)
        .all(|(left, right)| left.to_bits() == right.to_bits()));
    for (track, (gain, pan)) in loaded.tracks()[1..].iter().zip(&mixes) {
        assert_eq!(track.mix.gain.to_bits(), (*gain + 0.0).to_bits());
        assert_eq!(track.mix.pan.to_bits(), (*pan + 0.0).to_bits());
    }
}
