//! Purloom Studio application stub; windowing and rendering are planned.

/// The application version from the package manifest.
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-app");
    }
}
