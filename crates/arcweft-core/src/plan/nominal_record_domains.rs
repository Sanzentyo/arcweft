//! Plan-owned nominal-record construction domains.

use std::collections::BTreeMap;

use thiserror::Error;

use crate::entry::{RuntimeNominalRecordShape, RuntimeNominalRecordShapeError};
use crate::pattern::RuntimeSemanticTypeId;
use crate::runtime_id::RuntimePlanTypeId;
use crate::value::RuntimeRecordFieldId;

/// One semantic field supplied by the accepted external lowerer.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNominalRecordDomainFieldSeed {
    field: RuntimeRecordFieldId,
    name: Option<String>,
    ty: RuntimeSemanticTypeId,
}

impl RuntimeNominalRecordDomainFieldSeed {
    #[must_use]
    pub fn new(
        field: RuntimeRecordFieldId,
        name: Option<String>,
        ty: RuntimeSemanticTypeId,
    ) -> Self {
        Self { field, name, ty }
    }

    #[must_use]
    pub const fn field(&self) -> RuntimeRecordFieldId {
        self.field
    }

    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    #[must_use]
    pub const fn ty(&self) -> RuntimeSemanticTypeId {
        self.ty
    }
}

/// Inert semantic seed for one nominal-record domain.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNominalRecordDomainSeed {
    owner: RuntimeSemanticTypeId,
    shape: RuntimeNominalRecordShape,
    fields: Box<[RuntimeNominalRecordDomainFieldSeed]>,
}

impl RuntimeNominalRecordDomainSeed {
    #[must_use]
    pub fn new(
        owner: RuntimeSemanticTypeId,
        shape: RuntimeNominalRecordShape,
        fields: impl IntoIterator<Item = RuntimeNominalRecordDomainFieldSeed>,
    ) -> Self {
        Self {
            owner,
            shape,
            fields: fields.into_iter().collect::<Vec<_>>().into_boxed_slice(),
        }
    }

    #[must_use]
    pub const fn owner(&self) -> RuntimeSemanticTypeId {
        self.owner
    }

    #[must_use]
    pub const fn shape(&self) -> RuntimeNominalRecordShape {
        self.shape
    }

    #[must_use]
    pub const fn fields(&self) -> &[RuntimeNominalRecordDomainFieldSeed] {
        &self.fields
    }
}

/// One defining-order field whose type is owned by the same plan type table.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNominalRecordDomainField {
    field: RuntimeRecordFieldId,
    name: Option<String>,
    ty: RuntimePlanTypeId,
}

impl RuntimeNominalRecordDomainField {
    pub(in crate::plan) fn from_source_parts(
        field: RuntimeRecordFieldId,
        name: Option<String>,
        ty: RuntimePlanTypeId,
    ) -> Self {
        Self { field, name, ty }
    }

    #[must_use]
    pub const fn field(&self) -> RuntimeRecordFieldId {
        self.field
    }

    #[must_use]
    pub fn name(&self) -> Option<&str> {
        self.name.as_deref()
    }

    #[must_use]
    pub const fn ty(&self) -> RuntimePlanTypeId {
        self.ty
    }
}

/// Final plan-owned record domain. The owner and every field reference the
/// sole plan-local type graph.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNominalRecordDomain {
    owner: RuntimePlanTypeId,
    shape: RuntimeNominalRecordShape,
    fields: Box<[RuntimeNominalRecordDomainField]>,
    data_codec: Option<crate::entry::schema::RuntimeNominalCodecUses>,
    length_invariants: Box<[crate::entry::RuntimeRecordLengthInvariant]>,
}

impl RuntimeNominalRecordDomain {
    pub(in crate::plan) fn from_source_fields(
        owner: RuntimePlanTypeId,
        shape: RuntimeNominalRecordShape,
        fields: Box<[RuntimeNominalRecordDomainField]>,
    ) -> Self {
        Self {
            owner,
            shape,
            fields,
            data_codec: None,
            length_invariants: Box::new([]),
        }
    }

    pub(crate) fn from_admitted_parts(
        owner: RuntimePlanTypeId,
        shape: RuntimeNominalRecordShape,
        fields: impl IntoIterator<Item = (RuntimeRecordFieldId, Option<String>, RuntimePlanTypeId)>,
    ) -> Self {
        Self {
            owner,
            shape,
            fields: fields
                .into_iter()
                .map(|(field, name, ty)| RuntimeNominalRecordDomainField { field, name, ty })
                .collect::<Vec<_>>()
                .into_boxed_slice(),
            data_codec: None,
            length_invariants: Box::new([]),
        }
    }

    #[must_use]
    pub const fn owner(&self) -> RuntimePlanTypeId {
        self.owner
    }

    /// Source-proved per-occurrence policies, retained on this exact domain.
    pub const fn data_codec(&self) -> Option<&crate::entry::schema::RuntimeNominalCodecUses> {
        self.data_codec.as_ref()
    }

    pub(crate) fn with_data_codec(
        mut self,
        codec: Option<crate::entry::schema::RuntimeNominalCodecUses>,
    ) -> Self {
        self.data_codec = codec;
        self
    }

    pub(crate) fn with_length_invariants(
        mut self,
        invariants: impl Into<Box<[crate::entry::RuntimeRecordLengthInvariant]>>,
    ) -> Self {
        self.length_invariants = invariants.into();
        self
    }

    pub fn length_invariants(&self) -> &[crate::entry::RuntimeRecordLengthInvariant] {
        &self.length_invariants
    }

    #[must_use]
    pub const fn shape(&self) -> RuntimeNominalRecordShape {
        self.shape
    }

    fn validate(&self) -> Result<(), RuntimeNominalRecordDomainError> {
        if self.fields.len() > u32::MAX as usize {
            return Err(RuntimeNominalRecordDomainError::TooManyFields {
                owner: self.owner,
                actual: self.fields.len(),
            });
        }
        self.shape
            .validate_field_names(
                self.fields
                    .iter()
                    .map(RuntimeNominalRecordDomainField::name),
            )
            .map_err(|source| RuntimeNominalRecordDomainError::Shape {
                owner: self.owner,
                source,
            })?;
        for (ordinal, field) in self.fields.iter().enumerate() {
            let expected = RuntimeRecordFieldId::try_from_zero_based_ordinal(ordinal)
                .expect("field count was bounded before deriving IDs");
            if field.field != expected {
                return Err(RuntimeNominalRecordDomainError::FieldIdentity {
                    owner: self.owner,
                    ordinal,
                    expected,
                    actual: field.field,
                });
            }
        }
        Ok(())
    }

    #[must_use]
    pub const fn fields(&self) -> &[RuntimeNominalRecordDomainField] {
        &self.fields
    }
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct RuntimeNominalRecordDomainTable {
    domains: BTreeMap<RuntimePlanTypeId, RuntimeNominalRecordDomain>,
}

impl RuntimeNominalRecordDomainTable {
    pub(super) fn into_source_builder(self) -> RuntimeNominalRecordDomainTableBuilder {
        RuntimeNominalRecordDomainTableBuilder {
            domains: self.domains,
        }
    }

    /// Admits an already bounded private source candidate without cloning its
    /// fields or refreshing a resource allowance.
    pub(in crate::plan) fn from_source_domains(
        rows: Vec<RuntimeNominalRecordDomain>,
    ) -> Result<Self, RuntimeNominalRecordDomainError> {
        let mut domains = BTreeMap::new();
        for row in rows {
            row.validate()?;
            let owner = row.owner();
            if domains.insert(owner, row).is_some() {
                return Err(RuntimeNominalRecordDomainError::ConflictingDomain { owner });
            }
        }
        Ok(Self { domains })
    }

    #[must_use]
    pub fn len(&self) -> usize {
        self.domains.len()
    }

    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.domains.is_empty()
    }

    #[must_use]
    pub fn get(&self, owner: RuntimePlanTypeId) -> Option<&RuntimeNominalRecordDomain> {
        self.domains.get(&owner)
    }

    pub fn domains(&self) -> impl ExactSizeIterator<Item = &RuntimeNominalRecordDomain> {
        self.domains.values()
    }
}

#[derive(Debug)]
pub(crate) struct RuntimeNominalRecordDomainTableBuilder {
    domains: BTreeMap<RuntimePlanTypeId, RuntimeNominalRecordDomain>,
}

pub(crate) struct PreparedRuntimeNominalRecordDomainBatch {
    candidate: BTreeMap<RuntimePlanTypeId, RuntimeNominalRecordDomain>,
}

impl PreparedRuntimeNominalRecordDomainBatch {
    pub(crate) fn get(&self, owner: RuntimePlanTypeId) -> Option<&RuntimeNominalRecordDomain> {
        self.candidate.get(&owner)
    }
}

#[derive(Clone, Debug, Eq, Error, PartialEq)]
pub enum RuntimeNominalRecordDomainError {
    #[error("nominal-record owner type {owner} has conflicting field domains")]
    ConflictingDomain { owner: RuntimePlanTypeId },
    #[error("nominal-record owner type {owner} has an invalid shape: {source}")]
    Shape {
        owner: RuntimePlanTypeId,
        #[source]
        source: RuntimeNominalRecordShapeError,
    },
    #[error(
        "nominal-record owner type {owner} field {ordinal} has ID {actual}, expected {expected}"
    )]
    FieldIdentity {
        owner: RuntimePlanTypeId,
        ordinal: usize,
        expected: RuntimeRecordFieldId,
        actual: RuntimeRecordFieldId,
    },
    #[error("nominal-record owner type {owner} has too many fields: {actual}")]
    TooManyFields {
        owner: RuntimePlanTypeId,
        actual: usize,
    },
}

impl RuntimeNominalRecordDomainTableBuilder {
    pub(crate) fn len(&self) -> usize {
        self.domains.len()
    }

    #[must_use]
    pub(crate) const fn new() -> Self {
        Self {
            domains: BTreeMap::new(),
        }
    }

    pub(crate) fn contains_owner(&self, owner: RuntimePlanTypeId) -> bool {
        self.domains.contains_key(&owner)
    }

    #[must_use]
    pub(crate) fn get(&self, owner: RuntimePlanTypeId) -> Option<&RuntimeNominalRecordDomain> {
        self.domains.get(&owner)
    }

    pub(crate) fn prepare_batch(
        &self,
        domains: impl IntoIterator<Item = RuntimeNominalRecordDomain>,
    ) -> Result<PreparedRuntimeNominalRecordDomainBatch, RuntimeNominalRecordDomainError> {
        let domains = domains.into_iter().collect::<Box<[_]>>();
        let mut unique = Vec::<RuntimeNominalRecordDomain>::new();
        let mut unique_by_owner = BTreeMap::<RuntimePlanTypeId, usize>::new();
        for domain in &domains {
            domain.validate()?;
            if let Some(index) = unique_by_owner.get(&domain.owner).copied() {
                if unique[index] != *domain {
                    return Err(RuntimeNominalRecordDomainError::ConflictingDomain {
                        owner: domain.owner,
                    });
                }
            } else {
                unique_by_owner.insert(domain.owner, unique.len());
                unique.push(domain.clone());
            }
        }

        let mut candidate = self.domains.clone();
        for domain in unique {
            if let Some(existing) = self.domains.get(&domain.owner) {
                if existing != &domain {
                    return Err(RuntimeNominalRecordDomainError::ConflictingDomain {
                        owner: domain.owner,
                    });
                }
                continue;
            }
            candidate.insert(domain.owner, domain);
        }
        Ok(PreparedRuntimeNominalRecordDomainBatch { candidate })
    }

    pub(crate) fn commit_batch(&mut self, prepared: PreparedRuntimeNominalRecordDomainBatch) {
        self.domains = prepared.candidate;
    }

    #[must_use]
    pub(crate) fn finish(self) -> RuntimeNominalRecordDomainTable {
        RuntimeNominalRecordDomainTable {
            domains: self.domains,
        }
    }
}
