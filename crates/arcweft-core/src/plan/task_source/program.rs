//! Original Task Source and the exact executable used for value admission.
//! Pair construction alone does not certify AWBC row/source assertions.

use super::{
    RuntimeTaskSourceArtifactError, RuntimeTaskSourceArtifactLimits, RuntimeTaskSourceRef,
};
use crate::awbc::schema::AwbcProgram;
#[cfg(test)]
use crate::awbc::verify::{AwbcVerifyBudget, AwbcVerifyContext};
use crate::awbc::verify::{AwbcVerifyError, VerifiedResumption};
use crate::plan::{RuntimePlan, ViewTaskPlanAuthority};
use crate::task::RuntimeProgramOwner;
use std::sync::Arc;

mod execution;
pub(super) use execution::{
    RuntimeTaskExecutionRef, RuntimeTaskExecutionRow, RuntimeTaskSourceBorrowError,
};
mod host;
pub(crate) use host::RuntimeAwbcHostSourceError;
#[cfg(test)]
pub(crate) use host::RuntimeAwbcHostSourceField;
#[cfg(test)]
pub(super) use host::tests::executable as host_executable_fixture;
mod program_task;
#[cfg(test)]
pub(crate) use program_task::tests::executable as program_task_executable_fixture;
#[cfg(test)]
pub(crate) use program_task::tests::need_executable as program_need_executable_fixture;
mod selected;
pub(crate) use program_task::RuntimeAwbcProgramSourceError;
mod template;
mod timeout;
pub(crate) use selected::RuntimeAwbcSelectedSourceError;
#[cfg(test)]
pub(super) use template::tests::{
    executable as template_executable_fixture, original as template_original_fixture,
};
pub use timeout::RuntimeAwbcTimeoutSourceError;
mod types;
pub(crate) use template::RuntimeAwbcTemplateSourceError;
#[cfg(test)]
pub(crate) use template::RuntimeAwbcTemplateSourceField;
pub use types::{RuntimeAwbcSourceTypeError, RuntimeAwbcSourceTypeField};

#[cfg(test)]
mod tests;

/// Retains complete admitted original Source and its actual execution lease.
/// Neither decoded assertions nor request metadata construct this context.
#[derive(Clone)]
pub(crate) struct RuntimeTaskSourceProgram {
    data: Arc<RuntimeTaskSourceProgramData>,
}

enum RuntimeTaskSourceProgramData {
    Native(Arc<RuntimePlan>),
    Awbc {
        executable: Arc<AwbcProgram>,
        original: Arc<RuntimePlan>,
    },
}

#[derive(Debug, thiserror::Error)]
pub(crate) enum RuntimeTaskSourceProgramError {
    #[error("AWBC has no original Task Source")]
    MissingOriginalSource,
    #[error(transparent)]
    Awbc(#[from] AwbcVerifyError),
    #[error(transparent)]
    Source(#[from] RuntimeTaskSourceArtifactError),
    #[error(transparent)]
    Timeout(#[from] RuntimeAwbcTimeoutSourceError),
}

impl RuntimeTaskSourceProgram {
    /// Correlates retained value rows with this complete original Source using
    /// the same relation and meter as task operands. An executable row alone
    /// cannot assert what the original declaration meant.
    pub(crate) fn admit_original_value_types(
        &self,
        identities: impl IntoIterator<Item = crate::pattern::RuntimeSemanticTypeId>,
        limits: crate::plan::RuntimeTaskPlanSealLimits,
        meter: &mut crate::task::semantic::TaskSemanticMeter,
    ) -> Result<(), RuntimeAwbcSourceTypeError> {
        match self.data.as_ref() {
            RuntimeTaskSourceProgramData::Native(_) => {
                for identity in identities {
                    meter.charge_work(1)?;
                    self.original()
                        .type_table()
                        .id_for_semantic(identity)
                        .ok_or(RuntimeAwbcSourceTypeError::Missing { identity })?;
                }
            }
            RuntimeTaskSourceProgramData::Awbc {
                original,
                executable,
            } => {
                let mut relation =
                    types::RuntimeAwbcSourceTypeRelation::new(original, executable, limits, meter);
                for identity in identities {
                    relation.admit_semantic(identity)?;
                }
            }
        }
        Ok(())
    }

    pub(crate) fn native(program: Arc<RuntimePlan>) -> Self {
        Self {
            data: Arc::new(RuntimeTaskSourceProgramData::Native(program)),
        }
    }

    /// Verifies this actual immutable code lease and admits only the original
    /// Source it carries. Code task-row assertions still require their own
    /// original-row admission before producer publication.
    #[cfg(test)]
    pub(crate) fn admit_awbc(
        executable: Arc<AwbcProgram>,
        verify: AwbcVerifyBudget,
        context: AwbcVerifyContext<'_>,
        source: RuntimeTaskSourceArtifactLimits,
        authority: Option<&dyn ViewTaskPlanAuthority>,
    ) -> Result<Self, RuntimeTaskSourceProgramError> {
        let verified = VerifiedResumption::admit(executable, verify, context)?;
        Self::prepare_awbc(&verified, source, authority)?
            .ok_or(RuntimeTaskSourceProgramError::MissingOriginalSource)
    }

    /// The unadmitted code schema permits Source-free autonomous executables.
    /// Absence grants no selected/original authority and has no fallback reader.
    pub(crate) fn prepare_awbc(
        verified: &VerifiedResumption,
        source: RuntimeTaskSourceArtifactLimits,
        authority: Option<&dyn ViewTaskPlanAuthority>,
    ) -> Result<Option<Self>, RuntimeTaskSourceProgramError> {
        let executable = verified.program();
        let Some(original) = executable.original_source.as_ref() else {
            if executable
                .instructions
                .iter()
                .any(|op| matches!(op, crate::awbc::schema::AwbcInstruction::NeedTimeout { .. }))
            {
                return Err(RuntimeTaskSourceProgramError::MissingOriginalSource);
            }
            return Ok(None);
        };
        let original = original.admit(source, authority)?;
        let program = Self {
            data: Arc::new(RuntimeTaskSourceProgramData::Awbc {
                executable: Arc::clone(executable),
                original: Arc::new(original),
            }),
        };
        program.admit_awbc_timeout_rows(source.seal)?;
        Ok(Some(program))
    }

    pub(crate) fn original(&self) -> &RuntimePlan {
        match self.data.as_ref() {
            RuntimeTaskSourceProgramData::Native(program) => program,
            RuntimeTaskSourceProgramData::Awbc { original, .. } => original,
        }
    }

    /// Owns the actual backend's types, never a Native surrogate for AWBC.
    pub(crate) fn program_owner(&self) -> RuntimeProgramOwner {
        match self.data.as_ref() {
            RuntimeTaskSourceProgramData::Native(program) => {
                RuntimeProgramOwner::Plan(Arc::clone(program))
            }
            RuntimeTaskSourceProgramData::Awbc { executable, .. } => {
                RuntimeProgramOwner::Awbc(Arc::clone(executable))
            }
        }
    }

    /// Checks both authorities before a value is projected or a lease copied.
    pub(crate) fn owns_source_for(
        &self,
        source: &RuntimeTaskSourceRef<'_>,
        owner: &RuntimeProgramOwner,
    ) -> bool {
        let same_executable = match (self.data.as_ref(), owner) {
            (RuntimeTaskSourceProgramData::Native(program), RuntimeProgramOwner::Plan(owner)) => {
                Arc::ptr_eq(program, owner) && source.execution.is_none()
            }
            (
                RuntimeTaskSourceProgramData::Awbc { executable, .. },
                RuntimeProgramOwner::Awbc(owner),
            ) => Arc::ptr_eq(executable, owner) && self.owns_execution(source),
            _ => false,
        };
        same_executable
            && source.task_plan().belongs_to(self.original())
            && source.request_endpoint().belongs_to(self.original())
    }
}

impl PartialEq for RuntimeTaskSourceProgram {
    fn eq(&self, other: &Self) -> bool {
        match (self.data.as_ref(), other.data.as_ref()) {
            (
                RuntimeTaskSourceProgramData::Native(left),
                RuntimeTaskSourceProgramData::Native(right),
            ) => Arc::ptr_eq(left, right),
            _ => Arc::ptr_eq(&self.data, &other.data),
        }
    }
}

impl Eq for RuntimeTaskSourceProgram {}

impl std::fmt::Debug for RuntimeTaskSourceProgram {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("RuntimeTaskSourceProgram")
            .field("executable", &self.original().executable_semantic_digest())
            .finish_non_exhaustive()
    }
}
