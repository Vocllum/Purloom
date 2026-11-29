use std::fmt;

pub type Result<T> = std::result::Result<T, InterchangeError>;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum InterchangeError {
    Io(String),
    ZipFormat(String),
    ZipSecurity(String),
    ZipBomb(String),
    XmlMalformed(String),
    XmlSecurity(String),
    SchemaValidation(String),
    DuplicateId(String),
    UnresolvedIdRef(String),
    SmfFormat(String),
    MalformedVlq(String),
    TickOverflow(String),
    SmpteRejected(String),
    MissingRunningStatus(String),
    UmpTruncated(String),
    UmpInvalid(String),
    MidiCiJson(String),
    UnsupportedFormat(String),
    AtomicExportFailed(String),
}

impl fmt::Display for InterchangeError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "I/O error: {msg}"),
            Self::ZipFormat(msg) => write!(f, "ZIP format error: {msg}"),
            Self::ZipSecurity(msg) => write!(f, "ZIP security gate rejected archive: {msg}"),
            Self::ZipBomb(msg) => write!(f, "ZIP size/ratio limit exceeded: {msg}"),
            Self::XmlMalformed(msg) => write!(f, "malformed XML: {msg}"),
            Self::XmlSecurity(msg) => write!(f, "XML security gate rejected document: {msg}"),
            Self::SchemaValidation(msg) => write!(f, "schema validation failed: {msg}"),
            Self::DuplicateId(msg) => write!(f, "duplicate XML id: {msg}"),
            Self::UnresolvedIdRef(msg) => write!(f, "unresolved XML IDREF: {msg}"),
            Self::SmfFormat(msg) => write!(f, "SMF format error: {msg}"),
            Self::MalformedVlq(msg) => {
                write!(f, "malformed SMF VLQ (>4 bytes or truncated): {msg}")
            }
            Self::TickOverflow(msg) => write!(f, "tick accumulator overflow: {msg}"),
            Self::SmpteRejected(msg) => write!(f, "SMPTE division rejected by policy: {msg}"),
            Self::MissingRunningStatus(msg) => {
                write!(
                    f,
                    "SMF data byte encountered without active running status: {msg}"
                )
            }
            Self::UmpTruncated(msg) => write!(f, "truncated MIDI 2.0 UMP packet: {msg}"),
            Self::UmpInvalid(msg) => write!(f, "invalid MIDI 2.0 UMP packet: {msg}"),
            Self::MidiCiJson(msg) => write!(f, "invalid MIDI-CI Property Exchange JSON: {msg}"),
            Self::UnsupportedFormat(msg) => write!(f, "unsupported interchange format: {msg}"),
            Self::AtomicExportFailed(msg) => write!(f, "atomic export failed: {msg}"),
        }
    }
}

impl std::error::Error for InterchangeError {}

impl From<std::io::Error> for InterchangeError {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err.to_string())
    }
}
