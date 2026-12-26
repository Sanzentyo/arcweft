//! Correlates the exact AWBC timeout instruction with its sealed original operation.

use super::{RuntimeTaskExecutionRow, RuntimeTaskSourceProgram, RuntimeTaskSourceProgramData};
use crate::awbc::fiber::FiberCursor;
use crate::awbc::schema::{AwbcInstruction, AwbcProgram, AwbcRegisterId, AwbcTypeId};
use crate::plan::body_semantic::flow::RuntimeBodyTaskSource;
use crate::plan::task_source::{RuntimeTaskSourceError, RuntimeTaskSourceRef};
use crate::plan::{
    FlowOp, RuntimeFunctionDefinitionIdentity, RuntimeProgramTaskBody, RuntimeTaskPlanSealLimits,
};
use crate::task::semantic::TaskSemanticMeter;
use crate::task::{NeedProducerSiteDigest, NeedTimeoutContractDigest};
use std::collections::BTreeMap;

/// The accepted standard callable, its original producer site, and the exact
/// input and output types sealed into its timeout contract.
#[derive(Clone, Copy, Eq, Ord, PartialEq, PartialOrd)]
pub(crate) struct RuntimeTimeoutReloadSite {
    site: NeedProducerSiteDigest,
    contract: NeedTimeoutContractDigest,
}

impl RuntimeTaskSourceRef<'_> {
    pub(crate) fn timeout_reload_site(&self) -> Option<RuntimeTimeoutReloadSite> {
        let Some(RuntimeBodyTaskSource::Timeout(target)) = self.request_endpoint().task_source()
        else {
            return None;
        };
        let crate::plan::RuntimeTaskSemanticBinding::Timeout { contract } =
            self.task_plan().definition().binding()
        else {
            return None;
        };
        Some(RuntimeTimeoutReloadSite {
            site: target.producer().producer_site,
            contract: *contract,
        })
    }
}

#[derive(Clone, Debug, Eq, PartialEq, thiserror::Error)]
pub enum RuntimeAwbcTimeoutSourceError {
    #[error("AWBC timeout does not select its original function, operation and operand roles")]
    Instruction,
    #[error(
        "AWBC timeout instruction count {actual} differs from its original Source count {expected}"
    )]
    Coverage { expected: usize, actual: usize },
    #[error("AWBC timeout changed the original code owner")]
    Function,
    #[error("AWBC timeout moved original occurrence {expected} to occurrence {actual}")]
    Position { expected: usize, actual: usize },
    #[error(transparent)]
    Source(#[from] RuntimeTaskSourceError),
    #[error(transparent)]
    Type(#[from] super::types::RuntimeAwbcSourceTypeError),
}

impl From<crate::task::TaskSemanticEncodingError> for RuntimeAwbcTimeoutSourceError {
    fn from(error: crate::task::TaskSemanticEncodingError) -> Self {
        RuntimeTaskSourceError::Function(crate::plan::RuntimeBodySemanticError::Encoding(error))
            .into()
    }
}

impl AwbcProgram {
    pub(crate) fn timeout_instruction(&self, cursor: FiberCursor) -> Option<&AwbcInstruction> {
        let block = self.blocks.get(cursor.block.index())?;
        if block.owner != cursor.function || cursor.instruction_offset >= block.instructions.len {
            return None;
        }
        let index = block
            .instructions
            .start
            .checked_add(cursor.instruction_offset)?;
        let row = self.instructions.get(index as usize)?;
        matches!(row, AwbcInstruction::NeedTimeout { .. }).then_some(row)
    }
}

impl RuntimeTaskSourceProgram {
    pub(crate) fn timeout_reload_sites(
        &self,
        limits: RuntimeTaskPlanSealLimits,
        meter: &mut TaskSemanticMeter,
    ) -> Result<std::collections::BTreeSet<RuntimeTimeoutReloadSite>, RuntimeTaskSourceError> {
        use crate::task::NeedProducerFamily;
        let original = self.original();
        let mut sites = std::collections::BTreeSet::new();
        for row in &original.task_plans().rows {
            meter
                .charge_work(1)
                .map_err(crate::plan::RuntimeBodySemanticError::from)?;
            if row.plan.family() == NeedProducerFamily::Timeout {
                let source =
                    original.task_source_by_expected_key(&row.digest.into(), limits, meter)?;
                let site = source
                    .timeout_reload_site()
                    .ok_or(RuntimeTaskSourceError::ForeignRow)?;
                sites.insert(site);
            }
        }
        Ok(sites)
    }

    pub(super) fn admit_awbc_timeout_rows(
        &self,
        limits: RuntimeTaskPlanSealLimits,
    ) -> Result<(), RuntimeAwbcTimeoutSourceError> {
        use crate::task::NeedProducerFamily;
        let RuntimeTaskSourceProgramData::Awbc {
            executable,
            original,
        } = self.data.as_ref()
        else {
            return Err(RuntimeAwbcTimeoutSourceError::Instruction);
        };
        let expected = original
            .task_plans()
            .rows
            .iter()
            .filter(|row| row.plan.family() == NeedProducerFamily::Timeout)
            .count();
        let code_count = executable
            .instructions
            .iter()
            .filter(|op| matches!(op, AwbcInstruction::NeedTimeout { .. }))
            .count();
        if expected != code_count {
            return Err(RuntimeAwbcTimeoutSourceError::Coverage {
                expected,
                actual: code_count,
            });
        }
        if expected == 0 {
            return Ok(());
        }
        let mut meter =
            TaskSemanticMeter::new(limits.max_semantic_work, limits.max_transcript_bytes);
        let mut used = std::collections::BTreeSet::new();
        let mut function_positions = BTreeMap::new();
        for (index, block) in executable.blocks.iter().enumerate() {
            meter.charge_work(1)?;
            let block_id = crate::awbc::schema::AwbcBlockId(
                u32::try_from(index)
                    .map_err(|_| crate::task::TaskSemanticEncodingError::ArithmeticOverflow)?,
            );
            for offset in 0..block.instructions.len {
                meter.charge_work(1)?;
                let index = block.instructions.start + offset;
                let AwbcInstruction::NeedTimeout { plan, .. } =
                    &executable.instructions[index as usize]
                else {
                    continue;
                };
                if !used.insert(*plan) {
                    return Err(RuntimeAwbcTimeoutSourceError::Instruction);
                }
                let (_, expected) = self.check_awbc_timeout_source(
                    FiberCursor {
                        function: block.owner,
                        block: block_id,
                        instruction_offset: offset,
                    },
                    limits,
                    &mut meter,
                )?;
                let actual = function_positions.entry(block.owner).or_insert(0);
                if *actual != expected {
                    return Err(RuntimeAwbcTimeoutSourceError::Position {
                        expected,
                        actual: *actual,
                    });
                }
                *actual += 1;
            }
        }
        if used.len() != expected {
            return Err(RuntimeAwbcTimeoutSourceError::Coverage {
                expected,
                actual: used.len(),
            });
        }
        Ok(())
    }

    pub(crate) fn awbc_timeout_source<'program>(
        &'program self,
        cursor: FiberCursor,
        limits: RuntimeTaskPlanSealLimits,
        meter: &mut TaskSemanticMeter,
    ) -> Result<RuntimeTaskSourceRef<'program>, RuntimeAwbcTimeoutSourceError> {
        let result = self
            .check_awbc_timeout_source(cursor, limits, meter)
            .map(|(source, _)| source);
        if result.is_err() {
            meter.reject_owner();
        }
        result
    }

    fn check_awbc_timeout_source<'program>(
        &'program self,
        cursor: FiberCursor,
        limits: RuntimeTaskPlanSealLimits,
        meter: &mut TaskSemanticMeter,
    ) -> Result<(RuntimeTaskSourceRef<'program>, usize), RuntimeAwbcTimeoutSourceError> {
        let invalid = RuntimeAwbcTimeoutSourceError::Instruction;
        let RuntimeTaskSourceProgramData::Awbc {
            executable,
            original,
        } = self.data.as_ref()
        else {
            return Err(invalid);
        };
        let Some(AwbcInstruction::NeedTimeout {
            dst,
            source,
            after,
            plan,
        }) = executable.timeout_instruction(cursor)
        else {
            return Err(invalid);
        };
        let executable_function = executable
            .functions
            .get(cursor.function.index())
            .ok_or(invalid)?;
        let source_ref = original.task_source_by_expected_key(plan, limits, meter)?;
        let endpoint = source_ref.request_endpoint();
        let (
            Some(RuntimeBodyTaskSource::Timeout(target)),
            Some(FlowOp::NeedTimeout { binding, .. }),
        ) = (endpoint.task_source(), endpoint.operation())
        else {
            return Err(RuntimeAwbcTimeoutSourceError::Instruction);
        };
        let (definition, position) = timeout_code_position(
            original,
            endpoint.code_owner(),
            endpoint.operation().expect("timeout is an operation"),
            meter,
        )?;
        if definition != executable_function.definition {
            return Err(RuntimeAwbcTimeoutSourceError::Function);
        }
        let layout = &executable.frame_layouts[executable_function.frame_layout.index()];
        let ty = |register: AwbcRegisterId| -> Result<AwbcTypeId, RuntimeAwbcTimeoutSourceError> {
            layout
                .slots
                .get(register.index())
                .map(|slot| slot.ty)
                .ok_or(RuntimeAwbcTimeoutSourceError::Instruction)
        };
        let mut types =
            super::types::RuntimeAwbcSourceTypeRelation::new(original, executable, limits, meter);
        types.admit(target.source().ty(), ty(*source)?)?;
        types.admit(target.after().ty(), ty(*after)?)?;
        types.admit(binding.ty(), ty(*dst)?)?;
        Ok((
            self.bind_source(source_ref, RuntimeTaskExecutionRow::Timeout(cursor)),
            position,
        ))
    }
}

fn timeout_code_position(
    original: &crate::plan::RuntimePlan,
    owner: crate::plan::RuntimeCodeOwner,
    operation: &FlowOp,
    meter: &mut TaskSemanticMeter,
) -> Result<(RuntimeFunctionDefinitionIdentity, usize), RuntimeAwbcTimeoutSourceError> {
    use crate::plan::code::RuntimeCodeBodyRef;
    use crate::plan::flow_ops::RuntimeFlowTreeEvent as Event;
    let root = original
        .inventory
        .code_owner_function(owner)
        .ok_or(RuntimeAwbcTimeoutSourceError::Function)?;
    let Some(RuntimeCodeBodyRef::Operations(ops)) = original.inventory.code_body(owner) else {
        return Err(RuntimeAwbcTimeoutSourceError::Function);
    };
    let mut bodies = vec![root];
    let mut operation_bodies = Vec::new();
    let mut positions = BTreeMap::new();
    enum WalkStop {
        Found(RuntimeFunctionDefinitionIdentity, usize),
        Error(crate::task::TaskSemanticEncodingError),
    }
    let walked = crate::plan::flow_ops::try_visit_ops_events(ops, &mut |event| {
        meter.charge_work(1).map_err(WalkStop::Error)?;
        match event {
            Event::EnterBody { .. } => {
                bodies.push(operation_bodies.last().copied().unwrap_or(root))
            }
            Event::ExitBody => {
                bodies.pop().expect("balanced source body");
            }
            Event::EnterOperation { op, .. } => {
                let definition = *bodies.last().expect("operation belongs to its source body");
                if matches!(op, FlowOp::NeedTimeout { .. }) {
                    let position = positions.entry(definition).or_insert(0);
                    if std::ptr::eq(op, operation) {
                        return Err(WalkStop::Found(definition, *position));
                    }
                    *position += 1;
                }
                let child = match op {
                    FlowOp::ProgramTask { template, .. } => {
                        let producer = match &template.body {
                            RuntimeProgramTaskBody::Flow(_) => &template.producer,
                            RuntimeProgramTaskBody::Fanout(fanout) => &fanout.worker.producer,
                        };
                        producer.program_body_definition()
                    }
                    _ => definition,
                };
                operation_bodies.push(child);
            }
            Event::ExitOperation => {
                operation_bodies.pop().expect("balanced source operation");
            }
        }
        Ok(())
    });
    match walked {
        Err(WalkStop::Found(function, position)) => Ok((function, position)),
        Err(WalkStop::Error(error)) => Err(error.into()),
        Ok(()) => Err(RuntimeAwbcTimeoutSourceError::Function),
    }
}
