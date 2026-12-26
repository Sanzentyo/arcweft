//! Typed semantic identities produced by nominal type resolution.

use arcweft_lang_hir::{
    leaf::{HirPath, HirPathRoot, HirPathSegment},
    symbol::{CallableDeclarationKey, nominal::ProjectNominalDeclarationId},
};
use arcweft_source::SourceSpan;
use std::sync::Arc;

use crate::env::nominal::{AcceptedNominalId, OpenNominalRuleId};

use super::{CanonicalEffects, StandardTransform, TransformOperation, TypeEffectDomain, TypeKind};

/// Resolver-local evidence that a semantic type node has already failed.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct TypePoisonId(u32);

/// Declaration or detached scope that owns one semantic generic parameter.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum GenericParameterOwnerId {
    Callable(CallableDeclarationKey),
    Nominal(ProjectNominalDeclarationId),
    AcceptedNominal(AcceptedNominalId),
    AcceptedSource(SourceSpan),
    Detached(DetachedGenericOwnerId),
    LanguageIntrinsic(LanguageIntrinsicGenericOwner),
}

/// Language-owned intrinsic family that owns closed generic parameters.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum LanguageIntrinsicGenericOwner {
    OptionConstructor,
    ResultConstructor,
    StandardTransform(StandardTransform),
    CollectionCollect,
    CollectionTraverse,
    FxExists,
    AgentSignal,
    AgentMetric,
    Drop,
    DropWithPolicy,
    DropOptional,
    OnDrop,
    SignalWrite,
    MetricWrite,
    DataShape,
    DataEncode,
    DataDecode,
    ViewHandlerResult,
    ActionEmit,
    ActionReceive,
    DialogueLinePlan,
    NeedTimeout,
}

impl LanguageIntrinsicGenericOwner {
    pub const ALL: [Self; 34] = [
        Self::OptionConstructor,
        Self::ResultConstructor,
        Self::StandardTransform(StandardTransform::Vec(TransformOperation::Map)),
        Self::StandardTransform(StandardTransform::Seq(TransformOperation::Map)),
        Self::StandardTransform(StandardTransform::Array(TransformOperation::Map)),
        Self::StandardTransform(StandardTransform::Slice(TransformOperation::Map)),
        Self::StandardTransform(StandardTransform::OptionMap),
        Self::StandardTransform(StandardTransform::ResultMap),
        Self::StandardTransform(StandardTransform::NeedMap),
        Self::StandardTransform(StandardTransform::ParserMap),
        Self::StandardTransform(StandardTransform::StreamMap),
        Self::StandardTransform(StandardTransform::Vec(TransformOperation::Filter)),
        Self::StandardTransform(StandardTransform::Seq(TransformOperation::Filter)),
        Self::StandardTransform(StandardTransform::Array(TransformOperation::Filter)),
        Self::StandardTransform(StandardTransform::Slice(TransformOperation::Filter)),
        Self::CollectionCollect,
        Self::CollectionTraverse,
        Self::FxExists,
        Self::AgentSignal,
        Self::AgentMetric,
        Self::Drop,
        Self::DropWithPolicy,
        Self::DropOptional,
        Self::OnDrop,
        Self::SignalWrite,
        Self::MetricWrite,
        Self::DataShape,
        Self::DataEncode,
        Self::DataDecode,
        Self::ViewHandlerResult,
        Self::ActionEmit,
        Self::ActionReceive,
        Self::DialogueLinePlan,
        Self::NeedTimeout,
    ];

    /// Canonical version-1 semantic tag owned by this closed family.
    pub const fn semantic_tag(self) -> u8 {
        match self {
            Self::OptionConstructor => 0,
            Self::ResultConstructor => 1,
            Self::StandardTransform(family) => family.intrinsic_owner_tag(),
            Self::CollectionCollect => 23,
            Self::CollectionTraverse => 25,
            Self::FxExists => 11,
            Self::AgentSignal => 12,
            Self::AgentMetric => 13,
            Self::Drop => 14,
            Self::DropWithPolicy => 15,
            Self::DropOptional => 16,
            Self::OnDrop => 17,
            Self::SignalWrite => 18,
            Self::MetricWrite => 19,
            Self::DataShape => 20,
            Self::DataEncode => 21,
            Self::DataDecode => 22,
            Self::ViewHandlerResult => 24,
            Self::ActionEmit => 26,
            Self::ActionReceive => 27,
            Self::DialogueLinePlan => 28,
            Self::NeedTimeout => 29,
        }
    }

    pub(crate) const fn generic_arity(self) -> (u16, u16) {
        match self {
            Self::OptionConstructor
            | Self::CollectionCollect
            | Self::FxExists
            | Self::AgentSignal
            | Self::AgentMetric
            | Self::Drop
            | Self::DropWithPolicy
            | Self::DropOptional
            | Self::OnDrop
            | Self::SignalWrite
            | Self::MetricWrite
            | Self::DataShape
            | Self::DataEncode
            | Self::DataDecode
            | Self::ViewHandlerResult
            | Self::ActionEmit
            | Self::ActionReceive
            | Self::DialogueLinePlan
            | Self::NeedTimeout => (1, 0),
            Self::ResultConstructor | Self::CollectionTraverse => (2, 0),
            Self::StandardTransform(family) => family.generic_arity(),
        }
    }

    pub(crate) const fn generic_effect_arity(self) -> u32 {
        match self {
            Self::CollectionTraverse => 1,
            _ => 0,
        }
    }

    const fn source_label(self) -> &'static str {
        match self {
            Self::OptionConstructor => "language.option-constructor",
            Self::ResultConstructor => "language.result-constructor",
            Self::StandardTransform(family) => family.intrinsic_owner_label(),
            Self::CollectionCollect => "language.collection-collect",
            Self::CollectionTraverse => "language.collection-traverse",
            Self::FxExists => "language.fx-exists",
            Self::AgentSignal => "language.agent-signal",
            Self::AgentMetric => "language.agent-metric",
            Self::Drop => "language.drop",
            Self::DropWithPolicy => "language.drop-with-policy",
            Self::DropOptional => "language.drop-optional",
            Self::OnDrop => "language.on-drop",
            Self::SignalWrite => "language.signal-write",
            Self::MetricWrite => "language.metric-write",
            Self::DataShape => "language.data-shape",
            Self::DataEncode => "language.data-encode",
            Self::DataDecode => "language.data-decode",
            Self::ViewHandlerResult => "language.view-handler-result",
            Self::ActionEmit => "language.action-emit",
            Self::ActionReceive => "language.action-receive",
            Self::DialogueLinePlan => "language.dialogue-line-plan",
            Self::NeedTimeout => "std.need.timeout",
        }
    }
}

/// Stable caller-supplied owner for generic parameters resolved without a project.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct DetachedGenericOwnerId(u64);

/// Shared declaration coordinate, with the ordinal width owned by each kind.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
struct GenericParameterCoordinate<Ordinal = u16> {
    owner: Arc<GenericParameterOwnerId>,
    ordinal: Ordinal,
}

/// Declaration-relative identity of one generic type parameter.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericTypeParameterId(GenericParameterCoordinate);

/// Declaration-relative identity of one generic constant parameter.
///
/// This is deliberately a different type from [`GenericTypeParameterId`].
/// A declaration coordinate may be shared by the identity implementation,
/// but a type parameter can never be silently reinterpreted as a constant
/// parameter (or vice versa) at a semantic boundary.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericConstParameterId(GenericParameterCoordinate);

/// Declaration-relative identity of an implicit or declared effect parameter.
/// Application-local inference and anonymous bound slots use different types.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct GenericEffectParameterId(GenericParameterCoordinate<u32>);

/// Instantiation of one source-backed project struct or enum declaration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct ProjectNominalType<E: TypeEffectDomain = CanonicalEffects> {
    declaration: Arc<ProjectNominalDeclarationId>,
    arguments: Box<[TypeKind<E>]>,
}

/// Instantiation of one exact accepted environment nominal declaration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AcceptedNominalType<E: TypeEffectDomain = CanonicalEffects> {
    declaration: Arc<AcceptedNominalId>,
    arguments: Box<[TypeKind<E>]>,
}

/// Instantiation admitted by one explicit open-nominal rule.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct OpenNominalType<E: TypeEffectDomain = CanonicalEffects> {
    rule: Arc<OpenNominalRuleId>,
    path: Arc<HirPath>,
    arguments: Box<[TypeKind<E>]>,
}

impl TypePoisonId {
    /// Creates an identity from its resolver-local allocation index.
    pub(crate) const fn from_index(index: u32) -> Self {
        Self(index)
    }

    /// Resolver-local allocation index.
    pub const fn index(self) -> u32 {
        self.0
    }
}

impl DetachedGenericOwnerId {
    /// Creates a detached generic owner from a caller-stable identity.
    pub const fn new(value: u64) -> Self {
        Self(value)
    }

    /// Caller-stable detached identity.
    pub const fn value(self) -> u64 {
        self.0
    }
}

impl GenericTypeParameterId {
    /// Creates the identity of one declaration-relative generic parameter.
    pub fn new(owner: GenericParameterOwnerId, ordinal: u16) -> Self {
        Self(GenericParameterCoordinate {
            owner: Arc::new(owner),
            ordinal,
        })
    }

    /// Declaration or detached scope that owns this parameter.
    pub fn owner(&self) -> &GenericParameterOwnerId {
        self.0.owner.as_ref()
    }

    /// Zero-based position within the owning generic parameter list.
    pub const fn ordinal(&self) -> u16 {
        self.0.ordinal
    }

    pub(crate) fn source_label(&self) -> String {
        generic_source_label(self.0.owner.as_ref(), self.0.ordinal, "$generic")
    }
}

impl GenericConstParameterId {
    /// Creates the identity of one declaration-relative generic constant.
    pub fn new(owner: GenericParameterOwnerId, ordinal: u16) -> Self {
        Self(GenericParameterCoordinate {
            owner: Arc::new(owner),
            ordinal,
        })
    }

    /// Declaration or detached scope that owns this parameter.
    pub fn owner(&self) -> &GenericParameterOwnerId {
        self.0.owner.as_ref()
    }

    /// Zero-based position within the owning constant-parameter list.
    pub const fn ordinal(&self) -> u16 {
        self.0.ordinal
    }

    pub(crate) fn source_label(&self) -> String {
        generic_source_label(self.0.owner.as_ref(), self.0.ordinal, "$const")
    }
}

impl GenericEffectParameterId {
    /// Creates one logical declaration coordinate; schema admission separately
    /// proves that the owner has this effect parameter.
    pub fn new(owner: GenericParameterOwnerId, ordinal: u32) -> Self {
        Self(GenericParameterCoordinate {
            owner: Arc::new(owner),
            ordinal,
        })
    }

    /// Exact declaration or explicitly supplied detached owner.
    pub fn owner(&self) -> &GenericParameterOwnerId {
        self.0.owner.as_ref()
    }

    /// Position in the owner's effect-parameter inventory.
    pub const fn ordinal(&self) -> u32 {
        self.0.ordinal
    }

    pub(crate) fn source_label(&self) -> String {
        generic_source_label(self.owner(), self.ordinal(), "$effect")
    }
}

fn generic_source_label(
    owner: &GenericParameterOwnerId,
    ordinal: impl std::fmt::Display,
    prefix: &str,
) -> String {
    let owner = match owner {
        GenericParameterOwnerId::Callable(owner) => {
            format!("{}::{}::{}", owner.package(), owner.module(), owner.name())
        }
        GenericParameterOwnerId::Nominal(owner) => owner.qualified_name(),
        GenericParameterOwnerId::AcceptedNominal(owner) => owner.source_label(),
        GenericParameterOwnerId::AcceptedSource(source) => {
            let range = source.range();
            format!(
                "{}@{}:{}..{}",
                source.source().id(),
                source.source().revision().to_hex(),
                range.start(),
                range.end()
            )
        }
        GenericParameterOwnerId::Detached(owner) => format!("detached:{}", owner.value()),
        GenericParameterOwnerId::LanguageIntrinsic(owner) => owner.source_label().to_owned(),
    };
    format!("{prefix}<{owner}>#{ordinal}")
}

impl<E: TypeEffectDomain> ProjectNominalType<E> {
    /// Project nominal definitions bind declaration-owned free type identities.
    /// Their template root has no callable ambient frames. The caller's actual
    /// value scope is supplied separately when applying retained arguments.
    pub(crate) fn declaration_formals_with_control<C: super::TypeProjectionControl>(
        &self,
        declaration: &arcweft_lang_hir::symbol::nominal::ProjectNominalDeclaration,
        control: &mut C,
    ) -> Result<super::GenericDeclarationBinder, super::TypeProjectionError<C::Error>> {
        use super::{GenericDeclarationBinder, TypeInstantiationError, TypeProjectionError};
        control.check().map_err(TypeProjectionError::Control)?;
        if self.declaration() != declaration.id() {
            return Err(TypeInstantiationError::NominalDeclarationMismatch.into());
        }
        if self.arguments().len() != declaration.type_parameters().len() {
            return Err(TypeInstantiationError::TypeArgumentCount {
                expected: declaration.type_parameters().len(),
                actual: self.arguments().len(),
            }
            .into());
        }
        GenericDeclarationBinder::for_project_nominal(declaration, control)
    }

    /// Creates a checked instantiation of a project nominal declaration.
    pub(crate) fn new(
        declaration: ProjectNominalDeclarationId,
        arguments: impl Into<Box<[TypeKind<E>]>>,
    ) -> Self {
        Self {
            declaration: Arc::new(declaration),
            arguments: arguments.into(),
        }
    }

    /// Original project declaration selected through the symbol table.
    pub fn declaration(&self) -> &ProjectNominalDeclarationId {
        self.declaration.as_ref()
    }

    /// Checked type arguments in authored order.
    pub fn arguments(&self) -> &[TypeKind<E>] {
        &self.arguments
    }
}

impl super::GenericDeclarationBinder {
    pub(crate) fn for_project_nominal<C: super::TypeProjectionControl>(
        declaration: &arcweft_lang_hir::symbol::nominal::ProjectNominalDeclaration,
        control: &mut C,
    ) -> Result<Self, super::TypeProjectionError<C::Error>> {
        use super::{GenericScope, GenericTypeReference, TypeProjectionError};
        control.check().map_err(TypeProjectionError::Control)?;
        control
            .visit_binding()
            .map_err(TypeProjectionError::Control)?;
        for _ in declaration.type_parameters() {
            control
                .visit_binding()
                .map_err(TypeProjectionError::Control)?;
        }
        let parameters = declaration
            .type_parameters()
            .iter()
            .map(|parameter| {
                GenericTypeReference::from(GenericTypeParameterId::new(
                    GenericParameterOwnerId::Nominal(declaration.id().clone()),
                    parameter.ordinal(),
                ))
            })
            .collect();
        Self::new(
            GenericScope::default(),
            parameters,
            Box::new([]),
            Box::new([]),
        )
        .map_err(Into::into)
    }
}

impl ProjectNominalType {
    pub(super) fn source_label(&self) -> String {
        application_label(&self.declaration.qualified_name(), &self.arguments)
    }
}

impl<E: TypeEffectDomain> AcceptedNominalType<E> {
    /// Creates a checked instantiation of an accepted nominal declaration.
    pub(crate) fn new(
        declaration: AcceptedNominalId,
        arguments: impl Into<Box<[TypeKind<E>]>>,
    ) -> Self {
        Self {
            declaration: Arc::new(declaration),
            arguments: arguments.into(),
        }
    }

    /// Exact accepted declaration selected from the environment catalog.
    pub fn declaration(&self) -> &AcceptedNominalId {
        self.declaration.as_ref()
    }

    /// Checked type arguments in authored order.
    pub fn arguments(&self) -> &[TypeKind<E>] {
        &self.arguments
    }
}

impl AcceptedNominalType {
    pub(super) fn source_label(&self) -> String {
        application_label(
            &self.declaration.canonical_path().canonical_string(),
            &self.arguments,
        )
    }
}

impl<E: TypeEffectDomain> OpenNominalType<E> {
    /// Creates a checked instantiation admitted by an explicit open rule.
    pub(crate) fn new(
        rule: OpenNominalRuleId,
        path: HirPath,
        arguments: impl Into<Box<[TypeKind<E>]>>,
    ) -> Self {
        Self {
            rule: Arc::new(rule),
            path: Arc::new(path),
            arguments: arguments.into(),
        }
    }

    /// Exact environment rule that admitted this type.
    pub fn rule(&self) -> &OpenNominalRuleId {
        self.rule.as_ref()
    }

    /// Root-preserving semantic path retained for deterministic diagnostics.
    pub fn path(&self) -> &HirPath {
        self.path.as_ref()
    }

    /// Checked type arguments in authored order.
    pub fn arguments(&self) -> &[TypeKind<E>] {
        &self.arguments
    }
}

impl OpenNominalType {
    pub(super) fn source_label(&self) -> String {
        application_label(&hir_path_label(&self.path), &self.arguments)
    }
}

fn hir_path_label(path: &HirPath) -> String {
    let mut label = match path.root() {
        HirPathRoot::ImplicitCrate => String::new(),
        HirPathRoot::Crate => "crate.".to_owned(),
        HirPathRoot::SelfModule => "self.".to_owned(),
        HirPathRoot::Super { depth } => "super.".repeat(depth),
    };
    label.push_str(
        &path
            .segments()
            .iter()
            .map(|segment| match segment {
                HirPathSegment::Identifier(name) => name.as_str(),
                HirPathSegment::ProjectSymbol(name) => name.as_str(),
            })
            .collect::<Vec<_>>()
            .join("."),
    );
    label
}

fn application_label(head: &str, arguments: &[TypeKind]) -> String {
    if arguments.is_empty() {
        return head.to_owned();
    }
    format!(
        "{head}<{}>",
        arguments
            .iter()
            .map(TypeKind::source_label)
            .collect::<Vec<_>>()
            .join(", ")
    )
}

#[cfg(test)]
mod tests {
    use super::{
        DetachedGenericOwnerId, GenericConstParameterId, GenericParameterOwnerId,
        GenericTypeParameterId, TypeKind, TypePoisonId,
    };
    use crate::types::TypeMismatchPathSegment;

    #[test]
    fn generic_parameter_identity_retains_owner_and_ordinal() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(17));
        let first = GenericTypeParameterId::new(owner.clone(), 0);
        let second = GenericTypeParameterId::new(owner, 1);
        let other_owner = GenericTypeParameterId::new(
            GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(18)),
            0,
        );

        assert_ne!(first, second);
        assert_ne!(first, other_owner);
        assert_eq!(first.ordinal(), 0);
        let first = TypeKind::generic_parameter(first);
        let second = TypeKind::generic_parameter(second);
        assert_eq!(
            first
                .first_mismatch(&second)
                .expect("distinct generic identities differ")
                .path(),
            &[TypeMismatchPathSegment::GenericIdentity]
        );
        assert_eq!(first.source_label(), "$generic<detached:17>#0");
    }

    #[test]
    fn poison_is_deterministic_and_recovery_compatible() {
        let poison = TypeKind::Error(TypePoisonId::from_index(9));

        assert_eq!(poison.source_label(), "<type-error:9>");
        assert!(poison.accepts(&TypeKind::I32));
        assert!(TypeKind::I32.accepts(&poison));
    }

    #[test]
    fn type_and_const_parameter_namespaces_are_distinct() {
        let owner = GenericParameterOwnerId::Detached(DetachedGenericOwnerId::new(19));
        let ty = GenericTypeParameterId::new(owner.clone(), 0);
        let constant = GenericConstParameterId::new(owner, 0);

        assert_eq!(ty.ordinal(), constant.ordinal());
        assert_eq!(ty.owner(), constant.owner());
        assert_ne!(ty.source_label(), constant.source_label());
    }
}
