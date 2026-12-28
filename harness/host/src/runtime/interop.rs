//! Small Cordis/Node bindings. All callbacks and data transformations are
//! written in Rust. wasm-bindgen generates the import and CommonJS adapters.
use js_sys::{Array, Function, JSON, Promise, Reflect};
use serde_json::Value;
use wasm_bindgen::prelude::*;
use wasm_bindgen_futures::JsFuture;

pub type JsResult<T> = Result<T, JsValue>;

pub fn get(value: &JsValue, name: &str) -> JsValue {
    Reflect::get(value, &name.into()).unwrap_or(JsValue::UNDEFINED)
}
pub fn string(value: &JsValue, name: &str) -> String {
    get(value, name).as_string().unwrap_or_default()
}
pub fn set(value: &JsValue, name: &str, data: &JsValue) -> JsResult<()> {
    if Reflect::set(value, &name.into(), data)? {
        Ok(())
    } else {
        Err("Cannot register plugin property".into())
    }
}
pub fn call(target: &JsValue, name: &str, args: &[JsValue]) -> JsResult<JsValue> {
    let f = get(target, name)
        .dyn_into::<Function>()
        .map_err(|_| JsValue::from_str(&format!("Missing service method: {name}")))?;
    let args: Array = args.iter().collect();
    f.apply(target, &args)
}
pub fn object(value: &Value) -> JsResult<JsValue> {
    JSON::parse(&value.to_string())
}
pub async fn settled(v: JsValue) -> JsResult<JsValue> {
    JsFuture::from(Promise::resolve(&v)).await
}

#[wasm_bindgen]
extern "C" {
    #[wasm_bindgen(thread_local_v2,js_name=__dirname)]
    pub static MODULE_DIR: JsValue;
    #[wasm_bindgen(thread_local_v2,js_name=process)]
    pub static PROCESS: JsValue;
    #[wasm_bindgen(js_name=setTimeout)]
    pub fn timeout(callback: &JsValue, delay: u32) -> JsValue;
    #[wasm_bindgen(js_name=clearTimeout)]
    pub fn clear_timeout(timer: &JsValue);
}

#[wasm_bindgen(module = "node:child_process")]
extern "C" {
    #[wasm_bindgen(catch)]
    pub fn spawn(file: &str, args: &Array, options: &JsValue) -> JsResult<JsValue>;
}
#[wasm_bindgen(module = "node:path")]
extern "C" {
    pub fn join(base: &str, file: &str) -> String;
}
