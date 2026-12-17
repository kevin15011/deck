//! Host primitives shared by Linux x86-64 and macOS Apple Silicon.
pub mod child;
pub mod fs;
pub mod process;
pub mod sandbox;

#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
mod linux;
#[cfg(all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"))]
use linux as imp;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
mod macos;
#[cfg(all(target_os = "macos", target_arch = "aarch64"))]
use macos as imp;

#[cfg(not(any(
    all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
    all(target_os = "macos", target_arch = "aarch64")
)))]
compile_error!("Deck supports x86_64 Linux (GNU) and Apple Silicon macOS.");

pub use imp::{PLATFORM, SUN_PATH_MAX, catalog_key};

#[cfg(target_os = "linux")]
pub(crate) fn is_wsl() -> bool {
    std::env::var_os("WSL_DISTRO_NAME").is_some()
        || std::env::var_os("WSL_INTEROP").is_some()
        || std::fs::read_to_string("/proc/sys/kernel/osrelease")
            .is_ok_and(|release| release.to_ascii_lowercase().contains("microsoft"))
}

pub const fn release_target() -> &'static str {
    env!("DECK_BUILD_TARGET")
}

#[cfg(target_os = "macos")]
pub(crate) const UNSUPPORTED: &str = "This operation is not supported on macOS yet";
