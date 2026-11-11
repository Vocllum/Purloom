#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-audio-io");
    }
}
