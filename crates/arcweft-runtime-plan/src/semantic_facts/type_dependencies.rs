//! Normalized type dependencies of executable facts in every semantic scope.
//!
//! A fact's result type is only one dependency. Calls, nominal schemas,
//! captures and nested executable catalogs retain additional owned types that
//! must enter the same transaction type graph before any body is lowered.

use super::{
    RuntimeClosureCaptureFact, RuntimeClosureInstanceFact, RuntimeClosureParameterFact,
    RuntimeContentFragmentFact, RuntimeDialogueApplication, RuntimeDialogueEffectTrigger,
    RuntimeDialogueValueExpression, RuntimeExecutableCaptureFact, RuntimeExecutableTypeProjection,
    RuntimeImplicitCallableBodyFact, RuntimeIteratorFact, RuntimeNormalizedType,
    RuntimeProjectAttachedDefaultCapture, RuntimeProjectCallable, RuntimeProjectContinuationAbi,
    RuntimeProjectFunctionExpressionPayload, RuntimeProjectFunctionInstanceFact,
    RuntimeProjectFunctionInstanceSemanticFacts, RuntimeProjectFunctionPatternPayload,
    RuntimeProjectFunctionStatementPayload, RuntimeRecordExpressionFact, RuntimeRecordPatternFact,
    RuntimeResolvedAttachedContent, RuntimeResolvedCall, RuntimeResolvedCallDispatch,
    RuntimeResolvedCallOperand, RuntimeResolvedHostCallOwner, RuntimeResolvedNominalRecordField,
    RuntimeResolvedStaticCallTarget, RuntimeResolvedValue, RuntimeStandardMapCollection,
    RuntimeTryFact,
};

impl RuntimeDialogueApplication {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend([
            self.target().source_type(),
            self.target().dialogue_type(),
            self.line_result(),
        ]);
    }
}

impl RuntimeProjectCallable {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        if let Some(attached) = self.attached_content_abi() {
            roots.extend([attached.binding_ty(), attached.abi_ty()]);
        }
    }
}

impl RuntimeResolvedValue {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        match self {
            Self::ProjectCallable { callable, .. } => callable.append_normalized_types(roots),
            Self::Local(_)
            | Self::RegistryRead(_)
            | Self::LifetimePromotion { .. }
            | Self::ExternalCallable(_)
            | Self::Place(_)
            | Self::Entity(_)
            | Self::DialogueLine(_)
            | Self::Intrinsic(_)
            | Self::Registered(_)
            | Self::Constant(_) => {}
        }
    }
}

impl RuntimeResolvedCall {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend(self.operands().iter().map(RuntimeResolvedCallOperand::ty));
        roots.extend(
            self.attached_content()
                .map(RuntimeResolvedAttachedContent::ty),
        );
        self.dispatch().append_normalized_types(roots);
        if let Some(plan) = self.project_function() {
            roots.push(plan.application_type());
            roots.extend(
                plan.input_specialization()
                    .map(super::RuntimeProjectFunctionCallSpecialization::source),
            );
            for parameter in plan.current_group_materialization() {
                roots.extend([parameter.abi_ty(), parameter.binding_ty()]);
            }
            roots.extend(plan.input().function_type());
            roots.extend(
                plan.input()
                    .continuation_abi()
                    .into_iter()
                    .flat_map(RuntimeProjectContinuationAbi::prefix_types),
            );
            roots.extend(plan.outcome().function_type());
            roots.extend(
                plan.outcome()
                    .continuation_abi()
                    .into_iter()
                    .flat_map(RuntimeProjectContinuationAbi::prefix_types),
            );
            plan.callable().append_normalized_types(roots);
        }
    }
}

impl RuntimeResolvedCallDispatch {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        match self {
            Self::Static(target) => target.append_normalized_types(roots),
            Self::Value { .. } => {}
        }
    }
}

impl RuntimeResolvedStaticCallTarget {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        match self {
            Self::PresentationFactory {
                resource_type,
                body_type,
                ..
            }
            | Self::PresentationView {
                resource_type,
                body_type,
                ..
            } => roots.extend([resource_type, body_type]),
            Self::StandardMapPrefix(map) => {
                if let Some(collection) = map.collection() {
                    collection.append_normalized_types(roots);
                }
            }
            Self::StandardMap(map) => {
                if let Some(collection) = map.collection() {
                    collection.append_normalized_types(roots);
                }
            }
            Self::Declaration(callable) => callable.append_normalized_types(roots),
            Self::FlowTransfer(target) => target.callable.append_normalized_types(roots),
            Self::Variant(variant) => variant.owner().append_normalized_types(roots),
            Self::RecordConstructor { record, .. } => {
                roots.extend(
                    record
                        .fields()
                        .iter()
                        .map(super::RuntimeResolvedNominalRecordField::ty),
                );
            }
            Self::Host(host) => match host.owner() {
                RuntimeResolvedHostCallOwner::ExternCapability { callable, .. } => {
                    callable.append_normalized_types(roots);
                }
                RuntimeResolvedHostCallOwner::Agent { .. } => {}
            },
            Self::Intrinsic(_)
            | Self::PresentationSlot(_)
            | Self::PresentationHandleMethod { .. }
            | Self::Format(_)
            | Self::VecPopFront
            | Self::VecPop
            | Self::VecPush
            | Self::Traverse
            | Self::ProgramNeed(_)
            | Self::Agent(_)
            | Self::AgentProbeComparison(_)
            | Self::AgentDiagnosticsHasError
            | Self::AgentFieldMethod(_)
            | Self::Reduction(_)
            | Self::CharacterDialogue(_)
            | Self::TraitMethod { .. }
            | Self::Line(_)
            | Self::Registered(_) => {}
        }
    }
}

impl RuntimeStandardMapCollection {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        let iteration = self.iteration();
        roots.extend([
            iteration.item(),
            iteration.iterator(),
            iteration.next_value(),
            iteration.step(),
            self.accumulator(),
        ]);
    }
}

impl RuntimeRecordExpressionFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend(
            self.nominal()
                .fields()
                .iter()
                .map(RuntimeResolvedNominalRecordField::ty),
        );
    }
}

impl RuntimeRecordPatternFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        match (self.nominal(), self.structural()) {
            (Some(nominal), None) => roots.extend(
                nominal
                    .fields()
                    .iter()
                    .map(RuntimeResolvedNominalRecordField::ty),
            ),
            (None, Some(structural)) => roots.push(structural),
            _ => unreachable!("record pattern fact has one exact owner"),
        }
    }
}

impl RuntimeTryFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend([
            self.carrier_type(),
            self.carrier().success(),
            self.boundary_type(),
        ]);
        roots.extend(self.carrier().residual());
    }
}

impl RuntimeIteratorFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        match self {
            Self::Builtin(builtin) => roots.extend([
                builtin.item(),
                builtin.iterator(),
                builtin.next_value(),
                builtin.step(),
            ]),
            Self::Witness(witness) => roots.extend([witness.item(), witness.iterator()]),
        }
    }
}

impl RuntimeContentFragmentFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend(self.values().iter().map(RuntimeDialogueValueExpression::ty));
        for effect in self.effects() {
            roots.push(effect.callable_type());
            roots.extend(
                effect
                    .captures()
                    .iter()
                    .map(RuntimeExecutableCaptureFact::ty),
            );
            if let RuntimeDialogueEffectTrigger::Delay {
                duration_type,
                schedule_handle_type,
                ..
            } = effect.trigger()
            {
                roots.extend([duration_type, schedule_handle_type]);
            }
            roots.push(effect.operation().result());
            if let Some(operation) = effect.operation().evaluated_effect_operation() {
                operation
                    .effect()
                    .visit_operand_types(&mut |ty| roots.push(ty));
            }
        }
    }
}

impl RuntimeProjectFunctionInstanceFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.push(self.callable_type());
        roots.extend(
            self.parameters()
                .iter()
                .flat_map(|parameter| [parameter.abi_ty(), parameter.binding_ty()]),
        );
        if let Some(default) = self.attached_default() {
            roots.push(default.result());
            roots.extend(
                default
                    .captures()
                    .iter()
                    .map(RuntimeProjectAttachedDefaultCapture::binding_ty),
            );
        }
        self.semantics().append_normalized_types(roots);
    }
}

impl RuntimeClosureInstanceFact {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.push(self.function_type());
        roots.extend(
            self.parameters()
                .iter()
                .map(RuntimeClosureParameterFact::ty),
        );
        roots.extend(self.captures().iter().map(RuntimeClosureCaptureFact::ty));
        self.semantics().append_normalized_types(roots);
    }
}

impl RuntimeProjectFunctionInstanceSemanticFacts {
    pub(super) fn append_normalized_types<'a>(
        &'a self,
        roots: &mut Vec<&'a RuntimeNormalizedType>,
    ) {
        roots.extend(
            self.type_projection()
                .iter()
                .filter_map(RuntimeExecutableTypeProjection::ty),
        );
        for expression in self.expressions() {
            roots.extend(
                expression
                    .specialization()
                    .map(super::RuntimeCallableValueSpecialization::source),
            );
            expression.payload().append_normalized_types(roots);
            if let Some(scope) = expression.scope() {
                scope.append_normalized_types(roots);
            }
        }
        for pattern in self.patterns() {
            pattern.payload().append_normalized_types(roots);
        }
        for statement in self.statements() {
            statement.payload().append_normalized_types(roots);
        }
    }
}

impl RuntimeProjectFunctionExpressionPayload {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        match self {
            Self::Value(value) => value.append_normalized_types(roots),
            Self::NominalRecord(record) => record.append_normalized_types(roots),
            Self::Variant(variant) => variant.owner().append_normalized_types(roots),
            Self::Call(call) => call.append_normalized_types(roots),
            Self::EvaluatedEffect { operation, .. } => {
                roots.push(operation.result());
                operation
                    .effect()
                    .visit_operand_types(&mut |ty| roots.push(ty));
            }
            Self::Try(tried) => tried.append_normalized_types(roots),
            Self::ImplicitCallable { callable, body } => {
                roots.extend([callable.parameter(), callable.result()]);
                roots.extend(callable.call_result());
                match body {
                    RuntimeImplicitCallableBodyFact::Call(call) => {
                        call.append_normalized_types(roots)
                    }
                    RuntimeImplicitCallableBodyFact::Try(tried) => {
                        tried.append_normalized_types(roots)
                    }
                    RuntimeImplicitCallableBodyFact::NominalRecord(record) => {
                        record.append_normalized_types(roots)
                    }
                    RuntimeImplicitCallableBodyFact::Plain
                    | RuntimeImplicitCallableBodyFact::Select(_)
                    | RuntimeImplicitCallableBodyFact::Pipe(_) => {}
                }
            }
            Self::DialogueApplication {
                application,
                fragments,
            } => {
                application.append_normalized_types(roots);
                for fragment in fragments {
                    fragment.append_normalized_types(roots);
                }
            }
            Self::ContentApplication { fragments } => {
                for fragment in fragments {
                    fragment.append_normalized_types(roots);
                }
            }
            Self::Closure(closure) => closure.append_normalized_types(roots),
            Self::Structural
            | Self::Consumed
            | Self::Literal(_)
            | Self::ResidualValue(_)
            | Self::Select(_)
            | Self::PostfixCandidate(_)
            | Self::Await(_)
            | Self::Thread
            | Self::Choice(_)
            | Self::Pipe(_) => {}
        }
    }
}

impl RuntimeProjectFunctionPatternPayload {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        match self {
            Self::NominalRecord(record) => record.append_normalized_types(roots),
            Self::Variant(variant) => variant.owner().append_normalized_types(roots),
            Self::Structural | Self::Literal(_) | Self::Entity(_) | Self::TypedBinding => {}
        }
    }
}

impl RuntimeProjectFunctionStatementPayload {
    fn append_normalized_types<'a>(&'a self, roots: &mut Vec<&'a RuntimeNormalizedType>) {
        match self {
            Self::Assignment(assignment) => {
                roots.push(assignment.value_type());
            }
            Self::RegistryWrite(write) => roots.push(write.value_type()),
            Self::Defer(defer) => roots.extend(
                defer
                    .captures()
                    .iter()
                    .map(RuntimeExecutableCaptureFact::ty),
            ),
            Self::Iteration(iteration) => iteration.append_normalized_types(roots),
            Self::Scope(scope) => scope.append_normalized_types(roots),
            Self::Structural
            | Self::EvaluatedEffect(_)
            | Self::Assertion(_)
            | Self::ControlTransfer
            | Self::Trigger(_)
            | Self::UnsafeAudit
            | Self::Select
            | Self::SourceLocale
            | Self::Include(_)
            | Self::Suspension(_)
            | Self::Yield => {}
        }
    }
}
