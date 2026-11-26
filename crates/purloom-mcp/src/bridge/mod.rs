pub mod grant;
#[cfg(any(target_os = "linux", target_os = "macos"))]
pub mod pairing;
#[cfg(any(
    target_os = "macos",
    all(
        target_os = "linux",
        any(target_arch = "x86_64", target_arch = "aarch64")
    )
))]
pub mod socket;
