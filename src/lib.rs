#![doc = include_str!("../README.md")]
#![deny(missing_docs)]
#[cfg(all(any(feature = "http2", feature = "http3"), not(feature = "rust-tls")))]
compile_error!("http2 and http3 requires rust-tls!");
#[cfg(all(
    feature = "__rustls_graviola",
    not(any(target_arch = "x86_64", target_arch = "aarch64"))
))]
compile_error!("graviola is only supported on x86_64 and aarch64!");
#[cfg(all(
    feature = "__rustls_symcrypt",
    not(any(
        all(target_os = "windows", target_arch = "x86_64", target_env = "msvc"),
        all(target_os = "windows", target_arch = "aarch64", target_env = "msvc"),
        all(target_os = "linux", target_arch = "x86_64", target_env = "gnu"),
        all(target_os = "linux", target_arch = "aarch64", target_env = "gnu"),
    ))
))]
compile_error!(
    "symcrypt is only supported on x86_64/aarch64 Windows MSVC and x86_64/aarch64 Linux GNU targets"
);

/// Hook module
pub mod hook;
/// Host module
pub mod host;
/// IO module
pub mod io;
/// Listener module
pub mod listener;
/// Runtime module
pub mod rt;
/// Service module
pub(crate) mod service;
/// Tests module
#[cfg(test)]
mod tests;
/// TLS module
mod tls;

pub use crate::rt::Vetis;
pub use vetis::{
    VetisFutureResult, VetisHosts, VetisResult,
    base::VetisServer,
    errors,
    listener::{Listener as VetisListener, ListenerConfig},
    request::Request,
    response::Response,
    security::{Tls, TlsConfig},
    server::ServerConfig,
};
