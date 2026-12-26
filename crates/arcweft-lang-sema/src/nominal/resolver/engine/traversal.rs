use std::ops::ControlFlow;

use arcweft_lang_hir::{
    expr::HirBorrowKind,
    identity::TypeId,
    leaf::HirTypeRegion,
    type_ref::{HirFunctionType, HirReferenceType, HirTypeKind},
};
use arcweft_lang_syntax::reference::BorrowKind;

use crate::{
    effect_row::EffectRow,
    effects::EffectSet,
    types::{EntityKind, LifetimeScopeKind, TypeKind, TypePoisonId},
};

use super::{
    BuiltinTypeConstructor, NameResult, NameStep, NodeValue, NominalResolutionLimitKind,
    ResolvedTypeNode, Resolver, SourceContext, StructuralTypeNodeKind, TypeArgumentExpectation,
    TypeNameResolution, TypePoisonOrigin, TypeResolutionFailure, TypeResolutionInputError,
};

#[derive(Clone, Copy)]
enum Operand {
    Unconstrained,
    Type,
    EntityFamily,
}

#[derive(Clone, Copy)]
struct Visit<'world> {
    context: SourceContext<'world>,
    owner: TypeId,
    depth: u16,
    operand: Operand,
}

struct PendingNode<'world> {
    visit: Visit<'world>,
    kind: &'world HirTypeKind,
    syntax_poison: Option<TypePoisonId>,
}

enum Work<'world> {
    Enter(Visit<'world>),
    Finish {
        node: PendingNode<'world>,
        first_child: usize,
    },
    FinishAlias(PendingNode<'world>),
}

impl<'world> Resolver<'_, 'world> {
    /// Charge nodes in source order and publish results in postorder. Alias
    /// targets use the same work stack so both depth limits are independent
    /// of the host thread's stack size.
    pub(super) fn resolve_root(&mut self) -> Result<NodeValue, TypeResolutionInputError> {
        let root = Visit {
            context: SourceContext {
                module: self.input.module(),
                type_argument: false,
            },
            owner: self.input.root(),
            depth: 1,
            operand: Operand::Unconstrained,
        };
        let mut work = vec![Work::Enter(root)];
        let mut values = Vec::new();
        while let Some(task) = work.pop() {
            let (node, result) = match task {
                Work::Enter(visit) => {
                    let node = match self.enter_visit(visit) {
                        ControlFlow::Continue(node) => node,
                        ControlFlow::Break(value) => {
                            values.push((visit.owner, value));
                            continue;
                        }
                    };
                    if let Some(result) = self.resolve_before_children(&node) {
                        (node, result)
                    } else {
                        schedule_children(&mut work, node, values.len());
                        continue;
                    }
                }
                Work::Finish { node, first_child } => {
                    let children = values.split_off(first_child);
                    match self.resolve_kind(&node, children)? {
                        NameStep::Break(result) => (node, result),
                        NameStep::Continue(alias) => {
                            let target = Visit {
                                context: alias.context,
                                owner: alias.target,
                                depth: node.visit.depth.saturating_add(1),
                                operand: Operand::Unconstrained,
                            };
                            self.alias_stack.push(alias);
                            work.push(Work::FinishAlias(node));
                            work.push(Work::Enter(target));
                            continue;
                        }
                    }
                }
                Work::FinishAlias(node) => {
                    let (_, target) = values
                        .pop()
                        .expect("the alias target finished before its use");
                    let result = self.finish_alias(&node.visit.context, node.visit.owner, target);
                    (node, result)
                }
            };
            let Visit {
                context,
                owner,
                operand,
                ..
            } = node.visit;
            let mut value = self.finish_node(&context, owner, result.value, result.outcome);
            if let Some(poison) = node.syntax_poison {
                value.causes = super::canonical_poisons(value.causes.into_iter().chain([poison]));
            }
            // Structural operands are required immediately, before the next
            // sibling can allocate a poison. Generic arguments retain their
            // category until the constructor checks them.
            if matches!(operand, Operand::Type) && value.ty.is_none() {
                let causes = std::mem::take(&mut value.causes);
                value = NodeValue::typed(self.require_type(&context, owner, value), causes);
            }
            values.push((owner, value));
        }
        debug_assert!(self.alias_stack.is_empty());
        debug_assert_eq!(values.len(), 1);
        Ok(values.pop().expect("the root has a resolution result").1)
    }

    fn enter_visit(&mut self, visit: Visit<'world>) -> ControlFlow<NodeValue, PendingNode<'world>> {
        let Visit {
            context,
            owner,
            depth,
            ..
        } = visit;
        if let Some(halted) = self.begin_node(&context, owner, depth) {
            return ControlFlow::Break(halted);
        }
        let ty = context
            .module
            .resolve_type(owner)
            .expect("validated final-HIR type identity remains live");
        let kind = ty.kind();
        if matches!(visit.operand, Operand::EntityFamily)
            && let HirTypeKind::Path(path) = kind
            && let Some(family) = super::direct_name(path).and_then(EntityKind::from_type_name)
        {
            let value = self.finish_node(
                &context,
                owner,
                NodeValue::entity_family(family.clone()),
                TypeNameResolution::EntityFamily(family),
            );
            return ControlFlow::Break(value);
        }
        let syntax_poison =
            (ty.is_poisoned() || matches!(kind, HirTypeKind::Recovery(_))).then(|| {
                let poison = self.allocate_poison();
                self.record_poison(
                    poison,
                    TypePoisonOrigin::SyntaxTypeDiagnostic,
                    context.evidence(owner, true),
                    true,
                );
                poison
            });
        ControlFlow::Continue(PendingNode {
            visit,
            kind,
            syntax_poison,
        })
    }

    fn resolve_before_children(&mut self, node: &PendingNode<'_>) -> Option<NameResult> {
        let Visit { context, owner, .. } = node.visit;
        if owner == self.input.root() && self.input.style_annotation().is_some() {
            let selected = match node.kind {
                HirTypeKind::Path(path) => super::direct_name(path)
                    .and_then(arcweft_view::style::ViewStyleValueKind::from_source_name),
                _ => None,
            };
            return Some(match selected {
                Some(kind) => NameResult {
                    value: NodeValue::typed(
                        TypeKind::CompileTimeStyle(crate::types::CompileTimeStyleType::Value(kind)),
                        [],
                    ),
                    outcome: TypeNameResolution::SpecifiedStyle(kind),
                },
                None => self.failed_name(
                    &context,
                    owner,
                    TypeResolutionFailure::InvalidStyleAnnotation,
                    Vec::new(),
                    Vec::new(),
                ),
            });
        }
        if let HirTypeKind::Generic(generic) = node.kind
            && generic.arguments().len()
                > usize::from(self.input.limits().generic_arguments_per_application())
        {
            let failure = TypeResolutionFailure::Limit {
                kind: NominalResolutionLimitKind::GenericArgumentsPerApplication,
                observed: generic.arguments().len() as u64,
                maximum: u64::from(self.input.limits().generic_arguments_per_application()),
            };
            return Some(self.failed_name(&context, owner, failure, Vec::new(), Vec::new()));
        }
        None
    }

    fn resolve_kind(
        &mut self,
        node: &PendingNode<'_>,
        children: Vec<(TypeId, NodeValue)>,
    ) -> Result<NameStep<'world>, TypeResolutionInputError> {
        let Visit { context, owner, .. } = node.visit;
        let result = match node.kind {
            HirTypeKind::Path(path) => return self.resolve_name(&context, owner, path, children),
            HirTypeKind::Generic(generic) => {
                return self.resolve_name(&context, owner, generic.base(), children);
            }
            HirTypeKind::Never => NameResult {
                value: NodeValue::typed(TypeKind::Never, []),
                outcome: TypeNameResolution::Builtin(BuiltinTypeConstructor::Never),
            },
            HirTypeKind::ConstInt(value) => NameResult {
                value: NodeValue::constant(*value),
                outcome: TypeNameResolution::Structural(StructuralTypeNodeKind::ConstInt),
            },
            HirTypeKind::Recovery(_) => {
                let poison = node.syntax_poison.expect("recovery has a syntax poison");
                NameResult {
                    value: NodeValue::error(poison, []),
                    outcome: TypeNameResolution::Poisoned(poison),
                }
            }
            HirTypeKind::TraitBound(bound) => NameResult {
                value: NodeValue::typed(
                    TypeKind::Unit,
                    children.into_iter().flat_map(|(_, child)| child.causes),
                ),
                outcome: TypeNameResolution::TraitHead(bound.base().clone()),
            },
            _ => {
                let mut causes = Vec::new();
                let types = children.into_iter().map(|(_, child)| {
                    causes.extend(child.causes);
                    child.ty.expect("a structural child has a required type")
                });
                let (ty, outcome) = structural_type(owner, node.kind, types)?;
                NameResult {
                    value: NodeValue::typed(ty, causes),
                    outcome,
                }
            }
        };
        Ok(NameStep::Break(result))
    }

    fn begin_node(
        &mut self,
        context: &SourceContext<'_>,
        owner: TypeId,
        depth: u16,
    ) -> Option<NodeValue> {
        if let Some(poison) = self.global_halt {
            return Some(self.finish_node(
                context,
                owner,
                NodeValue::error(poison, []),
                TypeNameResolution::Poisoned(poison),
            ));
        }
        let alias_target = !self.alias_stack.is_empty();
        if let Err((attempted, maximum)) = self.charge(if alias_target { 2 } else { 1 }) {
            return Some(self.work_overflow_node(context, owner, attempted, maximum));
        }
        if alias_target {
            self.alias_nodes = self.alias_nodes.saturating_add(1);
            if self.alias_nodes > self.input.limits().alias_expansion_nodes() {
                let failure = TypeResolutionFailure::Limit {
                    kind: NominalResolutionLimitKind::AliasExpansionNodes,
                    observed: self.alias_nodes,
                    maximum: self.input.limits().alias_expansion_nodes(),
                };
                return Some(self.failed_node(context, owner, failure, Vec::new()));
            }
        } else {
            self.type_nodes = self.type_nodes.saturating_add(1);
            if self.type_nodes > self.input.limits().type_nodes_per_reference() {
                let failure = TypeResolutionFailure::Limit {
                    kind: NominalResolutionLimitKind::TypeNodesPerReference,
                    observed: self.type_nodes,
                    maximum: self.input.limits().type_nodes_per_reference(),
                };
                let failed = self.failed_node(context, owner, failure, Vec::new());
                self.global_halt = failed.causes.first().copied();
                return Some(failed);
            }
        }
        if depth > self.input.limits().recursive_type_depth() {
            let failure = TypeResolutionFailure::Limit {
                kind: NominalResolutionLimitKind::RecursiveTypeDepth,
                observed: u64::from(depth),
                maximum: u64::from(self.input.limits().recursive_type_depth()),
            };
            return Some(self.failed_node(context, owner, failure, Vec::new()));
        }
        None
    }

    pub(super) fn finish_node(
        &mut self,
        context: &SourceContext<'_>,
        owner: TypeId,
        value: NodeValue,
        outcome: TypeNameResolution,
    ) -> NodeValue {
        let recovered = value.ty.clone();
        let mut resolved = ResolvedTypeNode::new(
            owner,
            !self.alias_stack.is_empty(),
            context.evidence(owner, false),
            context.terminal_evidence(owner),
            context.reference_path(owner),
            recovered,
            outcome,
        );
        if context.type_argument {
            resolved.mark_type_argument();
        }
        self.nodes.push(resolved);
        value
    }

    pub(super) fn require_type(
        &mut self,
        context: &SourceContext<'_>,
        owner: TypeId,
        value: NodeValue,
    ) -> TypeKind {
        value.ty.unwrap_or_else(|| {
            let poison = self.allocate_poison();
            self.record_poison(
                poison,
                TypePoisonOrigin::UpstreamTypeDiagnostic,
                context.evidence(owner, true),
                false,
            );
            TypeKind::Error(poison)
        })
    }
}

fn schedule_children<'world>(
    work: &mut Vec<Work<'world>>,
    node: PendingNode<'world>,
    first_child: usize,
) {
    let mut context = node.visit.context;
    let depth = node.visit.depth.saturating_add(1);
    let kind = node.kind;
    let constructor = if let HirTypeKind::Generic(generic) = kind {
        context.type_argument = true;
        BuiltinTypeConstructor::from_hir_path(generic.base())
    } else {
        None
    };
    work.push(Work::Finish { node, first_child });
    for (index, owner) in kind.direct_type_children().into_iter().enumerate().rev() {
        let operand = match kind {
            HirTypeKind::Generic(_) => {
                let expectation = constructor.and_then(|builtin| {
                    builtin.argument_expectation(
                        u16::try_from(index).expect("checked generic argument limit"),
                    )
                });
                if expectation == Some(TypeArgumentExpectation::EntityFamily) {
                    Operand::EntityFamily
                } else {
                    Operand::Unconstrained
                }
            }
            HirTypeKind::TraitBound(_) => Operand::Unconstrained,
            _ => Operand::Type,
        };
        work.push(Work::Enter(Visit {
            context,
            owner,
            depth,
            operand,
        }));
    }
}

fn structural_type(
    owner: TypeId,
    kind: &HirTypeKind,
    mut types: impl DoubleEndedIterator<Item = TypeKind>,
) -> Result<(TypeKind, TypeNameResolution), TypeResolutionInputError> {
    use TypeNameResolution::Structural;
    Ok(match kind {
        HirTypeKind::Tuple(items) => {
            let ty = if items.is_empty() {
                TypeKind::Unit
            } else {
                TypeKind::Tuple(types.collect())
            };
            (ty, Structural(StructuralTypeNodeKind::Tuple))
        }
        HirTypeKind::Function(function) => {
            let return_type = types
                .next_back()
                .expect("a function ends with its return type");
            let ty =
                TypeKind::function_with_effects(types, return_type, function_effects(function));
            (ty, Structural(StructuralTypeNodeKind::Function))
        }
        HirTypeKind::Choice(_) => (
            TypeKind::Choice(types.collect()),
            Structural(StructuralTypeNodeKind::Choice),
        ),
        HirTypeKind::Projection(projection) => (
            TypeKind::Projection {
                subject: Box::new(types.next().expect("a projection owns its subject")),
                trait_name: None,
                assoc: projection.associated().as_str().to_owned(),
            },
            TypeNameResolution::Projection,
        ),
        HirTypeKind::Reference(reference) => {
            let inner = types.next().expect("a reference owns its referent");
            (
                reference_type(owner, reference, inner)?,
                Structural(StructuralTypeNodeKind::Reference),
            )
        }
        HirTypeKind::Slice(_) => (
            TypeKind::Slice(Box::new(types.next().expect("a slice owns its element"))),
            Structural(StructuralTypeNodeKind::Slice),
        ),
        HirTypeKind::Never
        | HirTypeKind::ConstInt(_)
        | HirTypeKind::Path(_)
        | HirTypeKind::Generic(_)
        | HirTypeKind::TraitBound(_)
        | HirTypeKind::Recovery(_) => unreachable!("non-structural kinds are resolved directly"),
    })
}

fn function_effects(function: &HirFunctionType) -> EffectRow {
    function
        .effects()
        .map_or_else(EffectRow::unknown, |effects| {
            EffectSet::from_labels(
                effects
                    .effects()
                    .iter()
                    .map(arcweft_lang_hir::type_ref::HirEffectName::as_str),
            )
            .map_or_else(|_| EffectRow::unknown(), EffectRow::closed)
        })
}

fn reference_type(
    owner: TypeId,
    reference: &HirReferenceType,
    inner: TypeKind,
) -> Result<TypeKind, TypeResolutionInputError> {
    let kind = match reference.kind() {
        HirBorrowKind::Shared => BorrowKind::Shared,
        HirBorrowKind::Mutable => BorrowKind::Mutable,
    };
    let lifetime = match reference.region() {
        Some(HirTypeRegion::Named(region)) => Some(
            LifetimeScopeKind::parse(region.name().as_str()).map_err(|reason| {
                TypeResolutionInputError::InvalidLifetimeScope {
                    root: owner,
                    reason,
                }
            })?,
        ),
        Some(HirTypeRegion::Elided(_)) | None => None,
    };
    Ok(TypeKind::BorrowRef {
        kind,
        lifetime,
        inner: Box::new(inner),
    })
}
