//! Exhaustive Flow metadata and balanced body traversal.

use super::{RuntimeBodySemanticContext, RuntimeBodySemanticError};
use crate::plan::construction::task_coordinates::{
    RuntimeTaskPlanBuildCoordinate, RuntimeTaskPlanCoordinateOwner,
};
use crate::plan::{self, FlowOp};
use crate::task::semantic::TaskSemanticEncoder;

/// Original producer leaves carry the aggregate's opaque source coordinate.
/// The visitor validates its owner and encodes only its ordinal, independently
/// of the completed task key.
#[derive(Clone, Copy)]
pub(crate) enum RuntimeBodyTaskSource<'a> {
    Producer(&'a crate::task::NeedProducerTemplate),
    ProgramProducer {
        producer: &'a crate::task::NeedProducerDefinition,
        delivery: crate::task::ProgramTaskDelivery,
    },
    Host(&'a plan::RuntimeHostCallTarget),
    Start(&'a plan::RuntimeNeedProducerStartTarget),
    Timeout(&'a plan::RuntimeNeedTimeoutTarget<crate::value::RuntimeExpr>),
}

impl<'a> RuntimeBodyTaskSource<'a> {
    pub(crate) const fn producer_definition(
        &self,
    ) -> Option<&'a crate::task::NeedProducerDefinition> {
        match self {
            Self::Producer(template) => Some(&template.definition),
            Self::ProgramProducer { producer, .. } => Some(producer),
            Self::Timeout(target) => Some(target.producer()),
            Self::Host(_) | Self::Start(_) => None,
        }
    }
    pub(in crate::plan) fn control_identity(
        &self,
        meter: &mut crate::task::semantic::TaskSemanticMeter,
    ) -> Result<crate::plan::RuntimeControlEffectIdentity, RuntimeBodySemanticError> {
        let mut encoder = TaskSemanticEncoder::new(b"arcweft.task.source-control.v1\0", meter);
        encoder.status()?;
        match self {
            Self::Host(target) => {
                encoder.tag(0);
                target.encode_control_metadata(&mut encoder);
            }
            Self::Producer(producer) => {
                encoder.tag(1);
                producer.encode_control_metadata(&mut encoder);
            }
            Self::ProgramProducer { producer, delivery } => {
                encoder.tag(3);
                encoder.tag(delivery.semantic_tag());
                producer.encode_control_metadata(&mut encoder);
            }
            Self::Start(target) => {
                encoder.tag(2);
                target.plan().encode_control_metadata(&mut encoder);
            }
            Self::Timeout(target) => {
                encoder.tag(4);
                target.producer().encode_control_metadata(&mut encoder);
            }
        }
        Ok(
            crate::plan::RuntimeControlEffectIdentity::from_checked_digest(
                *encoder.finish()?.as_bytes(),
            ),
        )
    }

    pub(crate) fn coordinate(&self) -> &RuntimeTaskPlanBuildCoordinate {
        match self {
            Self::Producer(producer) => &producer.definition.plan,
            Self::ProgramProducer { producer, .. } => &producer.plan,
            Self::Host(target) => &target.producer.plan,
            Self::Start(target) => target.task_plan(),
            Self::Timeout(target) => &target.producer().plan,
        }
    }
}

impl RuntimeBodySemanticContext<'_> {
    pub(crate) fn write_flow(
        &self,
        encoder: &mut TaskSemanticEncoder<'_>,
        ops: &[FlowOp],
        task_owner: &RuntimeTaskPlanCoordinateOwner,
    ) -> Result<(), RuntimeBodySemanticError> {
        use plan::flow_ops::RuntimeFlowTreeEvent as Event;
        plan::flow_ops::try_visit_ops_events(ops, &mut |event| {
            encoder.status()?;
            match event {
                Event::EnterBody { role, ops } => {
                    encoder.enter_element();
                    encoder.tag(0);
                    role.encode_semantic_path(encoder);
                    encoder.count(ops.len());
                }
                Event::ExitBody => encoder.tag(1),
                Event::EnterOperation { ordinal, op } => {
                    encoder.enter_element();
                    encoder.tag(2);
                    encoder.count(ordinal);
                    self.write_flow_metadata(encoder, op, task_owner)?;
                    op.try_visit_value_roots(&mut |role, node| {
                        encoder.enter_element();
                        role.encode_semantic_path(encoder);
                        self.write_node(encoder, node)
                    })?;
                }
                Event::ExitOperation => encoder.tag(3),
            }
            encoder.status().map_err(Into::into)
        })
    }

    #[expect(
        clippy::too_many_lines,
        reason = "one exhaustive Flow operation metadata algebra; owned body/value traversal remains on shared owners"
    )]
    fn write_flow_metadata(
        &self,
        encoder: &mut TaskSemanticEncoder<'_>,
        op: &FlowOp,
        task_owner: &RuntimeTaskPlanCoordinateOwner,
    ) -> Result<(), RuntimeBodySemanticError> {
        encoder.tag(op.semantic_tag());
        match op {
            FlowOp::ReceiveAction { channel, result } => {
                self.write_local(encoder, *channel)?;
                self.write_local(encoder, *result)?;
            }
            FlowOp::StandardTransform(control) => {
                encoder.tag(control.family().semantic_tag());
                self.write_local(encoder, control.source())?;
                self.write_local(encoder, control.mapping())?;
                self.write_local(encoder, control.result())?;
                match control.completion() {
                    plan::RuntimeTransformCompletion::Collection => encoder.tag(0),
                    plan::RuntimeTransformCompletion::Sum { map_operations } => {
                        encoder.tag(1);
                        encoder.count(map_operations);
                    }
                }
            }
            FlowOp::FormatOperandAttempt {
                attempt, parameter, ..
            } => {
                self.write_format_attempt(encoder, *attempt)?;
                encoder.count(parameter.index());
            }
            FlowOp::Assign { place, .. } => self.write_assignment(encoder, place)?,
            FlowOp::LineOperation { binding, operation } => {
                encoder.tag(u8::from(binding.is_some()));
                self.write_line_operation(encoder, operation)?;
            }
            FlowOp::Dialogue {
                content, result, ..
            } => {
                self.write_dialogue_content(encoder, *content)?;
                self.write_type(encoder, result.ty())?;
            }
            FlowOp::Choice {
                id,
                options,
                selection,
            } => {
                Self::write_optional_string(encoder, id.as_deref());
                encoder.tag(u8::from(selection.is_some()));
                if let Some(local) = selection {
                    self.write_local(encoder, *local)?;
                }
                encoder.count(options.len());
                for option in options {
                    encoder.enter_element();
                    encoder.string(option.id.as_str());
                    encoder.string(&option.label);
                    let conditions = &option.conditions;
                    for local in conditions.slots() {
                        encoder.tag(u8::from(local.is_some()));
                        if let Some(local) = local {
                            self.write_local(encoder, local)?;
                        }
                    }
                    encoder.tag(u8::from(option.target.is_some()));
                    if let Some(target) = &option.target {
                        self.write_flow_target(encoder, target)?;
                    }
                    encoder.tag(u8::from(option.out.is_some()));
                    if let Some(out) = &option.out {
                        Self::write_optional_string(encoder, out.label.as_deref());
                        encoder.string(&out.value);
                    }
                    encoder.count(option.effects.len());
                    for effect in &option.effects {
                        encoder.enter_element();
                        effect.encode_body_metadata(encoder)?;
                    }
                }
            }
            FlowOp::Await {
                binding, observers, ..
            } => {
                encoder.tag(u8::from(binding.is_some()));
                encoder.count(observers.len());
            }
            FlowOp::StartNeedProducer { target, .. } => {
                self.write_host_arguments_metadata(encoder, target.arguments())?;
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::Start(target),
                    task_owner,
                )?;
            }
            FlowOp::NeedTimeout { target, .. } => {
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::Timeout(target),
                    task_owner,
                )?;
            }
            FlowOp::HostCall { binding, target } => {
                encoder.tag(u8::from(binding.is_some()));
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::Host(target),
                    task_owner,
                )?;
                self.write_type(encoder, target.result)?;
                self.write_host_arguments_metadata(encoder, &target.args)?;
            }
            FlowOp::ProgramTask {
                template:
                    crate::plan::RuntimeProgramTaskTemplate {
                        producer,
                        delivery,
                        effects,
                        captures,
                        body,
                        ..
                    },
                ..
            } => {
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::ProgramProducer {
                        producer,
                        delivery: *delivery,
                    },
                    task_owner,
                )?;
                encoder.tag(delivery.semantic_tag());
                encoder.count(effects.len());
                for effect in effects.iter() {
                    encoder.enter_element();
                    encoder.string(effect.as_str());
                }
                encoder.count(captures.len());
                for capture in captures {
                    encoder.enter_element();
                    encoder.tag(capture.mode.semantic_tag());
                    self.write_local(encoder, capture.local)?;
                }
                match body {
                    plan::RuntimeProgramTaskBody::Flow(_) => encoder.tag(0),
                    plan::RuntimeProgramTaskBody::Fanout(fanout) => {
                        encoder.tag(1);
                        encoder.count(fanout.worker.effects.len());
                        for effect in fanout.worker.effects.iter() {
                            encoder.enter_element();
                            encoder.string(effect.as_str());
                        }
                        self.write_local(encoder, fanout.source)?;
                        self.write_local(encoder, fanout.limit)?;
                        self.write_local(encoder, fanout.item)?;
                        let aggregate = producer.outcome().payload_semantic_identity();
                        let child = fanout.worker.producer.outcome().payload_semantic_identity();
                        crate::program_types::RuntimeProgramTypes::Plan(self.plan)
                            .fanout_output_kind(aggregate, child)
                            .map_err(|_| RuntimeBodySemanticError::InvalidFanoutOutput {
                                aggregate,
                                child,
                            })?;
                        Self::write_task_reference(
                            encoder,
                            RuntimeBodyTaskSource::ProgramProducer {
                                producer: &fanout.worker.producer,
                                delivery: fanout.worker.delivery,
                            },
                            task_owner,
                        )?;
                        encoder.tag(fanout.worker.delivery.semantic_tag());
                        encoder.count(fanout.worker.captures.len());
                        for capture in &fanout.worker.captures {
                            encoder.enter_element();
                            encoder.tag(capture.mode.semantic_tag());
                            self.write_local(encoder, capture.local)?;
                        }
                    }
                }
            }
            FlowOp::AwaitMany {
                binding,
                target,
                pending,
            } => {
                let aggregate = target.base.outcome().payload_semantic_identity();
                let child = target.child.outcome().payload_semantic_identity();
                crate::program_types::RuntimeProgramTypes::Plan(self.plan)
                    .fanout_output_kind(aggregate, child)
                    .map_err(|_| RuntimeBodySemanticError::InvalidFanoutOutput {
                        aggregate,
                        child,
                    })?;
                encoder.tag(u8::from(binding.is_some()));
                self.write_local(encoder, target.item_binding)?;
                encoder.ordinal(target.limit);
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::Producer(&target.base),
                    task_owner,
                )?;
                Self::write_task_reference(
                    encoder,
                    RuntimeBodyTaskSource::Producer(&target.child),
                    task_owner,
                )?;
                encoder.count(pending.len());
                for effect in pending {
                    encoder.enter_element();
                    effect.encode_body_metadata(encoder)?;
                }
            }
            FlowOp::ProjectCall { site } => self.write_project_call(encoder, *site)?,
            FlowOp::ApplyGroup { args, .. } => self.write_call_arguments(encoder, args)?,
            FlowOp::IfLet { guard, .. } | FlowOp::WhileLet { guard, .. } => {
                encoder.tag(u8::from(guard.is_some()));
            }
            FlowOp::Match { arms, .. } => {
                encoder.count(arms.len());
                for arm in arms {
                    encoder.enter_element();
                    encoder.tag(u8::from(arm.guard.is_some()));
                    if let Some(guard) = &arm.guard {
                        self.write_local(encoder, guard.candidate)?;
                        self.write_type(encoder, guard.result)?;
                        encoder.tag(u8::from(guard.condition.is_some()));
                        encoder.count(guard.copy_locals.len());
                        for local in &guard.copy_locals {
                            encoder.enter_element();
                            self.write_local(encoder, *local)?;
                        }
                    }
                }
            }
            FlowOp::Loop { result, .. } => encoder.tag(u8::from(result.is_some())),
            FlowOp::For { evidence, .. } => self.write_iterator(encoder, evidence)?,
            FlowOp::Break { depth, value } => {
                encoder.count(*depth as usize);
                encoder.tag(u8::from(value.is_some()));
            }
            FlowOp::Continue { depth } => encoder.count(*depth as usize),
            FlowOp::Goto(transfer) => {
                match &transfer.target {
                    crate::plan::RuntimeFlowTransferTarget::Static(target) => {
                        encoder.tag(0);
                        self.write_flow_target(encoder, target)?;
                    }
                    crate::plan::RuntimeFlowTransferTarget::Dynamic(_) => encoder.tag(1),
                }
                encoder.count(transfer.arguments.len());
                for argument in &transfer.arguments {
                    encoder.enter_element();
                    encoder.count(argument.parameter.position() as usize);
                }
            }
            FlowOp::Return(value) | FlowOp::CancelCleanup { key: value } => encoder.string(value),
            FlowOp::Effect(effect) => effect.encode_body_metadata(encoder)?,
            FlowOp::EvaluatedEffect(effect) => effect.encode_body_metadata(encoder),
            FlowOp::RegisterCleanup { key, effect } => {
                encoder.string(key);
                effect.encode_body_metadata(encoder)?;
            }
            FlowOp::RegisterDefer {
                site,
                outcome,
                captures,
                owner,
            } => {
                let function = self.plan.defer_function_site(*site).ok_or_else(|| {
                    encoder.reject_owner();
                    RuntimeBodySemanticError::MissingRow {
                        table: "defer sites",
                        ordinal: site.index(),
                    }
                })?;
                self.write_function_reference(encoder, function)?;
                encoder.tag(match outcome {
                    crate::line_task::RuntimeDeferOutcomeFilter::Always => 0,
                    crate::line_task::RuntimeDeferOutcomeFilter::Completed => 1,
                    crate::line_task::RuntimeDeferOutcomeFilter::Cancelled => 2,
                    crate::line_task::RuntimeDeferOutcomeFilter::Failed => 3,
                });
                encoder.tag(match owner {
                    plan::RuntimeDeferOwner::CurrentScope => 0,
                    plan::RuntimeDeferOwner::LineRoot => 1,
                });
                encoder.count(captures.len());
            }
            FlowOp::Let { .. }
            | FlowOp::LetElse { .. }
            | FlowOp::CommitDialogueResult { .. }
            | FlowOp::SelectDialogueResult { .. }
            | FlowOp::If { .. }
            | FlowOp::While { .. }
            | FlowOp::Scope { .. }
            | FlowOp::ReturnExpr(_)
            | FlowOp::EnterScope { .. }
            | FlowOp::ExitScope
            | FlowOp::ExitScopeBind { .. }
            | FlowOp::Noop => {}
        }
        encoder.status().map_err(Into::into)
    }

    fn write_task_reference(
        encoder: &mut TaskSemanticEncoder<'_>,
        source: RuntimeBodyTaskSource<'_>,
        owner: &RuntimeTaskPlanCoordinateOwner,
    ) -> Result<(), RuntimeBodySemanticError> {
        encoder.status()?;
        encoder.enter_element();
        encoder.tag(0);
        encoder.status()?;
        let coordinate = source.coordinate();
        if !owner.contains(coordinate) {
            encoder.reject_owner();
            return Err(RuntimeBodySemanticError::ForeignTaskCoordinate);
        }
        encoder.ordinal(coordinate.ordinal());
        encoder.status().map_err(Into::into)
    }

    fn write_host_arguments_metadata(
        &self,
        encoder: &mut TaskSemanticEncoder<'_>,
        arguments: &[crate::task::RuntimeHostArgumentTemplate],
    ) -> Result<(), RuntimeBodySemanticError> {
        encoder.count(arguments.len());
        for (ordinal, argument) in arguments.iter().enumerate() {
            encoder.enter_element();
            encoder.count(ordinal);
            encoder.tag(argument.semantic_tag());
            encoder.digest(argument.identity().as_bytes());
            self.write_type(encoder, argument.value().ty())?;
        }
        encoder.status().map_err(Into::into)
    }

    fn write_optional_string(encoder: &mut TaskSemanticEncoder<'_>, value: Option<&str>) {
        encoder.tag(u8::from(value.is_some()));
        if let Some(value) = value {
            encoder.string(value);
        }
    }

    fn write_flow_target(
        &self,
        encoder: &mut TaskSemanticEncoder<'_>,
        target: &plan::FlowRuntimeId,
    ) -> Result<(), RuntimeBodySemanticError> {
        let flow = self.plan.flows.flow(target).ok_or_else(|| {
            encoder.reject_owner();
            RuntimeBodySemanticError::MissingRow {
                table: "flow targets",
                ordinal: self.plan.flows().len(),
            }
        })?;
        encoder.digest(flow.definition().as_bytes());
        encoder.status().map_err(Into::into)
    }
}
