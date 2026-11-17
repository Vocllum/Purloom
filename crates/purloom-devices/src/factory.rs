#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub kind: &'static str,
    pub version: u32,
    pub json: &'static str,
}

pub const TEMPLATES: &[Template] = &[Template {
    kind: "purloom.basic-synth",
    version: 1,
    json: include_str!("../factory/basic-synth-1.json"),
}];
