//! Cordis plugin bridge. The frontend and the native agent have distinct
//! entry points. Project selection and chat context come from the local host.
pub mod protocol;
#[cfg(target_arch = "wasm32")]
mod runtime;
