//! Temporary AWBC products for checked, closed const roots. No evaluator
//! function site or temporary frame is added to the runtime program.
use super::{
    Arc, BTreeMap, ExprId, FinalFlowLowerer, FinalLoweringContext, HirAnalysisProjectView,
    HirExprKind, HirModule, HirRuntimeExecutableOwner, HirSnapshotId, RuntimeAssertionOwner,
    RuntimeAssertionSite, RuntimeEffectSet, RuntimeEntryLoweringInput, RuntimeExecutableBodySeed,
    RuntimeExpressionOverrides, RuntimeFlowTail, RuntimeFlowValueContinuation,
    RuntimeFunctionSiteBodyKind, RuntimeFunctionSiteBodySeed, RuntimeFunctionSiteDeclarationSeed,
    RuntimePlanBuilder, RuntimePlanLowerError, RuntimePlanSemanticFacts, RuntimeSemanticTypeId,
    RuntimeValue, module_by_id, prepare_plan,
};
use crate::awbc_lower::AwbcLowerer;
use arcweft_core::{
    awbc::{const_eval::ConstEvalError, schema::AwbcFunctionId},
    plan::RuntimeFunctionDefinitionIdentity,
};
use arcweft_lang_sema::final_analysis::CheckedConstBlock;

#[derive(Clone, Debug)]
struct Evaluated {
    query: ConstQuery,
    snapshot: HirSnapshotId,
    ty: RuntimeSemanticTypeId,
    value: RuntimeValue,
}

/// Typed evidence for the build snapshot. Values stay in the compiler session.
#[derive(Clone, Copy, Debug)]
pub struct ConstQuery {
    pub definition: RuntimeFunctionDefinitionIdentity,
    pub input: [u8; 32],
    pub output: arcweft_core::entry::RuntimeValueDigest,
    pub reused: bool,
}

/// Generation-local values are shared read-only. Only a complete verified
/// evaluation can add a row.
#[derive(Clone, Debug, Default)]
pub struct ConstValues(Arc<BTreeMap<ExprId, Evaluated>>);

#[derive(Debug, thiserror::Error)]
pub enum ConstLowerError {
    #[error("{0}")]
    Lower(String),
    #[error(transparent)]
    Eval(#[from] ConstEvalError),
}

impl ConstLowerError {
    pub const fn diagnostic_code(&self) -> &'static str {
        match self {
            Self::Lower(_) => "compiler.const.lower",
            Self::Eval(error) => error.diagnostic_code(),
        }
    }
}

impl ConstValues {
    pub fn queries(&self) -> impl ExactSizeIterator<Item = &ConstQuery> {
        self.0.values().map(|entry| &entry.query)
    }

    pub fn captured(&self, owner: ExprId) -> Option<&RuntimeValue> {
        self.0.get(&owner).map(|row| &row.value)
    }

    pub(crate) fn get(
        &self,
        module: &HirModule,
        owner: ExprId,
        ty: RuntimeSemanticTypeId,
    ) -> Result<&RuntimeValue, String> {
        self.0
            .get(&owner)
            .filter(|row| row.snapshot == module.snapshot_id() && row.ty == ty)
            .map(|row| &row.value)
            .ok_or_else(|| {
                "no verified constant matches this expression, generation and type".into()
            })
    }

    pub fn evaluate(
        &mut self,
        project: HirAnalysisProjectView<'_>,
        facts: RuntimePlanSemanticFacts,
        block: &CheckedConstBlock,
        previous: Option<&Self>,
        environment: &[u8; 32],
    ) -> Result<(), ConstLowerError> {
        let owner = block.owner();
        let module = module_by_id(project, owner.module())
            .ok_or_else(|| ConstLowerError::Lower("missing const module".into()))?;
        if self.0.contains_key(&owner)
            || block
                .dependencies()
                .iter()
                .any(|dependency| !self.0.contains_key(dependency))
        {
            return Err(ConstLowerError::Lower(
                "const dependency order mismatch".into(),
            ));
        }
        let definition =
            definition(&facts, owner).map_err(|error| ConstLowerError::Lower(error.to_string()))?;
        let ty = facts
            .expression_type(owner)
            .ok_or_else(|| ConstLowerError::Lower("missing result type".into()))?
            .identity();
        let report = {
            let slice = facts.with_constants(self.clone());
            let entries = RuntimeEntryLoweringInput::empty(project);
            prepare_plan(project, &slice, &entries, Some(owner))
                .and_then(|plan| {
                    plan.finish(
                        arcweft_core::plan::RuntimeTaskPlanSealLimits::default(),
                        None,
                    )
                })
                .map_err(|errors| {
                    ConstLowerError::Lower(
                        errors
                            .into_iter()
                            .map(|error| error.to_string())
                            .collect::<Vec<_>>()
                            .join(", "),
                    )
                })?
        };
        let (site, _) = report
            .plan
            .function_sites()
            .iter_with_ids()
            .find(|(_, site)| site.definition() == definition)
            .ok_or_else(|| {
                ConstLowerError::Lower("const entry site missing from temporary plan".into())
            })?;
        let awbc = AwbcLowerer::new(&report.plan, &report.dialogue_content_catalog, "const")
            .lower_with_function(Some(site))
            .map_err(|error| ConstLowerError::Lower(error.to_string()))?
            .program;
        let awbc = arcweft_core::awbc::product_step::AwbcProductProgram::admit(
            Arc::new(awbc),
            arcweft_core::awbc::verify::AwbcVerifyBudget::default(),
            arcweft_core::awbc::verify::AwbcVerifyContext {
                require_entrypoint: false,
                ..Default::default()
            },
            arcweft_core::plan::RuntimeTaskSourceArtifactLimits::default(),
            None,
        )
        .map_err(|error| ConstEvalError::Verify(error.to_string()))?;
        let (index, function) = awbc
            .functions
            .iter()
            .enumerate()
            .find(|(_, f)| f.definition == definition)
            .ok_or_else(|| ConstLowerError::Lower("const entry missing from bytecode".into()))?;
        let root = AwbcFunctionId(
            u32::try_from(index)
                .map_err(|_| ConstLowerError::Lower("const function table overflow".into()))?,
        );
        let result = awbc.signatures[function.signature.index()]
            .result
            .ok_or_else(|| ConstLowerError::Lower("const signature has no result".into()))?;
        if awbc.runtime_types[result.index()].semantic_identity() != ty {
            return Err(ConstLowerError::Lower(
                "const result type changed during lowering".into(),
            ));
        }
        // The sealed bytecode includes the exact result layout, captured
        // values, selected closed callees, intrinsic revisions and bodies.
        let mut hash = blake3::Hasher::new_derive_key("arcweft.const-eval.input.v1");
        hash.update(definition.as_bytes());
        hash.update(environment);
        hash.update(&arcweft_core::awbc::const_eval::limits_digest());
        hash.update(awbc.artifact_fingerprint().as_bytes());
        let input = *hash.finalize().as_bytes();
        let cached = previous
            .and_then(|values| values.0.get(&owner))
            .filter(|cached| {
                cached.ty == ty
                    && cached.query.input == input
                    && awbc
                        .const_result_digest(result, &cached.value)
                        .is_ok_and(|digest| digest == cached.query.output)
            });
        let (value, output) = match cached {
            Some(cached) => (cached.value.clone(), cached.query.output),
            None => awbc.evaluate_const(root)?,
        };
        let query = ConstQuery {
            definition,
            input,
            output,
            reused: cached.is_some(),
        };
        Arc::make_mut(&mut self.0).insert(
            owner,
            Evaluated {
                query,
                snapshot: module.snapshot_id(),
                ty,
                value,
            },
        );
        Ok(())
    }
}

fn definition(
    facts: &RuntimePlanSemanticFacts,
    owner: ExprId,
) -> Result<RuntimeFunctionDefinitionIdentity, RuntimePlanLowerError> {
    facts
        .expression_coordinate(owner)
        .ok_or_else(|| RuntimePlanLowerError::new("const block has no structural coordinate"))?
        .runtime_function_definition()
        .map_err(|error| RuntimePlanLowerError::new(error.to_string()))
}

pub(super) fn define(
    context: &FinalLoweringContext<'_, '_>,
    builder: &mut RuntimePlanBuilder,
    owner: ExprId,
    sites: &mut Vec<RuntimeAssertionSite>,
) -> Result<(), RuntimePlanLowerError> {
    let module = module_by_id(context.project, owner.module())
        .ok_or_else(|| RuntimePlanLowerError::new("const block has no module"))?;
    let expression = module
        .resolve_expr(owner)
        .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
    let HirExprKind::ComputationBlock(block) = expression.kind() else {
        return Err(RuntimePlanLowerError::new(
            "const root is not a computation block",
        ));
    };
    if block.kind() != arcweft_lang_hir::expr::HirComputationBlockKind::Const
        || !context
            .facts
            .contains_runtime_owner(&HirRuntimeExecutableOwner::Value(owner))
    {
        return Err(RuntimePlanLowerError::new(
            "const root has no evaluation partition",
        ));
    }
    let definition = definition(context.facts, owner)?;
    let mut lowerer =
        FinalFlowLowerer::new(module, context, RuntimeAssertionOwner::Const(definition));
    let result = lowerer.expression_type(owner)?.identity();
    let ops = lowerer.lower_statement_ids_with_tail(
        block.statements(),
        RuntimeFlowTail::Value {
            expression: block.tail(),
            continuation: Box::new(RuntimeFlowValueContinuation::Return),
            overrides: RuntimeExpressionOverrides::new(),
        },
    )?;
    sites.extend(lowerer.into_assertion_sites());
    let site = builder
        .reserve_function_site_seed(RuntimeFunctionSiteDeclarationSeed {
            definition,
            role: arcweft_core::plan::RuntimeFunctionSemanticRole::Ordinary,
            function_type: None,
            inputs: Box::new([]),
            result,
            body_kind: RuntimeFunctionSiteBodyKind::Executable,
            effects: RuntimeEffectSet::empty(),
        })
        .map_err(|error| RuntimePlanLowerError::new(error.to_string()))?;
    builder
        .define_function_site_seed(
            &site,
            RuntimeFunctionSiteBodySeed::Executable(RuntimeExecutableBodySeed {
                effects: RuntimeEffectSet::empty(),
                ops: ops.into_boxed_slice(),
            }),
        )
        .map_err(|error| RuntimePlanLowerError::new(error.to_string()))
}
