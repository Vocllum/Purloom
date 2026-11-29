pub mod host;
pub mod manifest;
pub mod sandbox;

pub use host::{discover_extension_dirs, BridgeAuditEntry, ExtensionRuntime};
pub use manifest::{
    is_external_capability, load_extension_from_dir, ExtensionCommandMode,
    ExtensionContributionKind, ExtensionManifest, ExtensionRecipeStep, LoadedExtensionManifest,
    ManifestCommand, ManifestError, ManifestFooterWidget, ManifestNote, ManifestPanel,
    ManifestTheme, DIGEST_SIDECAR_FILENAME, MANIFEST_FILENAME,
};
pub use sandbox::{ExtensionRecord, SandboxError, SandboxGate, SandboxOutcome};
