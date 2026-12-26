//! Fresh-session projection of persisted runtime assertion failures.

use arcweft_core::effect::{RuntimeArtifactFingerprint, RuntimeAssertionFailure};

use crate::assertion_identity::{
    RuntimeAssertionFault, RuntimeAssertionFaultIdentity, RuntimeAssertionInventory,
    RuntimeAssertionProjectionError,
};

pub(crate) fn project_failure(
    inventory: &RuntimeAssertionInventory,
    artifact: RuntimeArtifactFingerprint,
    failure: RuntimeAssertionFailure,
) -> Result<RuntimeAssertionFault, RuntimeAssertionProjectionError> {
    if artifact != inventory.artifact() {
        return Err(RuntimeAssertionProjectionError::ArtifactMismatch {
            expected: inventory.artifact(),
            actual: artifact,
        });
    }

    let observed = failure.into_assertion();
    let guard = observed.guard();
    let site = inventory
        .site(guard)
        .ok_or(RuntimeAssertionProjectionError::UnknownGuard { guard })?;
    if observed.profile() != site.source().profile(site.mode()) {
        return Err(RuntimeAssertionProjectionError::ProfileModeMismatch {
            guard,
            profile: observed.profile(),
            mode: site.mode(),
        });
    }
    let identity = RuntimeAssertionFaultIdentity::new(
        site.source(),
        site.condition(),
        site.mode(),
        site.condition_span().clone(),
    );
    Ok(RuntimeAssertionFault::new(
        identity,
        guard,
        site.presentation().clone(),
        observed,
    ))
}
