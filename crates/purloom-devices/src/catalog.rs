use std::collections::BTreeMap;

use crate::factory::TEMPLATES;

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum FactoryCategory {
    Instrument,
    Effect,
    Modulator,
    Utility,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FactoryDeviceMeta {
    pub kind: &'static str,
    pub version: u32,
    pub name: &'static str,
    pub category: FactoryCategory,
    pub short_tag: &'static str,
    pub subtitle: &'static str,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FactoryPresetSummary {
    pub name: String,
    pub values: BTreeMap<String, f32>,
}

const META: &[FactoryDeviceMeta] = &[
    // 14 Factory Suites
    FactoryDeviceMeta {
        kind: "purloom.basic-synth",
        version: 1,
        name: "Basic Synth",
        category: FactoryCategory::Instrument,
        short_tag: "SYNTH",
        subtitle: "Polyphonic Subtractive Synthesizer",
    },
    FactoryDeviceMeta {
        kind: "purloom.drum-kit",
        version: 1,
        name: "Drum Kit",
        category: FactoryCategory::Instrument,
        short_tag: "DRUMS",
        subtitle: "Multi-Layer Sampled Drum Kit",
    },
    FactoryDeviceMeta {
        kind: "purloom.mod-matrix-voice",
        version: 1,
        name: "Mod Matrix Voice",
        category: FactoryCategory::Instrument,
        short_tag: "MOD",
        subtitle: "Modulation Matrix Subtractive Voice",
    },
    FactoryDeviceMeta {
        kind: "purloom.audio-rate-fm",
        version: 1,
        name: "Audio-Rate FM",
        category: FactoryCategory::Instrument,
        short_tag: "FM",
        subtitle: "2-Operator Audio-Rate FM Voice",
    },
    FactoryDeviceMeta {
        kind: "purloom.wavetable-synth",
        version: 1,
        name: "Wavetable Synth",
        category: FactoryCategory::Instrument,
        short_tag: "WT",
        subtitle: "Unison Morphing Wavetable Synth",
    },
    FactoryDeviceMeta {
        kind: "purloom.fm-synth",
        version: 1,
        name: "FM Synth",
        category: FactoryCategory::Instrument,
        short_tag: "FM4",
        subtitle: "4-Operator Algorithmic FM Synth",
    },
    FactoryDeviceMeta {
        kind: "purloom.drum-machine",
        version: 1,
        name: "Drum Machine",
        category: FactoryCategory::Instrument,
        short_tag: "808",
        subtitle: "Synthesized 8-Pad Drum Machine",
    },
    FactoryDeviceMeta {
        kind: "purloom.gain-effect",
        version: 1,
        name: "Gain",
        category: FactoryCategory::Effect,
        short_tag: "GAIN",
        subtitle: "Clean Stereo Gain Utility",
    },
    FactoryDeviceMeta {
        kind: "purloom.peak-eq",
        version: 1,
        name: "Peak EQ",
        category: FactoryCategory::Effect,
        short_tag: "EQ",
        subtitle: "Parametric Peaking Equalizer",
    },
    FactoryDeviceMeta {
        kind: "purloom.feedback-echo",
        version: 1,
        name: "Feedback Echo",
        category: FactoryCategory::Effect,
        short_tag: "ECHO",
        subtitle: "Filtered Feedback Delay",
    },
    FactoryDeviceMeta {
        kind: "purloom.reverb",
        version: 1,
        name: "Reverb",
        category: FactoryCategory::Effect,
        short_tag: "VERB",
        subtitle: "Stereo FDN Algorithmic Reverb",
    },
    FactoryDeviceMeta {
        kind: "purloom.delay",
        version: 1,
        name: "Delay",
        category: FactoryCategory::Effect,
        short_tag: "DLY",
        subtitle: "Tempo-Synced Ping-Pong Delay",
    },
    FactoryDeviceMeta {
        kind: "purloom.compressor",
        version: 1,
        name: "Compressor",
        category: FactoryCategory::Effect,
        short_tag: "COMP",
        subtitle: "Soft-Knee Dynamics Compressor",
    },
    FactoryDeviceMeta {
        kind: "purloom.chorus",
        version: 1,
        name: "Chorus",
        category: FactoryCategory::Effect,
        short_tag: "CHR",
        subtitle: "Stereo Chorus & Flanger",
    },
    // Builtin leaf effects & instruments
    FactoryDeviceMeta {
        kind: "purloom.gain",
        version: 1,
        name: "Gain",
        category: FactoryCategory::Effect,
        short_tag: "GAIN",
        subtitle: "Gain Node",
    },
    FactoryDeviceMeta {
        kind: "purloom.peq",
        version: 1,
        name: "Peak EQ",
        category: FactoryCategory::Effect,
        short_tag: "EQ",
        subtitle: "Peaking EQ Node",
    },
    FactoryDeviceMeta {
        kind: "purloom.feedback_delay",
        version: 1,
        name: "Feedback Delay",
        category: FactoryCategory::Effect,
        short_tag: "DLY",
        subtitle: "Cycle-Cut Delay Node",
    },
    FactoryDeviceMeta {
        kind: "purloom.osc",
        version: 1,
        name: "Oscillator",
        category: FactoryCategory::Instrument,
        short_tag: "OSC",
        subtitle: "PolyBLEP Oscillator",
    },
    FactoryDeviceMeta {
        kind: "purloom.wavetable-osc",
        version: 1,
        name: "Wavetable Osc",
        category: FactoryCategory::Instrument,
        short_tag: "WT",
        subtitle: "Unison Wavetable Oscillator",
    },
    FactoryDeviceMeta {
        kind: "purloom.fm-voice",
        version: 1,
        name: "FM Voice",
        category: FactoryCategory::Instrument,
        short_tag: "FM",
        subtitle: "4-Operator FM Voice",
    },
    FactoryDeviceMeta {
        kind: "purloom.drum-pad-bank",
        version: 1,
        name: "Drum Pad Bank",
        category: FactoryCategory::Instrument,
        short_tag: "PADS",
        subtitle: "Drum Pad Bank",
    },
    FactoryDeviceMeta {
        kind: "purloom.sampler",
        version: 1,
        name: "Sampler",
        category: FactoryCategory::Instrument,
        short_tag: "SMPL",
        subtitle: "Sample Playback Voice",
    },
    FactoryDeviceMeta {
        kind: "purloom.lowpass",
        version: 1,
        name: "Lowpass Filter",
        category: FactoryCategory::Effect,
        short_tag: "LPF",
        subtitle: "Resonant Lowpass Filter",
    },
    // Modulators
    FactoryDeviceMeta {
        kind: "purloom.lfo",
        version: 1,
        name: "LFO",
        category: FactoryCategory::Modulator,
        short_tag: "LFO",
        subtitle: "Low-Frequency Oscillator",
    },
    FactoryDeviceMeta {
        kind: "purloom.random",
        version: 1,
        name: "Random",
        category: FactoryCategory::Modulator,
        short_tag: "RND",
        subtitle: "Stepped & Smooth Random Modulator",
    },
    FactoryDeviceMeta {
        kind: "purloom.step",
        version: 1,
        name: "Step Sequencer",
        category: FactoryCategory::Modulator,
        short_tag: "STEP",
        subtitle: "Multi-Step Modulation Sequencer",
    },
    FactoryDeviceMeta {
        kind: "purloom.macro",
        version: 1,
        name: "Macro",
        category: FactoryCategory::Modulator,
        short_tag: "MAC",
        subtitle: "Macro Control Source",
    },
    FactoryDeviceMeta {
        kind: "purloom.follower",
        version: 1,
        name: "Envelope Follower",
        category: FactoryCategory::Modulator,
        short_tag: "ENV",
        subtitle: "Audio Envelope Follower",
    },
    FactoryDeviceMeta {
        kind: "purloom.adsr",
        version: 1,
        name: "ADSR Envelope",
        category: FactoryCategory::Modulator,
        short_tag: "ADSR",
        subtitle: "ADSR Envelope Generator",
    },
    // Utilities
    FactoryDeviceMeta {
        kind: "purloom.note",
        version: 1,
        name: "Note Input",
        category: FactoryCategory::Utility,
        short_tag: "NOTE",
        subtitle: "Polyphonic Voice Allocator",
    },
    FactoryDeviceMeta {
        kind: "purloom.vca",
        version: 1,
        name: "VCA",
        category: FactoryCategory::Utility,
        short_tag: "VCA",
        subtitle: "Voltage-Controlled Amplifier",
    },
    FactoryDeviceMeta {
        kind: "purloom.math",
        version: 1,
        name: "Control Math",
        category: FactoryCategory::Utility,
        short_tag: "MATH",
        subtitle: "Control-Rate Math Combiner",
    },
    FactoryDeviceMeta {
        kind: "purloom.audio-math",
        version: 1,
        name: "Audio Math",
        category: FactoryCategory::Utility,
        short_tag: "AMTH",
        subtitle: "Audio-Rate Math Combiner",
    },
    FactoryDeviceMeta {
        kind: "purloom.voice-sum",
        version: 1,
        name: "Voice Sum",
        category: FactoryCategory::Utility,
        short_tag: "SUM",
        subtitle: "Mono-to-Stereo Voice Summer",
    },
    FactoryDeviceMeta {
        kind: "purloom.stereo-voice-sum",
        version: 1,
        name: "Stereo Voice Sum",
        category: FactoryCategory::Utility,
        short_tag: "SSUM",
        subtitle: "Stereo Voice Summer",
    },
];

pub fn all_factory_device_meta() -> &'static [FactoryDeviceMeta] {
    META
}

pub fn factory_device_meta(kind: &str) -> Option<&'static FactoryDeviceMeta> {
    META.iter().find(|meta| meta.kind == kind)
}

pub fn factory_presets(kind: &str) -> Vec<FactoryPresetSummary> {
    let Some(tpl) = TEMPLATES.iter().find(|t| t.kind == kind) else {
        return Vec::new();
    };
    parse_suite_presets(tpl.json)
}

pub fn resolve_preset_params(kind: &str, preset_name: &str) -> Option<BTreeMap<String, f32>> {
    factory_presets(kind)
        .into_iter()
        .find(|preset| preset.name == preset_name)
        .map(|preset| preset.values)
}

fn parse_suite_presets(json: &str) -> Vec<FactoryPresetSummary> {
    let bytes = json.as_bytes();
    let Some(pos) = find_top_suite_presets_array(bytes) else {
        return Vec::new();
    };
    let mut i = pos;
    skip_ws(bytes, &mut i);
    if i >= bytes.len() || bytes[i] != b'[' {
        return Vec::new();
    }
    i += 1;
    let mut presets = Vec::new();
    loop {
        skip_ws(bytes, &mut i);
        if i >= bytes.len() || bytes[i] == b']' {
            break;
        }
        if bytes[i] == b',' {
            i += 1;
            continue;
        }
        if bytes[i] == b'{' {
            if let Some(preset) = parse_preset_obj(bytes, &mut i) {
                presets.push(preset);
            } else {
                break;
            }
        } else {
            break;
        }
    }
    presets
}

fn find_top_suite_presets_array(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    let mut depth = 0_usize;
    while i < bytes.len() {
        match bytes[i] {
            b'"' => {
                if let Some((key, next)) = parse_string(bytes, i) {
                    i = next;
                    skip_ws(bytes, &mut i);
                    if i < bytes.len() && bytes[i] == b':' {
                        i += 1;
                        if depth == 2 && key == "presets" {
                            return Some(i);
                        }
                    }
                    continue;
                }
                i += 1;
            }
            b'{' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b']' => {
                depth = depth.saturating_sub(1);
                i += 1;
            }
            _ => i += 1,
        }
    }
    None
}

fn parse_preset_obj(bytes: &[u8], i: &mut usize) -> Option<FactoryPresetSummary> {
    if *i >= bytes.len() || bytes[*i] != b'{' {
        return None;
    }
    *i += 1;
    let mut name = None;
    let mut values = BTreeMap::new();
    loop {
        skip_ws(bytes, i);
        if *i >= bytes.len() {
            return None;
        }
        if bytes[*i] == b'}' {
            *i += 1;
            break;
        }
        if bytes[*i] == b',' {
            *i += 1;
            continue;
        }
        let (key, next) = parse_string(bytes, *i)?;
        *i = next;
        skip_ws(bytes, i);
        if *i >= bytes.len() || bytes[*i] != b':' {
            return None;
        }
        *i += 1;
        skip_ws(bytes, i);
        if key == "name" {
            let (val, next) = parse_string(bytes, *i)?;
            *i = next;
            name = Some(val);
        } else if key == "values" {
            values = parse_values_map(bytes, i)?;
        } else {
            skip_value(bytes, i)?;
        }
    }
    Some(FactoryPresetSummary {
        name: name?,
        values,
    })
}

fn parse_values_map(bytes: &[u8], i: &mut usize) -> Option<BTreeMap<String, f32>> {
    if *i >= bytes.len() || bytes[*i] != b'{' {
        return None;
    }
    *i += 1;
    let mut map = BTreeMap::new();
    loop {
        skip_ws(bytes, i);
        if *i >= bytes.len() {
            return None;
        }
        if bytes[*i] == b'}' {
            *i += 1;
            break;
        }
        if bytes[*i] == b',' {
            *i += 1;
            continue;
        }
        let (k, next) = parse_string(bytes, *i)?;
        *i = next;
        skip_ws(bytes, i);
        if *i >= bytes.len() || bytes[*i] != b':' {
            return None;
        }
        *i += 1;
        skip_ws(bytes, i);
        let num = parse_f32(bytes, i)?;
        map.insert(k, num.clamp(0.0, 1.0));
    }
    Some(map)
}

fn skip_ws(bytes: &[u8], i: &mut usize) {
    while *i < bytes.len() && bytes[*i].is_ascii_whitespace() {
        *i += 1;
    }
}

fn parse_string(bytes: &[u8], start: usize) -> Option<(String, usize)> {
    if start >= bytes.len() || bytes[start] != b'"' {
        return None;
    }
    let mut i = start + 1;
    let mut out = String::new();
    while i < bytes.len() {
        let b = bytes[i];
        if b == b'"' {
            return Some((out, i + 1));
        }
        if b == b'\\' {
            i += 1;
            if i >= bytes.len() {
                return None;
            }
            let esc = match bytes[i] {
                b'"' => '"',
                b'\\' => '\\',
                b'/' => '/',
                b'n' => '\n',
                b'r' => '\r',
                b't' => '\t',
                other => other as char,
            };
            out.push(esc);
            i += 1;
        } else {
            let ch = std::str::from_utf8(&bytes[i..]).ok()?.chars().next()?;
            out.push(ch);
            i += ch.len_utf8();
        }
    }
    None
}

fn parse_f32(bytes: &[u8], i: &mut usize) -> Option<f32> {
    let start = *i;
    while *i < bytes.len()
        && (bytes[*i].is_ascii_digit() || matches!(bytes[*i], b'-' | b'+' | b'.' | b'e' | b'E'))
    {
        *i += 1;
    }
    let slice = std::str::from_utf8(&bytes[start..*i]).ok()?;
    let val: f32 = slice.parse().ok()?;
    val.is_finite().then_some(val)
}

fn skip_value(bytes: &[u8], i: &mut usize) -> Option<()> {
    skip_ws(bytes, i);
    if *i >= bytes.len() {
        return None;
    }
    match bytes[*i] {
        b'"' => {
            let (_, next) = parse_string(bytes, *i)?;
            *i = next;
            Some(())
        }
        b'{' | b'[' => {
            let mut depth = 0_usize;
            while *i < bytes.len() {
                match bytes[*i] {
                    b'"' => {
                        let (_, next) = parse_string(bytes, *i)?;
                        *i = next;
                        continue;
                    }
                    b'{' | b'[' => depth += 1,
                    b'}' | b']' => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            *i += 1;
                            return Some(());
                        }
                    }
                    _ => {}
                }
                *i += 1;
            }
            None
        }
        _ => {
            while *i < bytes.len()
                && !matches!(bytes[*i], b',' | b'}' | b']')
                && !bytes[*i].is_ascii_whitespace()
            {
                *i += 1;
            }
            Some(())
        }
    }
}
