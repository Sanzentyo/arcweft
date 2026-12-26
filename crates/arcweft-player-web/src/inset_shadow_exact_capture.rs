use crate::parity::inset_shadow::{HEIGHT, WIDTH, prepare_inset_shadow_exact_frame};
use js_sys::{Object, Reflect, Uint8Array};
use wasm_bindgen::prelude::*;

const FORMAT: wgpu::TextureFormat = wgpu::TextureFormat::Rgba8Unorm;

/// Captures the seq06.13e.1 inset box-shadow exact fixture through the portable
/// Arcweft player renderer in a browser WebGPU runtime.
///
/// The returned object contains raw RGBA pixels, observe JSON, and adapter
/// evidence. JavaScript owns PNG encoding and filesystem writes so the browser
/// side never uses browser-layout screenshots, SVG filters, Canvas 2D, or CPU raster
/// replacement as the visual source.
#[wasm_bindgen]
pub async fn capture_seq06_13e1_inset_box_shadow_exact_png(
    bundle_bytes: Vec<u8>,
) -> Result<JsValue, JsValue> {
    capture_js_value(&bundle_bytes)
        .await
        .map_err(|error| JsValue::from_str(&error))
}

async fn capture_js_value(bundle_bytes: &[u8]) -> Result<JsValue, String> {
    let capture = prepare_inset_shadow_exact_frame(bundle_bytes)
        .map_err(|error| error.to_string())?
        .capture(FORMAT)
        .await
        .map_err(|error| error.to_string())?;
    let object = Object::new();
    set_property(&object, "width", JsValue::from_f64(f64::from(WIDTH)))?;
    set_property(&object, "height", JsValue::from_f64(f64::from(HEIGHT)))?;
    set_property(&object, "format", JsValue::from_str("rgba8unorm"))?;
    set_property(&object, "rgba", Uint8Array::from(capture.rgba()).into())?;
    set_property(
        &object,
        "observe_json",
        JsValue::from_str(&capture.observation(unix_seconds()).to_string()),
    )?;
    Ok(object.into())
}

fn set_property(object: &Object, name: &str, value: JsValue) -> Result<(), String> {
    Reflect::set(object, &JsValue::from_str(name), &value)
        .map_err(|error| format!("set capture result property `{name}`: {error:?}"))?;
    Ok(())
}

fn unix_seconds() -> u64 {
    (js_sys::Date::now() / 1_000.0).floor().max(0.0) as u64
}
