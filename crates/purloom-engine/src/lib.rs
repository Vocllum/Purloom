//! Realtime mixer and snapshot exchange stub.

#[cfg(windows)]
pub mod wasapi {
    //! Windows-only WASAPI output stub.
}

#[cfg(test)]
mod tests {
    #[test]
    fn crate_name_matches_manifest() {
        assert_eq!(env!("CARGO_PKG_NAME"), "purloom-engine");
    }
}
