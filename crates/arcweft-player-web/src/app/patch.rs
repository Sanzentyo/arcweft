//! Frame-boundary patch publication for an existing Web player.

use super::PlayerState;
use crate::host::BrowserHostTaskError;
use arcweft_bundle::container::ReadBudget;
use arcweft_player_scene::images::{BundleImageCatalogError, PreparedBundleImageCatalog};
use arcweft_runtime_driver::session::BundleHotSwapError;
use arcweft_runtime_driver::swap::SwapCompatibility;
use js_sys::{Error as JsError, Reflect, Uint8Array};
use thiserror::Error;
use wasm_bindgen::prelude::*;

/// Published result of applying a canonical patch to a live Web player.
#[wasm_bindgen]
pub struct ArcweftWebPatchOutcome {
    generation: u64,
    compatibility: SwapCompatibility,
    applied: bool,
}

#[wasm_bindgen]
impl ArcweftWebPatchOutcome {
    #[wasm_bindgen(getter)]
    pub fn generation(&self) -> u64 {
        self.generation
    }

    #[wasm_bindgen(getter)]
    pub fn compatibility(&self) -> String {
        self.compatibility.label().to_owned()
    }

    #[wasm_bindgen(getter)]
    pub fn applied(&self) -> bool {
        self.applied
    }
}

#[derive(Debug, Error)]
pub(super) enum WebPatchError {
    #[error("player is closed")]
    Closed,
    #[error("player is publishing a frame")]
    Busy,
    #[error("patch is larger than the bundle input limit")]
    TooLarge,
    #[error(transparent)]
    Session(#[from] BundleHotSwapError),
    #[error(transparent)]
    Image(#[from] BundleImageCatalogError),
    #[error(transparent)]
    Host(#[from] BrowserHostTaskError),
    #[error(transparent)]
    AssetIdentity(#[from] arcweft_core::value::RuntimeBundleAssetValueError),
}

impl WebPatchError {
    pub(super) fn into_js_value(self) -> JsValue {
        let code = match &self {
            Self::Closed => "player_closed",
            Self::Busy => "player_busy",
            Self::TooLarge => "patch_input_limit",
            Self::Session(BundleHotSwapError::RestartRequired { .. }) => "restart_required",
            Self::Session(BundleHotSwapError::WrongPatchBaseArtifact { .. }) => "wrong_patch_base",
            _ => "patch_rejected",
        };
        let error = JsError::new(&self.to_string());
        error.set_name("ArcweftWebPatchError");
        let _ = Reflect::set(&error, &JsValue::from_str("code"), &JsValue::from_str(code));
        error.into()
    }
}

impl PlayerState {
    pub(super) fn apply_patch(
        &mut self,
        bytes: &Uint8Array,
    ) -> Result<ArcweftWebPatchOutcome, WebPatchError> {
        if u64::from(bytes.length()) > ReadBudget::default().max_file_size() {
            return Err(WebPatchError::TooLarge);
        }
        let patch = self
            .session
            .prepare_hot_swap_patch_bytes(&self.base_awfb_bytes, &bytes.to_vec())?;
        if patch.is_noop() {
            return Ok(ArcweftWebPatchOutcome {
                generation: self.session.active_generation().id.get(),
                compatibility: SwapCompatibility::ContentOnly,
                applied: false,
            });
        }
        let artifact = patch.target_artifact();
        let images = PreparedBundleImageCatalog::from_artifact(artifact)?;
        let generation = self.session.next_generation_id();
        let context = artifact
            .artifact_identity()
            .bundle_asset_context(generation)?;
        self.broker.retain_session_artifacts(&self.session)?;
        self.broker.install_bundle(context, artifact.clone())?;
        let report = match self.session.hot_swap_prepared_patch(&patch) {
            Ok(report) => report,
            Err(error) => {
                self.broker.discard_bundle(generation)?;
                return Err(error.into());
            }
        };
        debug_assert_eq!(report.generation, generation);
        self.base_awfb_bytes = patch.into_target_awfb_bytes();
        self.images.install(images);
        self.images.retain_for_session(&self.session);
        self.prepared = None;
        if let Some(window) = &self.window {
            window.request_redraw();
        }
        Ok(ArcweftWebPatchOutcome {
            generation: report.generation.get(),
            compatibility: report.compatibility,
            applied: true,
        })
    }
}
