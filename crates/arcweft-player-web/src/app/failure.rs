//! The browser receives a stable code alongside display text for both
//! synchronous creation errors and failures published by a player.

use arcweft_player_scene::frame::{PlayerFrameError, ViewGeometryConversionError};
use arcweft_player_scene::input::wheel::WheelNormalizationError;
use js_sys::Object;
use thiserror::Error;
use wasm_bindgen::JsValue;

use super::{PlayerPhase, PlayerState, emit_event, environment::WebEnvironmentError, set_property};

#[derive(Debug, Error)]
pub(super) enum WebPlayerError {
    #[error(transparent)]
    Environment(#[from] WebEnvironmentError),
    #[error("browser window/document is unavailable")]
    MissingDocument,
    #[error("canvas `{0}` was not found")]
    MissingCanvas(String),
    #[error("element `{0}` is not a canvas")]
    NotCanvas(String),
    #[error("Arcweft bundle decode failed: {0}")]
    BundleDecode(String),
    #[error("invalid Arcweft entry selection `{entry}`: {message}")]
    InvalidEntrySelection { entry: String, message: String },
    #[error("Arcweft bundle session failed: {0}")]
    Session(String),
    #[error("browser task broker failed: {0}")]
    TaskBroker(String),
    #[error("winit event loop failed: {0}")]
    EventLoop(String),
    #[error("winit window failed: {0}")]
    Window(String),
    #[error("WebGPU initialization/rendering failed: {0}")]
    WebGpu(String),
    #[error("Web viewport geometry conversion failed: {0}")]
    GeometryConversion(#[from] ViewGeometryConversionError),
    #[error("font registration failed: {0}")]
    Font(String),
    #[error("image catalog failed: {0}")]
    Image(String),
    #[error("player frame failed after registering {registered_font_bytes} font bytes: {source}")]
    PlayerFrame {
        registered_font_bytes: usize,
        #[source]
        source: PlayerFrameError,
    },
    #[error("diagnostic serialization failed: {0}")]
    Report(String),
    #[error("Web runtime text-input bridge failed: {0}")]
    TextInput(String),
    #[error("player text editor failed: {0}")]
    TextEditor(String),
    #[error("platform wheel input normalization failed: {0}")]
    WheelNormalization(#[from] WheelNormalizationError),
}

impl WebPlayerError {
    fn into_object(self) -> Object {
        let code = match self {
            Self::Environment(error) => return error.into_object(),
            Self::MissingDocument => "web_player.missing_document",
            Self::MissingCanvas(_) => "web_player.missing_canvas",
            Self::NotCanvas(_) => "web_player.not_canvas",
            Self::BundleDecode(_) => "web_player.bundle_decode",
            Self::InvalidEntrySelection { .. } => "web_player.invalid_entry",
            Self::Session(_) => "web_player.session",
            Self::TaskBroker(_) => "web_player.task_broker",
            Self::EventLoop(_) => "web_player.event_loop",
            Self::Window(_) => "web_player.window",
            Self::WebGpu(_) => "web_player.webgpu",
            Self::GeometryConversion(_) => "web_player.geometry",
            Self::Font(_) => "web_player.font",
            Self::Image(_) => "web_player.image",
            Self::PlayerFrame { .. } => "web_player.frame",
            Self::Report(_) => "web_player.report",
            Self::TextInput(_) => "web_player.text_input",
            Self::TextEditor(_) => "web_player.text_editor",
            Self::WheelNormalization(_) => "web_player.wheel_normalization",
        };
        let object = Object::new();
        set_property(&object, "code", &JsValue::from_str(code));
        set_property(&object, "message", &JsValue::from_str(&self.to_string()));
        object
    }

    pub(super) fn into_js_value(self) -> JsValue {
        self.into_object().into()
    }
}

impl PlayerState {
    pub(super) fn is_failed(&self) -> bool {
        matches!(self.phase, PlayerPhase::Failed)
    }

    /// Publish only the first failure. The ready transition, independent of
    /// the error category, determines whether this player finished startup.
    pub(super) fn fail(&mut self, error: WebPlayerError) {
        let kind = match self.phase {
            PlayerPhase::Uninitialized | PlayerPhase::Loading => "startup_fatal",
            PlayerPhase::Ready(_) => "runtime_fatal",
            PlayerPhase::Failed => return,
        };
        self.phase = PlayerPhase::Failed;
        let report = error.into_object();
        set_property(&report, "kind", &JsValue::from_str(kind));
        set_property(&report, "canvas", &JsValue::from_str(&self.canvas.id()));
        emit_event("arcweft-player-fatal", report);
    }
}
