//! Exact accepted nominal facts and explicitly bounded open-name rules.

use core::{fmt, hash::Hasher};
use std::{collections::BTreeMap, hash::Hash, sync::Arc};

use arcweft_character::id::CharacterId;
use arcweft_core::{
    pattern::{
        RUNTIME_STANDARD_AGENT_ERROR, RUNTIME_STANDARD_OPAQUE_TYPES, RUNTIME_STANDARD_REDUCTION,
        RuntimeOpaqueTypeProducerId, RuntimeStandardOpaqueTypeSpec,
    },
    value::{RuntimeOpaquePersistence, RuntimeOpaqueValueClass},
};
use arcweft_lang_syntax::{
    ast::{
        module_path::{CanonicalModulePath, ModulePathRoot},
        symbol_path::{ProjectSymbolPath, ProjectSymbolSegment},
    },
    types::TypePath,
};
use arcweft_source::SourceSpan;
use thiserror::Error;

use super::{
    base::{TypeCheckEnv, normalize_type_kind},
    identity::EnvironmentBindingId,
};
use crate::{
    nominal::{
        AcceptedNominalCatalogLimitKind, AcceptedNominalCatalogLimits, BuiltinTypeConstructor,
    },
    types::{
        AcceptedNominalType, CharacterNominalType, CompileTimeScalarKind, CompileTimeScalarType,
        SemanticTypeDigest, TypeKind, direct_type_name,
    },
};

const MAX_OPEN_NAMESPACE_TAIL: u16 = 16;
const MAX_NOMINAL_ARITY: u16 = 256;
const ENVIRONMENT_FIELD_SEMANTIC_DOMAIN: &[u8] = b"arcweft.lang.accepted-environment-field.v1\0";

/// Stable identity of one Rust package contributing accepted type exports.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct RustPackageId(String);

/// Invalid Rust package identity.
#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RustPackageIdError {
    #[error("Rust package identity must not be empty")]
    Empty,
    #[error("Rust package identity contains a control character at byte {byte}")]
    Control { byte: usize },
}

/// Owner of an exact accepted nominal declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AcceptedNominalOwnerId {
    Standard,
    Environment(EnvironmentBindingId),
    RustPackage(RustPackageId),
    Character(CharacterId),
}

/// Stable typed identity of one exact accepted nominal declaration.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AcceptedNominalId {
    owner: AcceptedNominalOwnerId,
    canonical_path: TypePath,
}

/// Source family that contributed an accepted nominal fact.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum AcceptedNominalOrigin {
    Standard,
    Domain,
    NominalRecord,
    EnumInventory,
    RustExport,
    Character,
    Adapter,
    Test,
}

/// Semantic meaning assigned to an exact accepted nominal declaration.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub enum AcceptedNominalSemantics {
    Exact(TypeKind),
    Opaque(AcceptedOpaqueRuntimeCarrier),
    /// Structural Rust declaration; executable shape requires its joined metadata.
    RustAdt,
    Character(CharacterNominalType),
    Record(Arc<AcceptedEnvironmentRecordSemantics>),
    CompileTimeScalar(CompileTimeScalarKind),
}

/// Declaration-ordered semantic shape of one accepted environment record.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AcceptedEnvironmentRecordSemantics {
    ty: TypeKind,
    semantic_type: SemanticTypeDigest,
    fields: Box<[AcceptedEnvironmentRecordField]>,
    runtime_carrier: Option<AcceptedOpaqueRuntimeCarrier>,
}

/// One declaration-ordered field in an accepted environment record.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AcceptedEnvironmentRecordField {
    diagnostic_name: String,
    ordinal: u32,
    ty: TypeKind,
    type_digest: SemanticTypeDigest,
    semantic_id: AcceptedEnvironmentFieldSemanticId,
}

/// Owned access to one accepted environment record's exact schema.
///
/// Construction remains with the catalog-owned record so prepared/final
/// semantic carriers cannot pair a type digest with a different nominal owner.
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AcceptedEnvironmentRecord {
    nominal: AcceptedNominalId,
    semantics: Arc<AcceptedEnvironmentRecordSemantics>,
    field_count: u32,
}

impl AcceptedEnvironmentRecord {
    pub const fn nominal(&self) -> &AcceptedNominalId {
        &self.nominal
    }

    pub fn semantic_type(&self) -> SemanticTypeDigest {
        self.semantics.semantic_type()
    }

    pub fn semantics(&self) -> &AcceptedEnvironmentRecordSemantics {
        &self.semantics
    }

    pub const fn field_count(&self) -> u32 {
        self.field_count
    }
}

/// Semantic identity of one exact environment record field.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub(crate) struct AcceptedEnvironmentFieldSemanticId([u8; 32]);

impl AcceptedEnvironmentRecordSemantics {
    pub const fn ty(&self) -> &TypeKind {
        &self.ty
    }

    pub const fn semantic_type(&self) -> SemanticTypeDigest {
        self.semantic_type
    }

    pub const fn fields(&self) -> &[AcceptedEnvironmentRecordField] {
        &self.fields
    }

    /// Exact runtime carrier accepted for this source-visible record, when the
    /// record's payload is supplied by a domain owner rather than constructed
    /// by the Arcweft value algebra.
    pub const fn runtime_carrier(&self) -> Option<&AcceptedOpaqueRuntimeCarrier> {
        self.runtime_carrier.as_ref()
    }

    pub fn field(&self, name: &str) -> Option<&AcceptedEnvironmentRecordField> {
        self.fields
            .iter()
            .find(|field| field.diagnostic_name == name)
    }
}

impl AcceptedEnvironmentRecordField {
    pub fn diagnostic_name(&self) -> &str {
        &self.diagnostic_name
    }

    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }

    pub const fn ty(&self) -> &TypeKind {
        &self.ty
    }

    pub const fn type_digest(&self) -> SemanticTypeDigest {
        self.type_digest
    }

    pub(crate) const fn semantic_id(&self) -> AcceptedEnvironmentFieldSemanticId {
        self.semantic_id
    }
}

impl AcceptedEnvironmentFieldSemanticId {
    pub(crate) fn issue(
        owner: SemanticTypeDigest,
        ordinal: u32,
        field_type: SemanticTypeDigest,
    ) -> Self {
        accepted_environment_field_semantic_id(owner, ordinal, field_type)
    }

    pub(crate) const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

/// Concrete runtime carrier admitted for one accepted nominal declaration.
///
/// The carrier is catalog evidence rather than a property copied into every
/// instantiated [`AcceptedNominalType`](crate::types::AcceptedNominalType).
#[derive(Clone, Debug, Eq, Hash, PartialEq)]
pub struct AcceptedOpaqueRuntimeCarrier {
    producer: RuntimeOpaqueTypeProducerId,
    value_class: RuntimeOpaqueValueClass,
    persistence: RuntimeOpaquePersistence,
}

/// Exact accepted environment-record field backed by an opaque runtime
/// carrier. The projection is issued only by the catalog that owns both the
/// source-visible field row and its runtime producer.
#[derive(Clone, Copy, Debug)]
pub struct AcceptedRuntimeEnvironmentFieldProjection<'a> {
    owner: &'a AcceptedEnvironmentRecordSemantics,
    carrier: &'a AcceptedOpaqueRuntimeCarrier,
    field: &'a AcceptedEnvironmentRecordField,
}

impl AcceptedRuntimeEnvironmentFieldProjection<'_> {
    pub const fn owner(&self) -> &AcceptedEnvironmentRecordSemantics {
        self.owner
    }

    pub const fn carrier(&self) -> &AcceptedOpaqueRuntimeCarrier {
        self.carrier
    }

    pub const fn field(&self) -> &AcceptedEnvironmentRecordField {
        self.field
    }
}

impl AcceptedOpaqueRuntimeCarrier {
    #[must_use]
    pub const fn new(
        producer: RuntimeOpaqueTypeProducerId,
        value_class: RuntimeOpaqueValueClass,
        persistence: RuntimeOpaquePersistence,
    ) -> Self {
        Self {
            producer,
            value_class,
            persistence,
        }
    }

    #[must_use]
    pub const fn producer(&self) -> &RuntimeOpaqueTypeProducerId {
        &self.producer
    }

    #[must_use]
    pub const fn value_class(&self) -> RuntimeOpaqueValueClass {
        self.value_class
    }

    #[must_use]
    pub const fn persistence(&self) -> RuntimeOpaquePersistence {
        self.persistence
    }
}

/// One exact accepted source-visible nominal declaration.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedNominalRecord {
    id: AcceptedNominalId,
    arity: u16,
    semantics: AcceptedNominalSemantics,
    origin: AcceptedNominalOrigin,
    source: Option<SourceSpan>,
}

/// Failure to instantiate one already accepted nominal declaration.
#[derive(Clone, Debug, Eq, Error, Ord, PartialEq, PartialOrd)]
pub enum AcceptedNominalInstantiationError {
    #[error("accepted nominal `{id}` expects {expected} type argument(s), but received {actual}")]
    WrongArity {
        id: String,
        expected: u16,
        actual: usize,
    },
    #[error("accepted nominal `{id}` has semantics incompatible with its declared arity")]
    InvalidSemantics { id: String },
}

/// Stable identity of one explicitly registered open-name rule.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct OpenNominalRuleId {
    owner: EnvironmentBindingId,
    ordinal: u32,
}

/// Environment/module scope in which an open-name rule is effective.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OpenNominalScope {
    AcceptedWorld,
    ExactModule(CanonicalModulePath),
    ModuleSubtree(CanonicalModulePath),
    DetachedOnly,
}

/// Exact path or bounded namespace accepted by an open-name rule.
#[derive(Clone, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OpenNominalPattern {
    Exact(TypePath),
    Namespace {
        prefix: TypePath,
        min_tail_segments: u16,
        max_tail_segments: u16,
    },
}

/// Arity accepted by an open-name rule.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OpenNominalArity {
    Exact(u16),
    Inclusive { minimum: u16, maximum: u16 },
}

/// One bounded rule for names that intentionally lack an exact catalog row.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct OpenNominalRule {
    id: OpenNominalRuleId,
    scope: OpenNominalScope,
    pattern: OpenNominalPattern,
    arity: OpenNominalArity,
    source: Option<SourceSpan>,
}

/// Execution world used when selecting an open-name rule.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum OpenNominalEnvironment {
    Accepted,
    Detached,
}

/// Deterministic digest of all accepted nominal catalog facts.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub struct AcceptedNominalCatalogDigest([u8; 32]);

/// Immutable exact/open nominal catalog owned by one semantic environment.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct AcceptedNominalCatalog {
    exact: BTreeMap<TypePath, AcceptedNominalRecord>,
    open: BTreeMap<OpenNominalRuleId, OpenNominalRule>,
    digest: AcceptedNominalCatalogDigest,
}

/// Invalid bounded open-name pattern.
#[derive(Clone, Debug, Eq, Error, Ord, PartialEq, PartialOrd)]
pub enum OpenNominalPatternError {
    #[error("open nominal namespace prefix must not be empty")]
    EmptyNamespacePrefix,
    #[error("open nominal pattern uses a reserved language type path")]
    ReservedPath,
    #[error("open nominal namespace must require at least one tail segment")]
    ZeroTail,
    #[error("open nominal namespace tail range is inverted")]
    InvertedTailRange,
    #[error("open nominal namespace tail maximum {maximum} exceeds {allowed}")]
    TailMaximumExceeded { maximum: u16, allowed: u16 },
}

/// Invalid accepted/open nominal catalog construction.
#[derive(Clone, Debug, Eq, Error, Ord, PartialEq, PartialOrd)]
pub enum AcceptedNominalCatalogError {
    #[error(transparent)]
    GenericScope(#[from] crate::types::GenericScopeError),
    #[error("{error}")]
    RustMetadataJoin {
        error: Box<super::rust_metadata::RustMetadataJoinError>,
    },
    #[error(
        "Rust ADT declaration {id:?} requires a Rust package owner, RustExport origin and source allocation"
    )]
    InvalidRustAdtPublication {
        id: Box<AcceptedNominalId>,
        origin: AcceptedNominalOrigin,
        source_span: Option<SourceSpan>,
    },
    #[error("duplicate accepted nominal path `{path}`")]
    DuplicateExactPath {
        path: TypePath,
        first: Box<AcceptedNominalId>,
        duplicate: Box<AcceptedNominalId>,
    },
    #[error("accepted nominal path `{path}` is reserved by the language")]
    ReservedPath { path: TypePath },
    #[error("accepted nominal arity {minimum}..={maximum} is invalid")]
    InvalidArity {
        source_span: Option<SourceSpan>,
        minimum: u16,
        maximum: u16,
    },
    #[error("open nominal rule {rule:?} has an invalid pattern: {reason}")]
    InvalidOpenPattern {
        rule: OpenNominalRuleId,
        reason: OpenNominalPatternError,
    },
    #[error("open nominal rules {first:?} and {second:?} overlap")]
    OverlappingOpenRules {
        first: OpenNominalRuleId,
        second: OpenNominalRuleId,
    },
    #[error("open nominal rule {rule:?} has an invalid environment scope {scope:?}")]
    InvalidScope {
        rule: OpenNominalRuleId,
        scope: OpenNominalScope,
    },
    #[error("accepted nominal {kind:?} capacity {maximum} was exceeded by {observed}")]
    Limit {
        kind: AcceptedNominalCatalogLimitKind,
        observed: u64,
        maximum: u64,
    },
    #[error("accepted environment record `{id}` has mismatched semantic identity")]
    RecordIdentityMismatch {
        id: String,
        expected: SemanticTypeDigest,
        actual: SemanticTypeDigest,
    },
    #[error("accepted environment record `{id}` contains duplicate field `{field}`")]
    DuplicateRecordField { id: String, field: String },
    #[error("accepted environment record `{id}` has more than u32::MAX fields")]
    RecordFieldOrdinalOverflow { id: String },
}

impl RustPackageId {
    /// Validates and creates a Rust package identity.
    pub fn try_new(value: impl Into<String>) -> Result<Self, RustPackageIdError> {
        let value = value.into();
        if value.is_empty() {
            return Err(RustPackageIdError::Empty);
        }
        if let Some((byte, _)) = value
            .char_indices()
            .find(|(_, character)| character.is_control())
        {
            return Err(RustPackageIdError::Control { byte });
        }
        Ok(Self(value))
    }

    /// Canonical package spelling used for presentation and manifest matching.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

impl fmt::Display for RustPackageId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

impl AcceptedNominalOwnerId {
    /// Deterministic presentation label for diagnostics and tooling.
    pub fn source_label(&self) -> String {
        match self {
            Self::Standard => "standard".to_owned(),
            Self::Environment(owner) => format!("environment:{owner}"),
            Self::RustPackage(package) => format!("rust:{package}"),
            Self::Character(character) => format!("character:{character}"),
        }
    }
}

impl AcceptedNominalId {
    /// Creates an accepted nominal identity from typed owner and path facts.
    pub const fn new(owner: AcceptedNominalOwnerId, canonical_path: TypePath) -> Self {
        Self {
            owner,
            canonical_path,
        }
    }

    /// Accepted environment owner of this identity.
    pub const fn owner(&self) -> &AcceptedNominalOwnerId {
        &self.owner
    }

    /// Canonical typed source path of this identity.
    pub const fn canonical_path(&self) -> &TypePath {
        &self.canonical_path
    }

    /// Deterministic presentation label; never parse this back into identity.
    pub fn source_label(&self) -> String {
        format!(
            "{}::{}",
            self.owner.source_label(),
            self.canonical_path.canonical_string()
        )
    }
}

impl AcceptedNominalRecord {
    /// Validates and creates one exact accepted nominal record.
    pub fn try_new(
        id: AcceptedNominalId,
        arity: u16,
        semantics: AcceptedNominalSemantics,
        origin: AcceptedNominalOrigin,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        if (matches!(semantics, AcceptedNominalSemantics::RustAdt)
            || origin == AcceptedNominalOrigin::RustExport)
            && !(matches!(semantics, AcceptedNominalSemantics::RustAdt)
                && matches!(id.owner(), AcceptedNominalOwnerId::RustPackage(_))
                && origin == AcceptedNominalOrigin::RustExport
                && source.is_some())
        {
            return Err(AcceptedNominalCatalogError::InvalidRustAdtPublication {
                id: Box::new(id),
                origin,
                source_span: source,
            });
        }
        if arity > MAX_NOMINAL_ARITY
            || (arity != 0
                && matches!(
                    semantics,
                    AcceptedNominalSemantics::Exact(_)
                        | AcceptedNominalSemantics::Character(_)
                        | AcceptedNominalSemantics::Record(_)
                        | AcceptedNominalSemantics::CompileTimeScalar(_)
                ))
        {
            return Err(AcceptedNominalCatalogError::InvalidArity {
                source_span: source,
                minimum: arity,
                maximum: arity,
            });
        }
        if is_reserved_path(id.canonical_path()) {
            return Err(AcceptedNominalCatalogError::ReservedPath {
                path: id.canonical_path().clone(),
            });
        }
        if let AcceptedNominalSemantics::Record(record) = &semantics {
            validate_environment_record(&id, record)?;
        }
        Ok(Self {
            id,
            arity,
            semantics,
            origin,
            source,
        })
    }

    /// Validates and creates one accepted declaration-ordered record row.
    pub(crate) fn try_new_record(
        id: AcceptedNominalId,
        ty: TypeKind,
        fields: impl IntoIterator<Item = (String, TypeKind)>,
        origin: AcceptedNominalOrigin,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new_record_with_runtime_carrier(id, ty, fields, None, origin, source)
    }

    /// Validates one declaration-ordered environment record whose concrete
    /// values are supplied through an exact registered opaque carrier.
    pub(crate) fn try_new_runtime_record(
        id: AcceptedNominalId,
        ty: TypeKind,
        fields: impl IntoIterator<Item = (String, TypeKind)>,
        runtime_carrier: AcceptedOpaqueRuntimeCarrier,
        origin: AcceptedNominalOrigin,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new_record_with_runtime_carrier(
            id,
            ty,
            fields,
            Some(runtime_carrier),
            origin,
            source,
        )
    }

    fn try_new_record_with_runtime_carrier(
        id: AcceptedNominalId,
        ty: TypeKind,
        fields: impl IntoIterator<Item = (String, TypeKind)>,
        runtime_carrier: Option<AcceptedOpaqueRuntimeCarrier>,
        origin: AcceptedNominalOrigin,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        let ty = normalize_type_kind(ty);
        let semantic_type = ty.semantic_identity_digest()?;
        let id_label = id.source_label();
        let mut names = std::collections::BTreeSet::new();
        let mut accepted = Vec::new();
        for (diagnostic_name, field_ty) in fields {
            let ordinal = u32::try_from(accepted.len()).map_err(|_| {
                AcceptedNominalCatalogError::RecordFieldOrdinalOverflow {
                    id: id_label.clone(),
                }
            })?;
            if !names.insert(diagnostic_name.clone()) {
                return Err(AcceptedNominalCatalogError::DuplicateRecordField {
                    id: id_label,
                    field: diagnostic_name,
                });
            }
            let field_ty = normalize_type_kind(field_ty);
            let type_digest = field_ty.semantic_identity_digest()?;
            accepted.push(AcceptedEnvironmentRecordField {
                diagnostic_name,
                ordinal,
                ty: field_ty,
                type_digest,
                semantic_id: accepted_environment_field_semantic_id(
                    semantic_type,
                    ordinal,
                    type_digest,
                ),
            });
        }
        Self::try_new(
            id,
            0,
            AcceptedNominalSemantics::Record(Arc::new(AcceptedEnvironmentRecordSemantics {
                ty,
                semantic_type,
                fields: accepted.into_boxed_slice(),
                runtime_carrier,
            })),
            origin,
            source,
        )
    }

    /// Publishes a structural role without claiming an executable carrier.
    pub fn try_new_rust_adt(
        id: AcceptedNominalId,
        arity: u16,
        source: SourceSpan,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new(
            id,
            arity,
            AcceptedNominalSemantics::RustAdt,
            AcceptedNominalOrigin::RustExport,
            Some(source),
        )
    }

    /// Validates and creates one opaque accepted runtime-carrier record.
    pub fn try_new_opaque(
        id: AcceptedNominalId,
        arity: u16,
        producer: RuntimeOpaqueTypeProducerId,
        value_class: RuntimeOpaqueValueClass,
        persistence: RuntimeOpaquePersistence,
        origin: AcceptedNominalOrigin,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new(
            id,
            arity,
            AcceptedNominalSemantics::Opaque(AcceptedOpaqueRuntimeCarrier::new(
                producer,
                value_class,
                persistence,
            )),
            origin,
            source,
        )
    }

    pub const fn id(&self) -> &AcceptedNominalId {
        &self.id
    }

    pub const fn arity(&self) -> u16 {
        self.arity
    }

    pub const fn semantics(&self) -> &AcceptedNominalSemantics {
        &self.semantics
    }

    pub const fn origin(&self) -> AcceptedNominalOrigin {
        self.origin
    }

    pub const fn source(&self) -> Option<&SourceSpan> {
        self.source.as_ref()
    }

    pub fn environment_record(&self) -> Option<&AcceptedEnvironmentRecordSemantics> {
        match &self.semantics {
            AcceptedNominalSemantics::Record(record) => Some(record),
            AcceptedNominalSemantics::Exact(_)
            | AcceptedNominalSemantics::RustAdt
            | AcceptedNominalSemantics::Opaque(_)
            | AcceptedNominalSemantics::Character(_)
            | AcceptedNominalSemantics::CompileTimeScalar(_) => None,
        }
    }

    /// A standard record carried by the structural Arcweft value algebra.
    pub fn structural_standard_record(&self) -> Option<&AcceptedEnvironmentRecordSemantics> {
        if self.origin != AcceptedNominalOrigin::Domain
            || self.id.owner() != &AcceptedNominalOwnerId::Standard
        {
            return None;
        }
        self.environment_record()
            .filter(|record| record.runtime_carrier().is_none())
    }

    /// Exact registered runtime carrier, whether the source-visible nominal is
    /// opaque itself or a domain-supplied record with typed fields.
    pub fn runtime_carrier(&self) -> Option<&AcceptedOpaqueRuntimeCarrier> {
        match &self.semantics {
            AcceptedNominalSemantics::Opaque(carrier) => Some(carrier),
            AcceptedNominalSemantics::Record(record) => record.runtime_carrier(),
            AcceptedNominalSemantics::Exact(_)
            | AcceptedNominalSemantics::RustAdt
            | AcceptedNominalSemantics::Character(_)
            | AcceptedNominalSemantics::CompileTimeScalar(_) => None,
        }
    }

    pub(crate) fn owned_environment_record(&self) -> Option<AcceptedEnvironmentRecord> {
        let AcceptedNominalSemantics::Record(record) = &self.semantics else {
            return None;
        };
        Some(AcceptedEnvironmentRecord {
            nominal: self.id.clone(),
            semantics: Arc::clone(record),
            field_count: u32::try_from(record.fields().len()).ok()?,
        })
    }

    /// Instantiates this exact record without performing another name lookup.
    pub(crate) fn try_instantiate(
        &self,
        arguments: impl Into<Box<[TypeKind]>>,
    ) -> Result<TypeKind, AcceptedNominalInstantiationError> {
        let arguments = arguments.into();
        if arguments.len() != usize::from(self.arity) {
            return Err(AcceptedNominalInstantiationError::WrongArity {
                id: self.id.source_label(),
                expected: self.arity,
                actual: arguments.len(),
            });
        }
        match &self.semantics {
            AcceptedNominalSemantics::Exact(ty) if arguments.is_empty() => Ok(ty.clone()),
            AcceptedNominalSemantics::Opaque(_) | AcceptedNominalSemantics::RustAdt => {
                Ok(TypeKind::AcceptedNominal(
                    crate::types::AcceptedNominalType::new(self.id.clone(), arguments),
                ))
            }
            AcceptedNominalSemantics::Character(character) if arguments.is_empty() => {
                Ok(TypeKind::CharacterNominal(character.clone()))
            }
            AcceptedNominalSemantics::Record(record) if arguments.is_empty() => {
                Ok(record.ty().clone())
            }
            AcceptedNominalSemantics::CompileTimeScalar(kind) if arguments.is_empty() => Ok(
                TypeKind::CompileTimeScalar(CompileTimeScalarType::new(self.id.clone(), *kind)),
            ),
            AcceptedNominalSemantics::Exact(_)
            | AcceptedNominalSemantics::Character(_)
            | AcceptedNominalSemantics::Record(_)
            | AcceptedNominalSemantics::CompileTimeScalar(_) => {
                Err(AcceptedNominalInstantiationError::InvalidSemantics {
                    id: self.id.source_label(),
                })
            }
        }
    }
}

impl OpenNominalRuleId {
    /// Creates a stable rule identity within one environment owner.
    pub const fn new(owner: EnvironmentBindingId, ordinal: u32) -> Self {
        Self { owner, ordinal }
    }

    pub const fn owner(&self) -> &EnvironmentBindingId {
        &self.owner
    }

    pub const fn ordinal(&self) -> u32 {
        self.ordinal
    }
}

impl OpenNominalArity {
    pub const fn minimum(self) -> u16 {
        match self {
            Self::Exact(arity) => arity,
            Self::Inclusive { minimum, .. } => minimum,
        }
    }

    pub const fn maximum(self) -> u16 {
        match self {
            Self::Exact(arity) => arity,
            Self::Inclusive { maximum, .. } => maximum,
        }
    }

    pub const fn contains(self, arity: u16) -> bool {
        self.minimum() <= arity && arity <= self.maximum()
    }
}

impl OpenNominalRule {
    /// Validates and creates one explicit bounded open-name rule.
    pub fn try_new(
        id: OpenNominalRuleId,
        scope: OpenNominalScope,
        pattern: OpenNominalPattern,
        arity: OpenNominalArity,
        source: Option<SourceSpan>,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        validate_open_pattern(&id, &pattern)?;
        let minimum = arity.minimum();
        let maximum = arity.maximum();
        if minimum > maximum || maximum > MAX_NOMINAL_ARITY {
            return Err(AcceptedNominalCatalogError::InvalidArity {
                source_span: source,
                minimum,
                maximum,
            });
        }
        Ok(Self {
            id,
            scope,
            pattern,
            arity,
            source,
        })
    }

    pub const fn id(&self) -> &OpenNominalRuleId {
        &self.id
    }

    pub const fn scope(&self) -> &OpenNominalScope {
        &self.scope
    }

    pub const fn pattern(&self) -> &OpenNominalPattern {
        &self.pattern
    }

    pub const fn arity(&self) -> OpenNominalArity {
        self.arity
    }

    pub const fn source(&self) -> Option<&SourceSpan> {
        self.source.as_ref()
    }

    /// Whether this rule accepts the supplied typed path and arity in context.
    pub fn matches(
        &self,
        environment: OpenNominalEnvironment,
        current_module: Option<&CanonicalModulePath>,
        path: &TypePath,
        arity: u16,
    ) -> bool {
        scope_matches(&self.scope, environment, current_module)
            && pattern_matches(&self.pattern, path)
            && self.arity.contains(arity)
    }
}

impl AcceptedNominalCatalogDigest {
    pub const fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl Default for AcceptedNominalCatalog {
    fn default() -> Self {
        Self::try_new(
            std::iter::empty(),
            std::iter::empty(),
            AcceptedNominalCatalogLimits::PRODUCTION,
        )
        .expect("an empty accepted nominal catalog is valid")
    }
}

impl AcceptedNominalCatalog {
    /// Atomically validates and freezes exact records and open-name rules.
    pub fn try_new(
        exact: impl IntoIterator<Item = AcceptedNominalRecord>,
        open: impl IntoIterator<Item = OpenNominalRule>,
        limits: AcceptedNominalCatalogLimits,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        let mut exact = exact.into_iter().collect::<Vec<_>>();
        exact.sort_by(|left, right| {
            left.id
                .canonical_path
                .cmp(&right.id.canonical_path)
                .then_with(|| left.id.cmp(&right.id))
        });
        enforce_capacity(
            AcceptedNominalCatalogLimitKind::ExactRecords,
            exact.len(),
            limits.exact_records(),
        )?;
        let mut exact_by_path = BTreeMap::<TypePath, AcceptedNominalRecord>::new();
        for record in exact {
            if let Some(first) = exact_by_path.get(record.id.canonical_path()) {
                return Err(AcceptedNominalCatalogError::DuplicateExactPath {
                    path: record.id.canonical_path().clone(),
                    first: Box::new(first.id().clone()),
                    duplicate: Box::new(record.id().clone()),
                });
            }
            exact_by_path.insert(record.id.canonical_path().clone(), record);
        }

        let mut open = open.into_iter().collect::<Vec<_>>();
        open.sort_by(|left, right| left.id.cmp(&right.id));
        enforce_capacity(
            AcceptedNominalCatalogLimitKind::OpenRules,
            open.len(),
            limits.open_rules(),
        )?;
        for (index, first) in open.iter().enumerate() {
            validate_open_pattern(first.id(), first.pattern())?;
            if first.arity.minimum() > first.arity.maximum()
                || first.arity.maximum() > MAX_NOMINAL_ARITY
            {
                return Err(AcceptedNominalCatalogError::InvalidArity {
                    source_span: first.source.clone(),
                    minimum: first.arity.minimum(),
                    maximum: first.arity.maximum(),
                });
            }
            if let Some(second) = open[index + 1..]
                .iter()
                .find(|second| rules_overlap(first, second))
            {
                return Err(AcceptedNominalCatalogError::OverlappingOpenRules {
                    first: first.id.clone(),
                    second: second.id.clone(),
                });
            }
        }
        let open_by_id = open
            .into_iter()
            .map(|rule| (rule.id.clone(), rule))
            .collect::<BTreeMap<_, _>>();
        let digest = catalog_digest(&exact_by_path, &open_by_id);
        Ok(Self {
            exact: exact_by_path,
            open: open_by_id,
            digest,
        })
    }

    /// Atomically returns a catalog containing one additional exact record.
    pub fn try_with_record(
        &self,
        record: AcceptedNominalRecord,
        limits: AcceptedNominalCatalogLimits,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new(
            self.exact.values().cloned().chain([record]),
            self.open.values().cloned(),
            limits,
        )
    }

    /// Atomically returns a catalog containing one additional open rule.
    pub fn try_with_open_rule(
        &self,
        rule: OpenNominalRule,
        limits: AcceptedNominalCatalogLimits,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        Self::try_new(
            self.exact.values().cloned(),
            self.open.values().cloned().chain([rule]),
            limits,
        )
    }

    /// Exact accepted record for a typed canonical path.
    pub fn exact(&self, path: &TypePath) -> Option<&AcceptedNominalRecord> {
        self.exact.get(path)
    }

    /// Open rule by stable typed identity.
    pub fn open_rule(&self, id: &OpenNominalRuleId) -> Option<&OpenNominalRule> {
        self.open.get(id)
    }

    /// Deterministically ordered exact records.
    pub fn exact_records(
        &self,
    ) -> impl ExactSizeIterator<Item = &AcceptedNominalRecord> + DoubleEndedIterator {
        self.exact.values()
    }

    /// Sole accepted environment-record row for one semantic source type.
    pub fn environment_record_for_semantic_type(
        &self,
        semantic_type: SemanticTypeDigest,
    ) -> Option<&AcceptedNominalRecord> {
        self.exact.values().find(|record| {
            record
                .environment_record()
                .is_some_and(|environment| environment.semantic_type() == semantic_type)
        })
    }

    /// Projects an exact checked environment field only when its owner is a
    /// runtime-supplied opaque record and the complete ordinal/type relation
    /// matches the accepted catalog row.
    pub fn runtime_environment_field(
        &self,
        owner: SemanticTypeDigest,
        ordinal: u32,
        field_type: SemanticTypeDigest,
    ) -> Option<AcceptedRuntimeEnvironmentFieldProjection<'_>> {
        let record = self.environment_record_for_semantic_type(owner)?;
        let semantics = record.environment_record()?;
        let carrier = semantics.runtime_carrier()?;
        let field = semantics.fields().get(usize::try_from(ordinal).ok()?)?;
        (field.ordinal() == ordinal && field.type_digest() == field_type).then_some(
            AcceptedRuntimeEnvironmentFieldProjection {
                owner: semantics,
                carrier,
                field,
            },
        )
    }

    /// Deterministically ordered exact records contributed by one typed owner.
    pub fn exact_records_for_owner<'a>(
        &'a self,
        owner: &'a AcceptedNominalOwnerId,
    ) -> impl Iterator<Item = &'a AcceptedNominalRecord> {
        self.exact
            .values()
            .filter(move |record| record.id.owner() == owner)
    }

    /// Deterministically ordered open-name rules.
    pub fn open_rules(
        &self,
    ) -> impl ExactSizeIterator<Item = &OpenNominalRule> + DoubleEndedIterator {
        self.open.values()
    }

    /// Selects the sole explicitly matching open rule, if one exists.
    pub fn matching_open_rule(
        &self,
        environment: OpenNominalEnvironment,
        current_module: Option<&CanonicalModulePath>,
        path: &TypePath,
        arity: u16,
    ) -> Option<&OpenNominalRule> {
        self.open
            .values()
            .find(|rule| rule.matches(environment, current_module, path, arity))
    }

    /// Verifies that world-only rule scopes are legal for an environment kind.
    pub fn validate_scopes_for(
        &self,
        environment: OpenNominalEnvironment,
    ) -> Result<(), AcceptedNominalCatalogError> {
        if let Some(rule) = self.open.values().find(|rule| {
            matches!(
                (&rule.scope, environment),
                (
                    OpenNominalScope::AcceptedWorld,
                    OpenNominalEnvironment::Detached
                ) | (
                    OpenNominalScope::DetachedOnly,
                    OpenNominalEnvironment::Accepted
                )
            )
        }) {
            return Err(AcceptedNominalCatalogError::InvalidScope {
                rule: rule.id.clone(),
                scope: rule.scope.clone(),
            });
        }
        Ok(())
    }

    pub const fn digest(&self) -> AcceptedNominalCatalogDigest {
        self.digest
    }
}

impl TypeCheckEnv {
    /// Publishes the standard exact domain atoms used by source annotations.
    pub(super) fn with_standard_accepted_nominals(self) -> Self {
        use arcweft_core::program_types::RuntimeStandardDataType as Data;

        let environment = [
            (Data::Format.source_name(), TypeKind::DataFormat),
            (Data::Value.source_name(), TypeKind::DataValue),
            (Data::ErrorKind.source_name(), TypeKind::DataErrorKind),
            (Data::PathSegment.source_name(), TypeKind::DataPathSegment),
            (Data::MapKind.source_name(), TypeKind::DataMapKind),
            ("AgentValue", TypeKind::AgentValue),
            ("AgentResourceBody", TypeKind::AgentResourceBody),
            (
                "ObservedObjectId",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::ObservedObjectId),
            ),
            (
                "CaptureFormat",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::CaptureFormat),
            ),
            (
                "CaptureKind",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::CaptureKind),
            ),
            (
                "Diagnostics",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::Diagnostics),
            ),
            (
                "WaitError",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::WaitError),
            ),
            (
                "ViewportPoint",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::ViewportPoint),
            ),
            (
                "PointerButton",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::PointerButton),
            ),
            (
                "RagError",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::RagError),
            ),
            (
                "AgentSourcePosition",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::AgentSourcePosition),
            ),
            (
                "AgentProjectFlowControlSummary",
                TypeKind::AgentBuiltin(
                    crate::types::AgentBuiltinType::AgentProjectFlowControlSummary,
                ),
            ),
            (
                "AgentProjectGraphSummary",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::AgentProjectGraphSummary),
            ),
            (
                "AgentBinaryBody",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::AgentBinaryBody),
            ),
            (
                "AgentBinaryEncoding",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::AgentBinaryEncoding),
            ),
            (
                "AgentBinaryData",
                TypeKind::AgentBuiltin(crate::types::AgentBuiltinType::AgentBinaryData),
            ),
            ("TextCluster", TypeKind::TextCluster),
            ("Duration", TypeKind::Duration),
            ("DebugStatePath", TypeKind::DebugStatePath),
            ("ObservationFieldPath", TypeKind::ObservationFieldPath),
        ]
        .into_iter()
        .fold(self, |environment, (name, semantics)| {
            environment
                .try_with_nominal_record(
                    standard_exact_record(name, semantics, AcceptedNominalOrigin::Domain)
                        .expect("standard domain atoms have valid exact typed identities"),
                )
                .expect("standard domain atoms have distinct non-reserved paths")
        });
        let environment = environment
            .try_with_nominal_record(
                standard_domain_record(
                    Data::Error.source_name(),
                    TypeKind::DataError,
                    [
                        ("kind".to_owned(), TypeKind::DataErrorKind),
                        ("path".to_owned(), TypeKind::DataPath),
                        ("message".to_owned(), TypeKind::String),
                    ],
                )
                .expect("DataError has a valid exact standard record schema"),
            )
            .expect("DataError has one standard nominal owner")
            .try_with_nominal_record(
                standard_domain_record(
                    Data::Path.source_name(),
                    TypeKind::DataPath,
                    [(
                        "segments".to_owned(),
                        TypeKind::Vec(Box::new(TypeKind::DataPathSegment)),
                    )],
                )
                .expect("DataPath has a valid exact standard record schema"),
            )
            .expect("DataPath has one standard nominal owner")
            .try_with_nominal_record(
                standard_domain_record(
                    "DisplayContext",
                    TypeKind::DisplayContext,
                    [
                        ("locale".to_owned(), TypeKind::String),
                        (
                            "style".to_owned(),
                            TypeKind::Option(Box::new(TypeKind::String)),
                        ),
                        (
                            "currency".to_owned(),
                            TypeKind::Option(Box::new(TypeKind::String)),
                        ),
                    ],
                )
                .expect("DisplayContext has a valid exact standard record schema"),
            )
            .expect("DisplayContext has one standard nominal owner")
            .try_with_nominal_record(
                standard_domain_record(
                    "DisplayError",
                    TypeKind::DisplayError,
                    [("message".to_owned(), TypeKind::String)],
                )
                .expect("DisplayError has a valid exact standard record schema"),
            )
            .expect("DisplayError has one standard nominal owner")
            .try_with_nominal_record(
                standard_domain_record(
                    arcweft_core::task::RuntimeTimeoutContract::RECORD_NAME,
                    standard_need_timeout_type(),
                    [(
                        arcweft_core::task::RuntimeTimeoutContract::LIMIT_FIELD.to_owned(),
                        TypeKind::Duration,
                    )],
                )
                .expect("Timeout has a valid exact standard record schema"),
            )
            .expect("Timeout has one standard nominal owner");
        let environment = [
            CompileTimeScalarKind::Milli,
            CompileTimeScalarKind::Ratio,
            CompileTimeScalarKind::PublicId,
        ]
        .into_iter()
        .fold(environment, |environment, kind| {
            environment
                .try_with_nominal_record(
                    standard_compile_time_scalar_record(kind, AcceptedNominalOrigin::Domain)
                        .expect("standard compile-time scalar atoms have valid typed identities"),
                )
                .expect("standard compile-time scalar atoms have distinct non-reserved paths")
        });
        environment
            .with_standard_opaque_nominals()
            .with_standard_character_dialogue_roles()
    }

    fn with_standard_opaque_nominals(self) -> Self {
        RUNTIME_STANDARD_OPAQUE_TYPES
            .into_iter()
            .fold(self, |environment, spec| {
                environment
                    .try_with_nominal_record(
                        standard_opaque_record(spec, AcceptedNominalOrigin::Domain)
                            .expect("standard opaque atom has valid typed evidence"),
                    )
                    .expect("standard opaque atoms have distinct non-reserved paths")
            })
    }

    /// Atomically registers one exact source-visible accepted nominal record.
    pub fn try_with_nominal_record(
        mut self,
        record: AcceptedNominalRecord,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        self.try_insert_nominal_record(record)?;
        Ok(self)
    }

    pub(crate) fn try_insert_nominal_record(
        &mut self,
        record: AcceptedNominalRecord,
    ) -> Result<(), AcceptedNominalCatalogError> {
        self.nominal_catalog = self
            .nominal_catalog
            .try_with_record(record, AcceptedNominalCatalogLimits::PRODUCTION)?;
        Ok(())
    }

    /// Atomically registers one explicitly bounded open nominal rule.
    pub fn try_with_open_nominal_rule(
        mut self,
        rule: OpenNominalRule,
    ) -> Result<Self, AcceptedNominalCatalogError> {
        self.nominal_catalog = self
            .nominal_catalog
            .try_with_open_rule(rule, AcceptedNominalCatalogLimits::PRODUCTION)?;
        Ok(self)
    }

    /// Exact accepted/open nominal facts visible to authored type resolution.
    pub const fn nominal_catalog(&self) -> &AcceptedNominalCatalog {
        &self.nominal_catalog
    }
}

pub(super) fn standard_exact_record(
    name: &str,
    semantics: TypeKind,
    origin: AcceptedNominalOrigin,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    let id = standard_nominal_id(name);
    AcceptedNominalRecord::try_new(
        id,
        0,
        AcceptedNominalSemantics::Exact(semantics),
        origin,
        None,
    )
}

fn standard_domain_record(
    name: &str,
    ty: TypeKind,
    fields: impl IntoIterator<Item = (String, TypeKind)>,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    AcceptedNominalRecord::try_new_record(
        standard_nominal_id(name),
        ty,
        fields,
        AcceptedNominalOrigin::Domain,
        None,
    )
}

pub(super) fn standard_compile_time_scalar_record(
    kind: CompileTimeScalarKind,
    origin: AcceptedNominalOrigin,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    AcceptedNominalRecord::try_new(
        standard_nominal_id(kind.source_label()),
        0,
        AcceptedNominalSemantics::CompileTimeScalar(kind),
        origin,
        None,
    )
}

pub(super) fn standard_environment_record(
    name: &str,
    fields: impl IntoIterator<Item = (String, TypeKind)>,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    let id = standard_nominal_id(name);
    AcceptedNominalRecord::try_new_record(
        id,
        TypeKind::Named(name.to_owned()),
        fields,
        AcceptedNominalOrigin::NominalRecord,
        None,
    )
}

pub(super) fn standard_runtime_environment_record(
    name: &str,
    fields: impl IntoIterator<Item = (String, TypeKind)>,
    runtime_carrier: AcceptedOpaqueRuntimeCarrier,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    let id = standard_nominal_id(name);
    let ty = TypeKind::AcceptedNominal(crate::types::AcceptedNominalType::new(id.clone(), []));
    AcceptedNominalRecord::try_new_runtime_record(
        id,
        ty,
        fields,
        runtime_carrier,
        AcceptedNominalOrigin::NominalRecord,
        None,
    )
}

fn validate_environment_record(
    id: &AcceptedNominalId,
    record: &AcceptedEnvironmentRecordSemantics,
) -> Result<(), AcceptedNominalCatalogError> {
    let expected_type = if record.runtime_carrier().is_some()
        || matches!(record.ty(), TypeKind::AcceptedNominal(_))
    {
        TypeKind::AcceptedNominal(crate::types::AcceptedNominalType::new(id.clone(), []))
    } else {
        direct_type_name(id.canonical_path()).map_or_else(
            || record.ty().clone(),
            |name| {
                TypeKind::primitive_name(name).unwrap_or_else(|| TypeKind::Named(name.to_owned()))
            },
        )
    };
    let expected = expected_type.semantic_identity_digest()?;
    let actual = record.ty().semantic_identity_digest()?;
    if expected != actual || record.semantic_type() != actual {
        return Err(AcceptedNominalCatalogError::RecordIdentityMismatch {
            id: id.source_label(),
            expected,
            actual: record.semantic_type(),
        });
    }
    let mut names = std::collections::BTreeSet::new();
    for (expected_ordinal, field) in record.fields().iter().enumerate() {
        let ordinal = u32::try_from(expected_ordinal).map_err(|_| {
            AcceptedNominalCatalogError::RecordFieldOrdinalOverflow {
                id: id.source_label(),
            }
        })?;
        if !names.insert(field.diagnostic_name().to_owned()) {
            return Err(AcceptedNominalCatalogError::DuplicateRecordField {
                id: id.source_label(),
                field: field.diagnostic_name().to_owned(),
            });
        }
        let type_digest = field.ty().semantic_identity_digest()?;
        let semantic_id = accepted_environment_field_semantic_id(actual, ordinal, type_digest);
        if field.ordinal() != ordinal
            || field.type_digest() != type_digest
            || field.semantic_id().as_bytes() != semantic_id.as_bytes()
        {
            return Err(AcceptedNominalCatalogError::RecordIdentityMismatch {
                id: id.source_label(),
                expected: type_digest,
                actual: field.type_digest(),
            });
        }
    }
    Ok(())
}

fn accepted_environment_field_semantic_id(
    owner: SemanticTypeDigest,
    ordinal: u32,
    field_type: SemanticTypeDigest,
) -> AcceptedEnvironmentFieldSemanticId {
    let mut hasher = blake3::Hasher::new();
    hasher.update(ENVIRONMENT_FIELD_SEMANTIC_DOMAIN);
    hasher.update(owner.as_bytes());
    hasher.update(&ordinal.to_le_bytes());
    hasher.update(field_type.as_bytes());
    AcceptedEnvironmentFieldSemanticId(hasher.finalize().into())
}

fn standard_opaque_record(
    spec: RuntimeStandardOpaqueTypeSpec,
    origin: AcceptedNominalOrigin,
) -> Result<AcceptedNominalRecord, AcceptedNominalCatalogError> {
    let path = standard_nominal_path_segments(spec.path());
    AcceptedNominalRecord::try_new_opaque(
        AcceptedNominalId::new(AcceptedNominalOwnerId::Standard, path),
        spec.arity(),
        RuntimeOpaqueTypeProducerId::try_new(spec.producer())
            .expect("fixed standard opaque producer IDs are valid"),
        spec.value_class(),
        spec.persistence(),
        origin,
        None,
    )
}

pub(crate) fn standard_nominal_id(name: &str) -> AcceptedNominalId {
    AcceptedNominalId::new(
        AcceptedNominalOwnerId::Standard,
        standard_nominal_path(name),
    )
}

/// The exact standard error record returned by the Need timeout combinator.
pub fn standard_need_timeout_type() -> TypeKind {
    TypeKind::AcceptedNominal(crate::types::AcceptedNominalType::new(
        standard_nominal_id(arcweft_core::task::RuntimeTimeoutContract::RECORD_NAME),
        [],
    ))
}

fn standard_nominal_path(name: &str) -> TypePath {
    standard_nominal_path_segments(&[name])
}

fn standard_nominal_path_segments(segments: &[&str]) -> TypePath {
    let segments = segments.iter().map(|segment| {
        ProjectSymbolSegment::try_new((*segment).to_owned())
            .expect("environment-owned type names are validated project-symbol segments")
    });
    ProjectSymbolPath::new(ModulePathRoot::ImplicitCrate, segments)
        .expect("one validated segment is a valid project-symbol path")
        .into()
}

/// Selects the exact standard Reduction row from an accepted catalog.
///
/// The locally constructed path is lookup-only. The returned owner is always
/// the record already admitted by the catalog at that exact path.
pub(crate) fn standard_reduction_record(
    catalog: &AcceptedNominalCatalog,
) -> Option<&AcceptedNominalRecord> {
    let path = standard_nominal_path_segments(RUNTIME_STANDARD_REDUCTION.path());
    let record = catalog.exact(&path)?;
    (record.id().owner() == &AcceptedNominalOwnerId::Standard
        && record.id().canonical_path() == &path
        && record.arity() == RUNTIME_STANDARD_REDUCTION.arity()
        && matches!(
            record.semantics(),
            AcceptedNominalSemantics::Opaque(carrier)
                if carrier.producer().as_str() == RUNTIME_STANDARD_REDUCTION.producer()
        ))
    .then_some(record)
}

pub(crate) fn standard_opaque_atom_type(spec: RuntimeStandardOpaqueTypeSpec) -> TypeKind {
    standard_opaque_record(spec, AcceptedNominalOrigin::Domain)
        .expect("standard opaque atom has valid fixed evidence")
        .try_instantiate([])
        .expect("standard opaque atom has no generic arguments")
}

pub(crate) fn standard_agent_error_type() -> TypeKind {
    standard_opaque_atom_type(RUNTIME_STANDARD_AGENT_ERROR)
}

pub(crate) fn standard_arc_error_type() -> TypeKind {
    let spec = RUNTIME_STANDARD_OPAQUE_TYPES
        .iter()
        .find(|spec| spec.path() == ["ArcError"])
        .expect("ArcError has a fixed standard opaque producer");
    standard_opaque_atom_type(*spec)
}

pub(crate) fn standard_dialogue_content_type() -> TypeKind {
    TypeKind::AcceptedNominal(AcceptedNominalType::new(
        standard_nominal_id(crate::dialogue_view::DIALOGUE_CONTENT_TYPE),
        [],
    ))
}

fn validate_open_pattern(
    rule: &OpenNominalRuleId,
    pattern: &OpenNominalPattern,
) -> Result<(), AcceptedNominalCatalogError> {
    let invalid = match pattern {
        OpenNominalPattern::Exact(path) => {
            is_reserved_path(path).then_some(OpenNominalPatternError::ReservedPath)
        }
        OpenNominalPattern::Namespace {
            prefix,
            min_tail_segments,
            max_tail_segments,
        } => {
            if prefix.segments().is_empty() {
                Some(OpenNominalPatternError::EmptyNamespacePrefix)
            } else if is_reserved_path(prefix) {
                Some(OpenNominalPatternError::ReservedPath)
            } else if *min_tail_segments == 0 {
                Some(OpenNominalPatternError::ZeroTail)
            } else if min_tail_segments > max_tail_segments {
                Some(OpenNominalPatternError::InvertedTailRange)
            } else if *max_tail_segments > MAX_OPEN_NAMESPACE_TAIL {
                Some(OpenNominalPatternError::TailMaximumExceeded {
                    maximum: *max_tail_segments,
                    allowed: MAX_OPEN_NAMESPACE_TAIL,
                })
            } else {
                None
            }
        }
    };
    match invalid {
        Some(reason) => Err(AcceptedNominalCatalogError::InvalidOpenPattern {
            rule: rule.clone(),
            reason,
        }),
        None => Ok(()),
    }
}

fn is_reserved_path(path: &TypePath) -> bool {
    if path.root() != ModulePathRoot::ImplicitCrate {
        return false;
    }
    let [segment] = path.segments() else {
        return false;
    };
    BuiltinTypeConstructor::all().any(|constructor| {
        matches!(
            constructor,
            BuiltinTypeConstructor::Handle
                | BuiltinTypeConstructor::SlotRef
                | BuiltinTypeConstructor::PresentationResource(_)
        ) && constructor.spelling() == segment.as_str()
    }) || arcweft_primitives::float::FloatFormat::parse(segment.as_str()).is_some()
        || matches!(
            segment.as_str(),
            "bool"
                | "i8"
                | "i16"
                | "i32"
                | "i64"
                | "i128"
                | "isize"
                | "u8"
                | "u16"
                | "u32"
                | "u64"
                | "u128"
                | "usize"
                | "String"
                | "char"
                | "Bytes"
                | "Unit"
                | "Never"
                | "Vec"
                | "Slice"
                | "Seq"
                | "Option"
                | "Probe"
                | "ThreadHandle"
                | "Shared"
                | "Array"
                | "OrderedMap"
                | "SortedMap"
                | "BTreeMap"
                | "Result"
                | "Need"
                | "Stream"
                | "Ref"
        )
}

fn scope_matches(
    scope: &OpenNominalScope,
    environment: OpenNominalEnvironment,
    current_module: Option<&CanonicalModulePath>,
) -> bool {
    match scope {
        OpenNominalScope::AcceptedWorld => environment == OpenNominalEnvironment::Accepted,
        OpenNominalScope::DetachedOnly => environment == OpenNominalEnvironment::Detached,
        OpenNominalScope::ExactModule(module) => current_module == Some(module),
        OpenNominalScope::ModuleSubtree(root) => {
            current_module.is_some_and(|module| module_has_prefix(module, root))
        }
    }
}

fn pattern_matches(pattern: &OpenNominalPattern, path: &TypePath) -> bool {
    match pattern {
        OpenNominalPattern::Exact(expected) => expected == path,
        OpenNominalPattern::Namespace {
            prefix,
            min_tail_segments,
            max_tail_segments,
        } => path_tail_length(prefix, path).is_some_and(|tail| {
            usize::from(*min_tail_segments) <= tail && tail <= usize::from(*max_tail_segments)
        }),
    }
}

fn rules_overlap(first: &OpenNominalRule, second: &OpenNominalRule) -> bool {
    first.id == second.id
        || (scopes_overlap(&first.scope, &second.scope)
            && patterns_overlap(&first.pattern, &second.pattern)
            && intervals_overlap(
                first.arity.minimum(),
                first.arity.maximum(),
                second.arity.minimum(),
                second.arity.maximum(),
            ))
}

fn scopes_overlap(first: &OpenNominalScope, second: &OpenNominalScope) -> bool {
    match (first, second) {
        (OpenNominalScope::AcceptedWorld, OpenNominalScope::DetachedOnly)
        | (OpenNominalScope::DetachedOnly, OpenNominalScope::AcceptedWorld) => false,
        (OpenNominalScope::ExactModule(left), OpenNominalScope::ExactModule(right)) => {
            left == right
        }
        (OpenNominalScope::ExactModule(module), OpenNominalScope::ModuleSubtree(root))
        | (OpenNominalScope::ModuleSubtree(root), OpenNominalScope::ExactModule(module)) => {
            module_has_prefix(module, root)
        }
        (OpenNominalScope::ModuleSubtree(left), OpenNominalScope::ModuleSubtree(right)) => {
            module_has_prefix(left, right) || module_has_prefix(right, left)
        }
        _ => true,
    }
}

fn patterns_overlap(first: &OpenNominalPattern, second: &OpenNominalPattern) -> bool {
    match (first, second) {
        (OpenNominalPattern::Exact(left), OpenNominalPattern::Exact(right)) => left == right,
        (OpenNominalPattern::Exact(path), OpenNominalPattern::Namespace { .. }) => {
            pattern_matches(second, path)
        }
        (OpenNominalPattern::Namespace { .. }, OpenNominalPattern::Exact(path)) => {
            pattern_matches(first, path)
        }
        (
            OpenNominalPattern::Namespace {
                prefix: left,
                min_tail_segments: left_min,
                max_tail_segments: left_max,
            },
            OpenNominalPattern::Namespace {
                prefix: right,
                min_tail_segments: right_min,
                max_tail_segments: right_max,
            },
        ) => {
            if let Some(delta) = path_tail_length(left, right) {
                intervals_overlap_usize(
                    usize::from(*left_min),
                    usize::from(*left_max),
                    delta + usize::from(*right_min),
                    delta + usize::from(*right_max),
                )
            } else if let Some(delta) = path_tail_length(right, left) {
                intervals_overlap_usize(
                    delta + usize::from(*left_min),
                    delta + usize::from(*left_max),
                    usize::from(*right_min),
                    usize::from(*right_max),
                )
            } else {
                false
            }
        }
    }
}

fn path_tail_length(prefix: &TypePath, path: &TypePath) -> Option<usize> {
    (prefix.root() == path.root() && segments_have_prefix(path.segments(), prefix.segments()))
        .then(|| path.segments().len() - prefix.segments().len())
}

fn segments_have_prefix(path: &[ProjectSymbolSegment], prefix: &[ProjectSymbolSegment]) -> bool {
    path.get(..prefix.len()) == Some(prefix)
}

fn module_has_prefix(module: &CanonicalModulePath, prefix: &CanonicalModulePath) -> bool {
    module.segments().get(..prefix.segments().len()) == Some(prefix.segments())
}

const fn intervals_overlap(
    first_min: u16,
    first_max: u16,
    second_min: u16,
    second_max: u16,
) -> bool {
    first_min <= second_max && second_min <= first_max
}

const fn intervals_overlap_usize(
    first_min: usize,
    first_max: usize,
    second_min: usize,
    second_max: usize,
) -> bool {
    first_min <= second_max && second_min <= first_max
}

fn enforce_capacity(
    kind: AcceptedNominalCatalogLimitKind,
    observed: usize,
    maximum: u16,
) -> Result<(), AcceptedNominalCatalogError> {
    if observed > usize::from(maximum) {
        return Err(AcceptedNominalCatalogError::Limit {
            kind,
            observed: u64::try_from(observed).unwrap_or(u64::MAX),
            maximum: u64::from(maximum),
        });
    }
    Ok(())
}

fn catalog_digest(
    exact: &BTreeMap<TypePath, AcceptedNominalRecord>,
    open: &BTreeMap<OpenNominalRuleId, OpenNominalRule>,
) -> AcceptedNominalCatalogDigest {
    let mut hasher = CatalogDigestHasher::new();
    exact.len().hash(&mut hasher);
    for (path, record) in exact {
        path.hash(&mut hasher);
        record.id.hash(&mut hasher);
        record.arity.hash(&mut hasher);
        record.semantics.hash(&mut hasher);
        record.origin.hash(&mut hasher);
    }
    open.len().hash(&mut hasher);
    for (id, rule) in open {
        id.hash(&mut hasher);
        rule.scope.hash(&mut hasher);
        rule.pattern.hash(&mut hasher);
        rule.arity.hash(&mut hasher);
    }
    AcceptedNominalCatalogDigest(hasher.finalize())
}

struct CatalogDigestHasher(blake3::Hasher);

impl CatalogDigestHasher {
    fn new() -> Self {
        let mut hasher = blake3::Hasher::new();
        hasher.update(b"arcweft.accepted-nominal-catalog.v1\0");
        Self(hasher)
    }

    fn finalize(self) -> [u8; 32] {
        *self.0.finalize().as_bytes()
    }
}

impl Hasher for CatalogDigestHasher {
    fn finish(&self) -> u64 {
        let mut bytes = [0_u8; 8];
        bytes.copy_from_slice(&self.0.clone().finalize().as_bytes()[..8]);
        u64::from_le_bytes(bytes)
    }

    fn write(&mut self, bytes: &[u8]) {
        let length = u64::try_from(bytes.len()).unwrap_or(u64::MAX);
        self.0.update(&length.to_le_bytes());
        self.0.update(bytes);
    }

    fn write_u8(&mut self, value: u8) {
        self.write(&value.to_le_bytes());
    }

    fn write_u16(&mut self, value: u16) {
        self.write(&value.to_le_bytes());
    }

    fn write_u32(&mut self, value: u32) {
        self.write(&value.to_le_bytes());
    }

    fn write_u64(&mut self, value: u64) {
        self.write(&value.to_le_bytes());
    }

    fn write_u128(&mut self, value: u128) {
        self.write(&value.to_le_bytes());
    }

    fn write_usize(&mut self, value: usize) {
        self.write_u64(u64::try_from(value).unwrap_or(u64::MAX));
    }

    fn write_i8(&mut self, value: i8) {
        self.write(&value.to_le_bytes());
    }

    fn write_i16(&mut self, value: i16) {
        self.write(&value.to_le_bytes());
    }

    fn write_i32(&mut self, value: i32) {
        self.write(&value.to_le_bytes());
    }

    fn write_i64(&mut self, value: i64) {
        self.write(&value.to_le_bytes());
    }

    fn write_i128(&mut self, value: i128) {
        self.write(&value.to_le_bytes());
    }

    fn write_isize(&mut self, value: isize) {
        self.write_i64(i64::try_from(value).unwrap_or_else(|_| {
            if value.is_negative() {
                i64::MIN
            } else {
                i64::MAX
            }
        }));
    }
}

pub(crate) fn standard_watch_record(
    catalog: &AcceptedNominalCatalog,
) -> Option<&AcceptedNominalRecord> {
    let specification = RUNTIME_STANDARD_OPAQUE_TYPES
        .iter()
        .find(|specification| specification.path() == ["Watch"])?;
    let identity = standard_nominal_id("Watch");
    let record = catalog.exact(identity.canonical_path())?;
    (record.id() == &identity
        && record.arity() == specification.arity()
        && matches!(record.semantics(), AcceptedNominalSemantics::Opaque(carrier)
            if carrier.producer().as_str() == specification.producer()))
    .then_some(record)
}

/// Fixed standard schema recipe; actual host publication selects the same row
/// from its caller-supplied accepted catalog.
///
/// # Panics
/// Panics only if the fixed Core Watch specification loses its accepted
/// one-parameter nominal recipe.
pub(crate) fn standard_watch_type(payload: TypeKind) -> TypeKind {
    let specification = RUNTIME_STANDARD_OPAQUE_TYPES
        .iter()
        .find(|specification| specification.path() == ["Watch"])
        .expect("Watch has one fixed standard opaque specification");
    standard_opaque_record(*specification, AcceptedNominalOrigin::Domain)
        .expect("Watch has fixed standard opaque evidence")
        .try_instantiate([payload])
        .expect("Watch accepts its one payload parameter")
}
