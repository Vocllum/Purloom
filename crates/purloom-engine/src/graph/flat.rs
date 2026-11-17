pub const ROOT_AUDIO_IN: &str = "audio_in";
pub const ROOT_NOTES: &str = "notes";
pub const ROOT_AUDIO_OUT: &str = "audio_out";

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatKey {
    pub node: u64,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlatNode {
    pub id: u64,
    pub kind: String,
    pub version: u32,
    pub params: Vec<(String, f64)>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FlatEnd {
    pub node: Option<u64>,
    pub key: String,
}

#[derive(Clone, Debug, PartialEq)]
pub struct FlatWire {
    pub id: u64,
    pub from: FlatEnd,
    pub to: FlatEnd,
    pub amount: f32,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct FlatGraph {
    pub nodes: Vec<FlatNode>,
    pub wires: Vec<FlatWire>,
    pub aliases: Vec<(FlatKey, FlatKey)>,
}
