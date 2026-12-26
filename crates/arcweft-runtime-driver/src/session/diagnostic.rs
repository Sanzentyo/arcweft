//! Typed outcomes of a single bundle step. Retained Fx diagnostics stay on
//! the presentation snapshot so consumers never have to compare messages.

use super::RootCommandHostCallCatalogError;
use crate::{
    dialogue::{DialogueAdvanceRejection, DialogueAdvanceTarget, DialoguePresentationStoreError},
    display::{BundlePresentationUpdateError, DisplayResolutionError},
    presentation_handles::PresentationHandleDiagnostic,
    view_runtime::BundleViewDiagnostic,
};
use arcweft_core::{
    root::RootCommandDispatchError,
    step::{RuntimeDiagnostic, RuntimeHostCallError, RuntimeHostCallId},
    task::{TaskCompletionError, TaskOutcomeValueError},
};
use thiserror::Error;

#[derive(Debug, Error, PartialEq)]
pub enum BundleStepDiagnostic {
    #[error(transparent)]
    Runtime(#[from] RuntimeDiagnostic),
    #[error(transparent)]
    TaskIngress(#[from] TaskCompletionError),
    #[error("runtime task publication batch was rejected")]
    TaskPublicationRejected,
    #[error("stage outcomes are owned by the retained Character stage")]
    RetainedStageOwnership,
    #[error("{0}")]
    InvalidStage(&'static str),
    #[error(transparent)]
    Dialogue(#[from] DialoguePresentationStoreError),
    #[error("dialogue advance rejected for {target:?}: {reason:?}")]
    AdvanceRejected {
        target: Option<DialogueAdvanceTarget>,
        reason: DialogueAdvanceRejection,
    },
    #[error(transparent)]
    Display(Box<DisplayResolutionError>),
    #[error("failed to publish root commands: {0}")]
    RootPublication(#[from] RootCommandHostCallCatalogError),
    #[error(transparent)]
    RootDispatch(#[from] RootCommandDispatchError),
    #[error("root command request `{}` returned a payload outside its declared result type: {error}", .request.0)]
    RootPayload {
        request: RuntimeHostCallId,
        #[source]
        error: TaskOutcomeValueError,
    },
    #[error("root command request `{}` failed after root commit: {}", .request.0, .error.message)]
    RootHost {
        request: RuntimeHostCallId,
        error: RuntimeHostCallError,
    },
    #[error(transparent)]
    Frame(#[from] arcweft_core::presentation::RuntimePresentationFrameError),
    #[error(transparent)]
    Presentation(#[from] BundlePresentationUpdateError),
    #[error("{0}")]
    Handle(PresentationHandleDiagnostic),
    #[error("{0}")]
    View(Box<BundleViewDiagnostic>),
}

impl BundleStepDiagnostic {
    /// Machine-readable reason for host observation. Never derived from Display.
    #[must_use]
    pub fn code(&self) -> &'static str {
        match self {
            Self::Runtime(diagnostic) => match diagnostic.reason {
                Some(arcweft_core::step::RuntimeDiagnosticReason::Trap(code)) => code.as_str(),
                Some(arcweft_core::step::RuntimeDiagnosticReason::Presentation(_)) => {
                    "runtime.presentation"
                }
                None => "runtime.diagnostic",
            },
            Self::TaskIngress(_) => "task.ingress",
            Self::TaskPublicationRejected => "task.publication_rejected",
            Self::RetainedStageOwnership => "stage.retained_ownership",
            Self::InvalidStage(_) => "stage.invalid",
            Self::Dialogue(_) => "dialogue.store",
            Self::AdvanceRejected { .. } => "dialogue.advance_rejected",
            Self::Display(_) => "dialogue.display",
            Self::RootPublication(_)
            | Self::RootDispatch(RootCommandDispatchError::TaskAdmission { .. }) => {
                "root.publication"
            }
            Self::RootDispatch(
                RootCommandDispatchError::PrefixMismatch
                | RootCommandDispatchError::RequestMismatch { .. },
            ) => "root.acknowledgement",
            Self::RootPayload { .. } => "root.result_type",
            Self::RootHost { .. } => "root.host",
            Self::Frame(_) => "presentation.frame",
            Self::Presentation(_) => "presentation.update",
            Self::Handle(diagnostic) => diagnostic.code.as_str(),
            Self::View(diagnostic) => diagnostic.code.as_str(),
        }
    }
}
