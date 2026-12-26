//! Target availability checks consume the final selected application rows.

use super::statements::expression_span;
use super::{Analyzer, CheckedCallableCatalog, EffectSet, FinalSemanticAnalysisError};
use super::{CheckedExpressionResolution, HirLiteral, PreparedExpressionFact};
use arcweft_core::pattern::RUNTIME_STANDARD_VIRTUAL_PATH;
use arcweft_id::RelativeVirtualPath;
use arcweft_lang_hir::leaf::HirStringLiteral;

impl Analyzer<'_, '_, '_> {
    pub(super) fn validate_target_capabilities(
        &mut self,
        callables: &CheckedCallableCatalog,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let environment = self.catalogs.world.environment().typecheck_env();
        let available_effects = environment
            .available_effects()
            .map(|effects| {
                let effects = EffectSet::from_labels(effects.iter().map(|effect| effect.as_str()))
                    .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                Ok::<_, FinalSemanticAnalysisError>(
                    effects.union(&crate::effects::engine_provided_effects()),
                )
            })
            .transpose()?;
        let available_calls = environment.available_host_calls();
        let virtual_path =
            crate::env::nominal::standard_opaque_atom_type(RUNTIME_STANDARD_VIRTUAL_PATH);
        for (owner, fact) in self.facts.calls() {
            self.control.check()?;
            let Some(application) = fact.selected_application() else {
                continue;
            };
            if let Some(available) = &available_effects {
                let required = application
                    .core()
                    .effects()
                    .closed_value()
                    .ok_or(FinalSemanticAnalysisError::CheckedCallableCatalog)?;
                let unavailable = required.effects_not_covered_by(available);
                if !unavailable.is_empty() {
                    return Err(FinalSemanticAnalysisError::TargetCapabilityUnavailable {
                        owner: *owner,
                        unavailable,
                        call_source: expression_span(self.module(owner.module())?, *owner)?,
                    });
                }
            }
            if application.core().retains_inputs() {
                continue;
            }
            let Some(checked) = application.core().candidates().selected().checked() else {
                continue;
            };
            let callable = callables
                .callable(checked)
                .map_err(|_| FinalSemanticAnalysisError::CheckedCallableCatalog)?;
            let Some(contract) = callable.host_call_contract() else {
                continue;
            };
            if available_calls.is_some_and(|available| !available.contains(&contract)) {
                return Err(FinalSemanticAnalysisError::TargetHostCallUnavailable {
                    owner: *owner,
                    contract,
                    call_source: expression_span(self.module(owner.module())?, *owner)?,
                });
            }
            // Only a selected host constructor of the exact standard nominal
            // consumes a path. A similarly named user function can take any string.
            if callable.signature().value_type() == Some(&virtual_path)
                && let [argument] = application.core().execution().arguments()
                && let [slot] = argument.slots()
                && let source = slot.source().owner()
                && let Some(argument) = self
                    .facts
                    .expressions()
                    .get(&source)
                    .and_then(PreparedExpressionFact::resolved)
                && let CheckedExpressionResolution::Literal(HirLiteral::String(
                    HirStringLiteral::Value(path),
                )) = argument.resolution()
                && let Err(reason) = RelativeVirtualPath::validate(path)
            {
                return Err(FinalSemanticAnalysisError::InvalidVirtualPath {
                    reason,
                    path_source: expression_span(self.module(source.module())?, source)?,
                });
            }
        }
        Ok(())
    }
}
