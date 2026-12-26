//! Lower the const dependency DAG before emitting the selected runtime partition.

use super::{
    BTreeMap, CheckedDialogueProfile, FinalSemanticAnalysis, HirAnalysisProjectView,
    HirRuntimeSemanticReachability, ProjectInstantiationControl, ProjectSymbolTable,
    RegisteredSemanticWorld, RuntimePlanSemanticFacts, RuntimePureProgramFact,
    RuntimeSemanticProjectionError, project_runtime_semantic_fact_inventories, reachability,
};
use arcweft_runtime_plan::flow::ConstValues;

#[derive(Clone, Copy)]
pub(crate) struct RuntimeProjection<'project, 'facts> {
    pub project: HirAnalysisProjectView<'project>,
    pub symbols: &'facts ProjectSymbolTable,
    pub world: &'facts RegisteredSemanticWorld,
    pub analysis: &'facts FinalSemanticAnalysis,
    pub verification: &'facts arcweft_verify::RuntimeProjectVerification<'facts>,
    pub dialogue_profile: Option<&'facts CheckedDialogueProfile>,
    pub fx_catalog: &'facts crate::fx_catalog::CompiledFxCatalog,
    pub instantiation_control: &'facts ProjectInstantiationControl,
}

impl RuntimeProjection<'_, '_> {
    pub(crate) fn project_products(
        self,
        runtime: &HirRuntimeSemanticReachability<'_>,
        programs: Option<&HirRuntimeSemanticReachability<'_>>,
        pure: &[RuntimePureProgramFact],
        previous: Option<&ConstValues>,
    ) -> Result<RuntimePlanSemanticFacts, RuntimeSemanticProjectionError> {
        let mut values = ConstValues::default();
        for block in self.analysis.const_blocks() {
            let invalid = |code, reason| RuntimeSemanticProjectionError::ConstEval {
                span: block.source().clone(),
                code,
                reason,
            };
            let owners = reachability::project_const_reachability(
                self.project,
                self.symbols,
                self.analysis,
                block.owner(),
            )
            .map_err(|error| invalid("compiler.const.reachability", error.to_string()))?;
            let captures = block
                .captures()
                .iter()
                .map(|(&local, &dependency)| {
                    let value = values.captured(dependency).ok_or_else(|| {
                        invalid(
                            "compiler.const.dependency",
                            "missing checked value of a preceding const block".into(),
                        )
                    })?;
                    Ok((local, value.clone()))
                })
                .collect::<Result<BTreeMap<_, _>, RuntimeSemanticProjectionError>>()?;
            let facts =
                project_runtime_semantic_fact_inventories(self, &owners, None, &[], &captures)
                    .map_err(|error| invalid("compiler.const.projection", error.to_string()))?;
            values
                .evaluate(
                    self.project,
                    facts,
                    block,
                    previous,
                    self.world.environment().environment_digest().as_bytes(),
                )
                .map_err(|error| invalid(error.diagnostic_code(), error.to_string()))?;
        }
        let product = project_runtime_semantic_fact_inventories(
            self,
            runtime,
            programs,
            pure,
            &BTreeMap::new(),
        )?;
        Ok(product.with_constants(values))
    }
}
