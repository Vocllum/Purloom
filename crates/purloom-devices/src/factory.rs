#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Template {
    pub kind: &'static str,
    pub version: u32,
    pub json: &'static str,
}

pub const TEMPLATES: &[Template] = &[];
