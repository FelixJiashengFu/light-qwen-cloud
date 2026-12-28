//! DeepSeek Harness client. All behavior, including slot and tab registration,
//! runs in Rust/Wasm. The release builder supplies only wasm-bindgen glue.
#[cfg(target_arch = "wasm32")]
mod binding;
#[cfg(any(target_arch = "wasm32", test))]
mod model;
#[cfg(target_arch = "wasm32")]
mod runtime;
#[cfg(any(target_arch = "wasm32", test))]
mod template;
#[cfg(target_arch = "wasm32")]
mod view;
