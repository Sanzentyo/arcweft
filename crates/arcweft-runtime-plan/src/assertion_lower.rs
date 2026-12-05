//! Private typed identity construction for runtime assertion lowering.

use arcweft_core::effect::{RuntimeAssertionGuardId, RuntimeAssertionProfile};
use arcweft_core::plan::{FlowRuntimeId, RuntimeLineId};
use arcweft_lang_hir::symbol::{CallableDeclarationId, CallablePackageId};
use arcweft_lang_syntax::ast::module_path::CanonicalModulePath;

use crate::assertion_identity::AssertionConditionIndex;
use crate::semantic_facts::RuntimeDialogueEffectProgramKey;

const RUNTIME_ASSERTION_GUARD_SCHEMA: u16 = 1;
const RUNTIME_ASSERTION_GUARD_CONTEXT: &str = "arcweft.runtime.assertion-guard.v1";

/// Canonical typed inputs for one artifact-stable runtime assertion guard.
///
/// This remains private until final HIR assertion lowering can build the seed
/// from one accepted module snapshot. In particular, no source spelling,
/// materialized condition label, or runtime message participates in identity.
struct RuntimeAssertionGuardSeed<'a> {
    schema: u16,
    package: &'a CallablePackageId,
    module: &'a CanonicalModulePath,
    callable: &'a CallableDeclarationId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
}

impl<'a> RuntimeAssertionGuardSeed<'a> {
    fn new(
        package: &'a CallablePackageId,
        module: &'a CanonicalModulePath,
        callable: &'a CallableDeclarationId,
        assertion_ordinal: u32,
        condition: AssertionConditionIndex,
        profile: RuntimeAssertionProfile,
    ) -> Self {
        Self {
            schema: RUNTIME_ASSERTION_GUARD_SCHEMA,
            package,
            module,
            callable,
            assertion_ordinal,
            condition,
            profile,
        }
    }

    fn derive(&self) -> RuntimeAssertionGuardId {
        let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
        hasher.update(&self.schema.to_le_bytes());
        hash_text(&mut hasher, self.package.as_str());
        hash_module(&mut hasher, self.module);
        hash_callable(&mut hasher, self.callable);
        hasher.update(&self.assertion_ordinal.to_le_bytes());
        hasher.update(&[self.condition.get()]);
        hasher.update(&[match self.profile {
            RuntimeAssertionProfile::Always => 0,
            RuntimeAssertionProfile::DebugOnly => 1,
        }]);

        finish_guard(hasher)
    }
}

pub(crate) fn derive_runtime_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    callable: &CallableDeclarationId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    RuntimeAssertionGuardSeed::new(
        package,
        module,
        callable,
        assertion_ordinal,
        condition,
        profile,
    )
    .derive()
}

/// Derives an assertion guard for a structural Flow without fabricating an
/// ordinary callable declaration identity.
pub(crate) fn derive_runtime_flow_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    flow: &FlowRuntimeId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "structural-flow");
    hash_len(&mut hasher, flow.path().segments().len());
    for segment in flow.path().segments() {
        hash_text(&mut hasher, segment.as_str());
    }
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);

    finish_guard(hasher)
}

pub(crate) fn derive_runtime_method_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    method: &arcweft_core::entry::RuntimeCallableId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "impl-method");
    hash_text(&mut hasher, method.as_str());
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);
    finish_guard(hasher)
}

/// Derives an assertion guard for one accepted dialogue-line identity without
/// involving source labels or revision-bound HIR coordinates.
pub(crate) fn derive_runtime_line_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    line: &RuntimeLineId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "dialogue-line");
    hash_len(&mut hasher, line.path().segments().len());
    for segment in line.path().segments() {
        hash_text(&mut hasher, segment.as_str());
    }
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);

    finish_guard(hasher)
}

/// Derives an assertion guard from the plan-unique inline callback identity.
/// Reusing a declaration or line ordinal here could collide across callbacks
/// whose assertion counters both begin at zero.
pub(crate) fn derive_runtime_dialogue_effect_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    program: RuntimeDialogueEffectProgramKey,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "dialogue-effect-callback");
    hasher.update(&program.template().get().get().to_le_bytes());
    hasher.update(&program.site().get().get().to_le_bytes());
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);
    finish_guard(hasher)
}

/// Derives a guard in the closure's own checked lexical scope. Two closures
/// inside one declaration cannot reuse each other's assertion ordinals.
pub(crate) fn derive_runtime_closure_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    closure: &arcweft_lang_sema::callable::CheckedClosureId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "closure");
    hasher.update(closure.semantic_digest().as_bytes());
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);
    finish_guard(hasher)
}

pub(crate) fn derive_runtime_implicit_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    callable: arcweft_lang_sema::final_analysis::CheckedImplicitCallableIdentity,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "implicit-callable");
    hasher.update(callable.as_bytes());
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);
    finish_guard(hasher)
}

fn finish_guard(hasher: blake3::Hasher) -> RuntimeAssertionGuardId {
    let digest = hasher.finalize();
    let mut bytes = [0_u8; 16];
    bytes.copy_from_slice(&digest.as_bytes()[..16]);
    if bytes == [0; 16] {
        bytes[15] = 1;
    }
    RuntimeAssertionGuardId::try_from_bytes(bytes)
        .expect("runtime assertion guard derivation replaces the reserved zero value")
}

pub(crate) fn derive_runtime_program_assertion_guard(
    package: &CallablePackageId,
    module: &CanonicalModulePath,
    program: arcweft_id::runtime_program::RuntimePureProgramId,
    assertion_ordinal: u32,
    condition: AssertionConditionIndex,
    profile: RuntimeAssertionProfile,
) -> RuntimeAssertionGuardId {
    let mut hasher = blake3::Hasher::new_derive_key(RUNTIME_ASSERTION_GUARD_CONTEXT);
    hasher.update(&RUNTIME_ASSERTION_GUARD_SCHEMA.to_le_bytes());
    hash_text(&mut hasher, package.as_str());
    hash_module(&mut hasher, module);
    hash_text(&mut hasher, "program");
    hasher.update(&program.as_bytes());
    hasher.update(&assertion_ordinal.to_le_bytes());
    hasher.update(&[condition.get()]);
    hasher.update(&[match profile {
        RuntimeAssertionProfile::Always => 0,
        RuntimeAssertionProfile::DebugOnly => 1,
    }]);
    finish_guard(hasher)
}
fn hash_callable(hasher: &mut blake3::Hasher, callable: &CallableDeclarationId) {
    hash_text(hasher, callable.package().as_str());
    hash_module(hasher, callable.module());
    hash_text(hasher, callable.owner().as_str());
    hash_len(hasher, callable.owner_path().len());
    for segment in callable.owner_path() {
        hash_text(hasher, segment.as_str());
    }
    hash_text(hasher, callable.name());
}

fn hash_module(hasher: &mut blake3::Hasher, module: &CanonicalModulePath) {
    hash_len(hasher, module.segments().len());
    for segment in module.segments() {
        hash_text(hasher, segment.as_str());
    }
}

fn hash_text(hasher: &mut blake3::Hasher, value: &str) {
    hash_len(hasher, value.len());
    hasher.update(value.as_bytes());
}

fn hash_len(hasher: &mut blake3::Hasher, len: usize) {
    hasher.update(&(len as u64).to_le_bytes());
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dialogue_effect_assertion_guards_are_repeatable_and_site_unique() {
        let package = CallablePackageId::try_new("dialogue-effect-assertions".to_owned())
            .expect("test package id is valid");
        let module = CanonicalModulePath::crate_root();
        let condition = AssertionConditionIndex::try_new(0, 1).expect("one condition is valid");
        let first = RuntimeDialogueEffectProgramKey::new(
            arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(0)
                .expect("first template id is valid"),
            arcweft_core::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(0)
                .expect("first effect site id is valid"),
        );
        let other_template = RuntimeDialogueEffectProgramKey::new(
            arcweft_core::runtime_id::RuntimeDialogueContentTemplateId::from_zero_based(1)
                .expect("second template id is valid"),
            first.site(),
        );
        let other_site = RuntimeDialogueEffectProgramKey::new(
            first.template(),
            arcweft_core::runtime_id::RuntimeDialogueEffectSiteId::from_zero_based(1)
                .expect("second effect site id is valid"),
        );
        let derive = |program| {
            derive_runtime_dialogue_effect_assertion_guard(
                &package,
                &module,
                program,
                0,
                condition,
                RuntimeAssertionProfile::Always,
            )
        };

        assert_eq!(derive(first), derive(first));
        assert_ne!(derive(first), derive(other_template));
        assert_ne!(derive(first), derive(other_site));
    }
}
