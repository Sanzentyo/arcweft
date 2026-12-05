//! Source formals and bodies used by closed project function instances.

use arcweft_lang_hir::{
    identity::{ExprId, LocalId, PatternId, ScopeId, StmtId, TypeId},
    item::{
        HirFlowItem, HirFunctionBody, HirFunctionItem, HirImplFunction, HirImplMember, HirItemKind,
        HirMethodParameter, HirMethodReceiver, HirParameter,
    },
    module::HirModule,
    project::HirDeclarationBodyRootRole,
    source_index::HirCallableSourceOwner,
    symbol::ImplMethodKind,
};

use super::{RuntimeProjectCallable, RuntimeProjectFunctionBody, RuntimeProjectParameterKind};

/// Borrowed source of a closed executable, selected by the callable's owner.
pub enum RuntimeProjectFunctionSource<'hir> {
    Function(&'hir HirFunctionItem),
    Method(&'hir HirImplFunction),
    Flow(&'hir HirFlowItem),
}

impl<'hir> RuntimeProjectFunctionSource<'hir> {
    pub fn for_callable(
        callable: &RuntimeProjectCallable,
        module: &'hir HirModule,
    ) -> Option<Self> {
        use arcweft_lang_hir::symbol::CallableDeclarationKey;
        let item = module.resolve_item(callable.owner()).ok()?;
        match (callable.declaration(), callable.source_owner(), item.kind()) {
            (
                CallableDeclarationKey::Existing(declaration),
                HirCallableSourceOwner::Item,
                HirItemKind::Function(function),
            ) if declaration.owner().owns_runtime_function_body() => Some(Self::Function(function)),
            (
                CallableDeclarationKey::ImplMethod(method),
                HirCallableSourceOwner::ImplFunction { member },
                HirItemKind::Impl(implementation),
            ) => {
                let kind = if implementation.trait_ref().is_some() {
                    ImplMethodKind::Trait
                } else {
                    ImplMethodKind::Inherent
                };
                let HirImplMember::Function(function) =
                    implementation.members().get(usize::from(member))?
                else {
                    return None;
                };
                (method.kind() == kind
                    && function.name().resolved()?.as_str() == method.method().as_str())
                .then_some(Self::Method(function))
            }
            (
                CallableDeclarationKey::Flow(_),
                HirCallableSourceOwner::Item,
                HirItemKind::Flow(flow),
            ) if !flow.generic_parameters().is_empty() => Some(Self::Flow(flow)),
            _ => None,
        }
    }

    pub const fn role(&self) -> HirDeclarationBodyRootRole {
        match self {
            Self::Function(_) => HirDeclarationBodyRootRole::FunctionBody,
            Self::Method(_) => HirDeclarationBodyRootRole::ImplFunctionBody,
            Self::Flow(_) => HirDeclarationBodyRootRole::FlowBody,
        }
    }

    pub const fn return_type(&self) -> Option<TypeId> {
        match self {
            Self::Function(function) => function.return_type(),
            Self::Method(function) => function.return_type(),
            Self::Flow(flow) => flow.result().authored_type(),
        }
    }

    pub fn groups(&self) -> impl Iterator<Item = RuntimeProjectFormalGroup<'hir>> + '_ {
        let (functions, methods, flow) = match self {
            Self::Function(function) => (function.parameter_groups(), &[][..], None),
            Self::Method(function) => (&[][..], function.parameter_groups(), None),
            Self::Flow(flow) => (&[][..], &[][..], Some(flow.parameters())),
        };
        functions
            .iter()
            .map(|group| RuntimeProjectFormalGroup::Typed(group.parameters()))
            .chain(
                methods
                    .iter()
                    .map(|group| RuntimeProjectFormalGroup::Method(group.parameters())),
            )
            .chain(flow.map(RuntimeProjectFormalGroup::Typed))
    }

    pub fn body(&self) -> Option<RuntimeProjectFunctionBody> {
        if let Self::Flow(flow) = self {
            return Some(RuntimeProjectFunctionBody::Flow {
                scope: flow.body_scope(),
            });
        }
        let (scope, statements, tail) = self.block()?;
        Some(RuntimeProjectFunctionBody::Function {
            scope,
            statements: Box::from(statements),
            tail,
        })
    }

    pub(in crate::semantic_facts) fn matches_body(
        &self,
        body: &RuntimeProjectFunctionBody,
    ) -> bool {
        match body {
            RuntimeProjectFunctionBody::Function {
                scope,
                statements,
                tail,
            } => self.block() == Some((*scope, statements.as_ref(), *tail)),
            RuntimeProjectFunctionBody::Flow { scope } => {
                matches!(self, Self::Flow(flow) if flow.body_scope() == *scope)
            }
        }
    }

    fn block(&self) -> Option<(ScopeId, &'hir [StmtId], ExprId)> {
        let body = match self {
            Self::Function(function) => function.body(),
            Self::Method(function) => function.body()?,
            Self::Flow(_) => return None,
        };
        let HirFunctionBody::Block {
            scope,
            statements,
            tail,
        } = body
        else {
            return None;
        };
        Some((*scope, statements, *tail))
    }
}

pub enum RuntimeProjectFormalGroup<'hir> {
    Typed(&'hir [HirParameter]),
    Method(&'hir [HirMethodParameter]),
}

impl<'hir> RuntimeProjectFormalGroup<'hir> {
    pub const fn parameter_count(&self) -> usize {
        match self {
            Self::Typed(parameters) => parameters.len(),
            Self::Method(parameters) => parameters.len(),
        }
    }

    pub fn parameters(self) -> impl Iterator<Item = RuntimeProjectFormal<'hir>> + 'hir {
        let (typed, methods) = match self {
            Self::Typed(parameters) => (parameters, &[][..]),
            Self::Method(parameters) => (&[][..], parameters),
        };
        typed
            .iter()
            .map(RuntimeProjectFormal::Typed)
            .chain(methods.iter().map(|parameter| match parameter {
                HirMethodParameter::Typed(parameter) => RuntimeProjectFormal::Typed(parameter),
                HirMethodParameter::Receiver(parameter) => {
                    RuntimeProjectFormal::Receiver(parameter)
                }
            }))
    }
}

pub enum RuntimeProjectFormal<'hir> {
    Typed(&'hir HirParameter),
    Receiver(&'hir HirMethodReceiver),
}

impl<'hir> RuntimeProjectFormal<'hir> {
    pub const fn default(&self) -> Option<ExprId> {
        match self {
            Self::Typed(parameter) => parameter.default(),
            Self::Receiver(_) => None,
        }
    }

    pub const fn pattern(&self) -> PatternId {
        match self {
            Self::Typed(parameter) => parameter.pattern(),
            Self::Receiver(parameter) => parameter.pattern(),
        }
    }

    pub const fn source_type(&self) -> Option<TypeId> {
        match self {
            Self::Typed(parameter) => Some(parameter.ty()),
            Self::Receiver(_) => None,
        }
    }

    pub fn kind(&self) -> RuntimeProjectParameterKind {
        match self {
            Self::Typed(parameter) => parameter.kind().into(),
            Self::Receiver(_) => RuntimeProjectParameterKind::Receiver,
        }
    }

    pub const fn locals(&self) -> &'hir [LocalId] {
        match self {
            Self::Typed(parameter) => parameter.locals(),
            Self::Receiver(parameter) => parameter.locals(),
        }
    }
}
