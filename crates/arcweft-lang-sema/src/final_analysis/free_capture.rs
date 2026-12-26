//! Typed local-input projection and collection for checked executable roots.

use std::collections::BTreeSet;

use arcweft_lang_hir::{
    identity::{ExprId, LocalId, StmtId},
    project::HirSemanticPathOwnerId,
    scope::CaptureAccess,
};

use crate::{
    semantic_coordinate::{
        CheckedSemanticPath, SemanticCoordinateIndex, StableCheckedBindingCoordinate,
    },
    types::{PreparedEffects, SemanticTypeDigest, TypeKind},
};

use super::{
    CheckedExecutableCapture, CheckedExpression, CheckedExpressionResolution,
    CheckedRecordValueSource, FinalSemanticAnalysisError, PreparedExpressionFact,
    match_edges::CheckedStructuralEdgeDraft,
};

#[cfg(test)]
mod tests;

/// One executable use, including HIR shorthand/capture positions without an
/// independent expression node.
#[derive(Clone, Copy, Debug, Eq, Hash, Ord, PartialEq, PartialOrd)]
pub enum CheckedLocalUseSite {
    Expression(ExprId),
    Place(ExprId),
    RecordField { owner: ExprId, source_ordinal: u32 },
    Capture { owner: ExprId, local: LocalId },
    StatementCapture { owner: StmtId, local: LocalId },
}

impl CheckedLocalUseSite {
    pub const fn owner(self) -> arcweft_lang_hir::body_edges::HirBodyChild {
        match self {
            Self::Expression(owner)
            | Self::Place(owner)
            | Self::RecordField { owner, .. }
            | Self::Capture { owner, .. } => {
                arcweft_lang_hir::body_edges::HirBodyChild::Expression(owner)
            }
            Self::StatementCapture { owner, .. } => {
                arcweft_lang_hir::body_edges::HirBodyChild::Statement(owner)
            }
        }
    }

    pub(crate) const fn expression_owner(self) -> Option<ExprId> {
        match self.owner() {
            arcweft_lang_hir::body_edges::HirBodyChild::Expression(owner) => Some(owner),
            arcweft_lang_hir::body_edges::HirBodyChild::Statement(_) => None,
        }
    }
}

impl From<ExprId> for CheckedLocalUseSite {
    fn from(owner: ExprId) -> Self {
        Self::Expression(owner)
    }
}

/// One expression's intrinsic input sources, projected from its owning checked
/// facts. These are transaction-local values, never a second stored read index.
pub(super) struct CheckedCaptureExpression<T = SemanticTypeDigest> {
    sources: Vec<CheckedLocalInputSource<T>>,
    record_sources: Option<Vec<super::prepared::PreparedRecordValueSource>>,
    descends: bool,
}

#[derive(Clone)]
pub(super) struct CheckedLocalInputSource<T = SemanticTypeDigest> {
    site: CheckedLocalUseSite,
    local: LocalId,
    ty: T,
    origin: Option<StableCheckedBindingCoordinate>,
    access: CaptureAccess,
}

/// The type attached to the exact source of a local use. Nested callable
/// creation can already carry an issued capture identity at this stage.
pub(super) enum PreparedCaptureType<'a> {
    Source(HirSemanticPathOwnerId, &'a TypeKind<PreparedEffects>),
    Issued(SemanticTypeDigest),
}

impl<T> CheckedLocalInputSource<T> {
    pub(super) const fn site(&self) -> CheckedLocalUseSite {
        self.site
    }
    pub(super) const fn local(&self) -> LocalId {
        self.local
    }
    pub(super) const fn access(&self) -> CaptureAccess {
        self.access
    }
    pub(super) fn source_order(
        &self,
        topology: &arcweft_lang_hir::project::HirProjectEvaluationTopology,
        record: impl Fn(ExprId) -> Option<Vec<super::prepared::PreparedRecordValueSource>>,
    ) -> Result<(u32, u8, u32), FinalSemanticAnalysisError> {
        let owner = self
            .site
            .expression_owner()
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        let index = topology
            .module(owner.module())
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?
            .expression_uses();
        let row = index
            .row(owner)
            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
        match self.site {
            CheckedLocalUseSite::RecordField { source_ordinal, .. } => {
                let fields = record(owner).ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                let ordinal = usize::try_from(source_ordinal)
                    .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
                if fields.get(ordinal)
                    != Some(&super::prepared::PreparedRecordValueSource::Local(
                        self.local,
                    ))
                {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
                let position = fields[..ordinal]
                    .iter()
                    .rev()
                    .find_map(|field| match field {
                        super::prepared::PreparedRecordValueSource::Expression(child) => {
                            Some(*child)
                        }
                        super::prepared::PreparedRecordValueSource::Local(_) => None,
                    })
                    .map(|child| {
                        index
                            .row(child)
                            .map(|row| row.subtree_end_ordinal())
                            .ok_or(FinalSemanticAnalysisError::InvalidOwner)
                    })
                    .transpose()?
                    .unwrap_or(
                        row.source_ordinal()
                            .checked_add(1)
                            .ok_or(FinalSemanticAnalysisError::InvalidOwner)?,
                    );
                Ok((position, 0, source_ordinal))
            }
            _ => Ok((row.source_ordinal(), 1, 0)),
        }
    }
}

impl CheckedLocalInputSource {
    pub(super) const fn value_type(&self) -> SemanticTypeDigest {
        self.ty
    }

    pub(super) fn admits_origin(&self, origin: &StableCheckedBindingCoordinate) -> bool {
        self.origin
            .as_ref()
            .is_none_or(|expected| expected == origin)
    }
}

impl CheckedLocalInputSource<PreparedCaptureType<'_>> {
    pub(super) fn seal(
        self,
        types: &mut super::type_seal::PublicationTypes<'_, '_>,
    ) -> Result<CheckedLocalInputSource, FinalSemanticAnalysisError> {
        let ty = match self.ty {
            PreparedCaptureType::Source(owner, ty) => {
                let mut source = types.source(owner)?;
                let ty = source.canonical(ty)?;
                source.digest(&ty)?
            }
            PreparedCaptureType::Issued(ty) => ty,
        };
        Ok(CheckedLocalInputSource {
            site: self.site,
            local: self.local,
            ty,
            origin: self.origin,
            access: self.access,
        })
    }
}

/// Projects the exact HIR-authenticated implicit region's selected facts.
/// HIR supplies membership and traversal positions, never local resolution.
pub(super) fn implicit_region_inputs<T>(
    topology: &arcweft_lang_hir::project::HirProjectEvaluationTopology,
    owner: ExprId,
    admitted: impl Fn(ExprId) -> bool,
    is_implicit_callable: impl Fn(ExprId) -> bool,
    expression: impl Fn(
        ExprId,
        CaptureAccess,
    ) -> Result<CheckedCaptureExpression<T>, FinalSemanticAnalysisError>,
    record: impl Fn(ExprId) -> Option<Vec<super::prepared::PreparedRecordValueSource>>,
) -> Result<Vec<CheckedLocalInputSource<T>>, FinalSemanticAnalysisError> {
    let module = topology
        .module(owner.module())
        .ok_or(FinalSemanticAnalysisError::InvalidOwner)?;
    let region = module
        .expression_uses()
        .implicit_callable_region(owner)
        .map_err(|_| FinalSemanticAnalysisError::InvalidOwner)?;
    let mut ordered = Vec::new();
    for row in module.expression_uses().rows().iter().filter(|row| {
        admitted(row.expression())
            && region.contains_executed_expression(row.expression(), &is_implicit_callable)
    }) {
        let inputs = expression(row.expression(), row.capture_access())?;
        for input in inputs.sources {
            // A finalized root's creation packet belongs to its enclosing
            // execution, not to this body's occurrences.
            if matches!(input.site, CheckedLocalUseSite::Capture { owner: capture_owner, .. } if capture_owner == owner)
            {
                continue;
            }
            let binding = module.local_origins().binding(input.local).ok_or(
                FinalSemanticAnalysisError::CaptureAuthority {
                    violation: super::CheckedCaptureAuthorityViolation::MissingLocalBinding {
                        local: input.local,
                    },
                },
            )?;
            if !region.contains_executed_binding(binding, &is_implicit_callable) {
                ordered.push((input.source_order(topology, &record)?, input));
            }
        }
    }
    ordered.sort_by_key(|(order, _)| *order);
    Ok(ordered.into_iter().map(|(_, input)| input).collect())
}

impl CheckedCaptureExpression {
    /// Closes the already authenticated sources without reconstructing their
    /// selection or origin. This temporary map serves only the requested root.
    pub(super) fn close_input_types(
        mut self,
        context: &super::CheckedClosedExecutionContext<'_>,
        types: &mut std::collections::BTreeMap<LocalId, TypeKind>,
    ) -> Result<Self, super::CheckedExecutionContextError> {
        for source in &mut self.sources {
            let original = context
                .analysis()
                .local(source.local)
                .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable {
                    owner: source.local,
                })?
                .ty();
            if original
                .semantic_identity_digest()
                .map_err(FinalSemanticAnalysisError::from)?
                != source.ty
            {
                return Err(FinalSemanticAnalysisError::WrongPayloadFamily.into());
            }
            let closed = match types.entry(source.local) {
                std::collections::btree_map::Entry::Occupied(entry) => entry.into_mut(),
                std::collections::btree_map::Entry::Vacant(entry) => {
                    entry.insert(context.instantiate_type(original)?)
                }
            };
            source.ty = context
                .environment()
                .semantic_type_identity(closed)
                .map_err(FinalSemanticAnalysisError::from)?;
        }
        Ok(self)
    }

    pub(super) fn from_place(
        owner: ExprId,
        place: &super::CheckedPlace,
        ty: &TypeKind,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        Ok(Self {
            sources: vec![CheckedLocalInputSource {
                site: CheckedLocalUseSite::Place(owner),
                local: place.local_id(),
                ty: ty.semantic_identity_digest()?,
                origin: None,
                access: CaptureAccess::Reassign,
            }],
            record_sources: None,
            descends: false,
        })
    }
    pub(super) fn from_checked<'expr>(
        owner: ExprId,
        checked: &CheckedExpression,
        record_fields: &[super::CheckedExpressionRecordField],
        local_type: impl Fn(LocalId) -> Option<TypeKind>,
        source: impl Fn(ExprId) -> Option<&'expr CheckedExpression>,
        access: CaptureAccess,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut value = Self {
            sources: Vec::new(),
            record_sources: matches!(
                checked.resolution(),
                CheckedExpressionResolution::Nominal(_)
            )
            .then(|| {
                record_fields
                    .iter()
                    .map(|field| field.slot().source())
                    .collect()
            }),
            descends: !matches!(
                checked.resolution(),
                CheckedExpressionResolution::Closure(_)
                    | CheckedExpressionResolution::ImplicitCallable(_)
            ),
        };
        if let Some(local) = checked.execution_local_use() {
            value.push_typed(
                CheckedLocalUseSite::Expression(owner),
                local,
                checked.source_value_type(),
                access,
            )?;
        }
        if let Some(local) = checked
            .field_root(|child| source(child).and_then(CheckedExpression::local_place_source))
        {
            let ty = local_type(local)
                .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable { owner: local })?;
            value.push_typed(
                CheckedLocalUseSite::Expression(owner),
                local,
                Some(&ty),
                access,
            )?;
            value.descends = false;
        }
        if let Some(local) = checked.inspection_root(&source) {
            let ty = local_type(local)
                .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable { owner: local })?;
            value.push_typed(
                CheckedLocalUseSite::Place(owner),
                local,
                Some(&ty),
                CaptureAccess::Read,
            )?;
            value.descends = false;
        }
        for field in record_fields
            .iter()
            .filter(|_| value.record_sources.is_some())
        {
            if let CheckedRecordValueSource::Binding(source) = field.source() {
                value.sources.push(CheckedLocalInputSource {
                    site: CheckedLocalUseSite::RecordField {
                        owner,
                        source_ordinal: field.source_ordinal(),
                    },
                    local: source.raw(),
                    ty: field.field_type(),
                    origin: Some(source.coordinate().clone()),
                    access: CaptureAccess::Read,
                });
            }
        }
        value.include_resolution(
            owner,
            checked.resolution(),
            |local| {
                local_type(local)
                    .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable { owner: local })?
                    .semantic_identity_digest()
                    .map_err(Into::into)
            },
            |digest| digest,
        )?;
        Ok(value)
    }

    pub(super) fn from_statement(
        owner: StmtId,
        checked: &super::CheckedStatement,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let mut value = Self {
            sources: Vec::new(),
            record_sources: None,
            descends: false,
        };
        if let super::CheckedStatementPayload::Defer(defer) = checked.payload() {
            for capture in defer.captures() {
                value.sources.push(CheckedLocalInputSource {
                    site: CheckedLocalUseSite::StatementCapture {
                        owner,
                        local: capture.local(),
                    },
                    local: capture.local(),
                    ty: capture.ty().semantic_identity_digest()?,
                    origin: Some(capture.origin().clone()),
                    access: CaptureAccess::Read,
                });
            }
        }
        Ok(value)
    }

    fn push_typed(
        &mut self,
        site: CheckedLocalUseSite,
        local: LocalId,
        ty: Option<&TypeKind>,
        access: CaptureAccess,
    ) -> Result<(), FinalSemanticAnalysisError> {
        let ty = ty.ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
        self.push_source(site, local, ty.semantic_identity_digest()?, access);
        Ok(())
    }
}

impl<'a> CheckedCaptureExpression<PreparedCaptureType<'a>> {
    pub(super) fn from_prepared(
        owner: ExprId,
        fact: &'a PreparedExpressionFact,
        local_type: impl Fn(LocalId) -> Option<&'a TypeKind<PreparedEffects>>,
        source: impl Fn(ExprId) -> Option<&'a PreparedExpressionFact>,
        access: CaptureAccess,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let resolution = fact.checked_resolution();
        if matches!(resolution, Some(CheckedExpressionResolution::Nominal(_))) {
            // The prepared record owns its source order and field types
            // until the structural record slots join the final plan.
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        let mut value = Self {
            sources: Vec::new(),
            record_sources: None,
            descends: !fact.creates_implicit_callable()
                && !matches!(resolution, Some(CheckedExpressionResolution::Closure(_))),
        };
        let binding_type = |local: LocalId| {
            let ty = local_type(local)
                .ok_or(FinalSemanticAnalysisError::LocalTypeUnavailable { owner: local })?;
            Ok(PreparedCaptureType::Source(local.into(), ty))
        };
        if let Some(local) = fact.execution_local_use() {
            let ty = fact
                .source_value_type()
                .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
            value.push_source(
                CheckedLocalUseSite::Expression(owner),
                local,
                PreparedCaptureType::Source(owner.into(), ty),
                access,
            );
        }
        if let PreparedExpressionFact::ProjectRecord(record) = fact {
            value.record_sources =
                Some(record.fields().iter().map(|field| field.source()).collect());
            for field in record.fields() {
                if let super::prepared::PreparedRecordValueSource::Local(local) = field.source() {
                    value.push_source(
                        CheckedLocalUseSite::RecordField {
                            owner,
                            source_ordinal: field.source_ordinal(),
                        },
                        local,
                        PreparedCaptureType::Source(owner.into(), field.field_type()),
                        CaptureAccess::Read,
                    );
                }
            }
        }
        if let Some(local) = fact
            .field_root(|child| source(child).and_then(PreparedExpressionFact::local_place_source))
        {
            value.push_source(
                CheckedLocalUseSite::Expression(owner),
                local,
                binding_type(local)?,
                access,
            );
            value.descends = false;
        }
        if let Some(local) = fact.inspection_root(&source) {
            value.push_source(
                CheckedLocalUseSite::Place(owner),
                local,
                binding_type(local)?,
                CaptureAccess::Read,
            );
            value.descends = false;
        }
        if let Some(resolution) = resolution {
            value.include_resolution(
                owner,
                resolution,
                binding_type,
                PreparedCaptureType::Issued,
            )?;
        }
        if let PreparedExpressionFact::OwnerBound(owner_bound) = fact
            && let super::PreparedOwnerBoundResolution::ImplicitNominalBody { identity, .. } =
                owner_bound.resolution()
        {
            value.include_implicit_captures(
                owner,
                identity.captures(),
                PreparedCaptureType::Issued,
            );
        }
        Ok(value)
    }

    pub(super) fn seal_types(
        self,
        types: &mut super::type_seal::PublicationTypes<'_, '_>,
    ) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError> {
        let sources = self
            .sources
            .into_iter()
            .map(|source| source.seal(types))
            .collect::<Result<_, _>>()?;
        Ok(CheckedCaptureExpression {
            sources,
            record_sources: self.record_sources,
            descends: self.descends,
        })
    }
}

impl<T> CheckedCaptureExpression<T> {
    fn push_source(
        &mut self,
        site: CheckedLocalUseSite,
        local: LocalId,
        ty: T,
        access: CaptureAccess,
    ) {
        self.sources.push(CheckedLocalInputSource {
            site,
            local,
            ty,
            origin: None,
            access,
        });
    }

    fn include_resolution(
        &mut self,
        owner: ExprId,
        resolution: &CheckedExpressionResolution,
        local_type: impl Fn(LocalId) -> Result<T, FinalSemanticAnalysisError>,
        issued: impl Fn(SemanticTypeDigest) -> T,
    ) -> Result<(), FinalSemanticAnalysisError> {
        match resolution {
            CheckedExpressionResolution::Closure(closure) => {
                for capture in closure.captures() {
                    self.push_source(
                        CheckedLocalUseSite::Capture {
                            owner,
                            local: capture.local(),
                        },
                        capture.local(),
                        local_type(capture.local())?,
                        capture.mode(),
                    );
                }
            }
            CheckedExpressionResolution::ImplicitCallable(callable) => {
                self.include_implicit_captures(owner, callable.captures(), issued);
            }
            _ => {}
        }
        Ok(())
    }

    fn include_implicit_captures(
        &mut self,
        owner: ExprId,
        captures: &[super::CheckedImplicitCapture],
        issued: impl Fn(SemanticTypeDigest) -> T,
    ) {
        for capture in captures {
            self.sources.push(CheckedLocalInputSource {
                site: CheckedLocalUseSite::Capture {
                    owner,
                    local: capture.lookup_local(),
                },
                local: capture.lookup_local(),
                ty: issued(capture.value_type()),
                origin: Some(capture.origin().clone()),
                access: capture.mode(),
            });
        }
    }

    pub(super) fn sources(&self) -> impl Iterator<Item = &CheckedLocalInputSource<T>> + '_ {
        self.sources.iter()
    }

    pub(super) fn record_source_at(
        &self,
        source_ordinal: u32,
    ) -> Option<&CheckedLocalInputSource<T>> {
        self.sources
            .binary_search_by_key(&source_ordinal, |source| match source.site {
                CheckedLocalUseSite::RecordField { source_ordinal, .. } => source_ordinal,
                _ => u32::MAX,
            })
            .ok()
            .map(|index| &self.sources[index])
    }
}

enum CheckedLocalInputStep {
    Expression(ExprId),
    Input(CheckedLocalInputSource),
}

/// Walks the selected expression authority, interleaving record values and
/// shorthand inputs in authored field order. Creation captures stop latent
/// bodies; the root's caller determines whether an implicit body is executed.
pub(super) fn ordered_checked_local_inputs(
    root: ExprId,
    mut expression: impl FnMut(ExprId) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError>,
    children: impl Fn(ExprId) -> Result<Vec<ExprId>, FinalSemanticAnalysisError>,
    admitted: impl Fn(ExprId) -> bool,
) -> Result<Vec<CheckedLocalInputSource>, FinalSemanticAnalysisError> {
    let mut pending = vec![CheckedLocalInputStep::Expression(root)];
    let mut visited = BTreeSet::new();
    let mut inputs = Vec::new();
    while let Some(step) = pending.pop() {
        match step {
            CheckedLocalInputStep::Input(input) => inputs.push(input),
            CheckedLocalInputStep::Expression(owner) => {
                if !admitted(owner) || !visited.insert(owner) {
                    continue;
                }
                let projected = expression(owner)?;
                if let Some(fields) = &projected.record_sources {
                    let mut ordered = Vec::with_capacity(fields.len());
                    let mut binding_count = 0;
                    for (ordinal, field) in fields.iter().enumerate() {
                        ordered.push(match *field {
                            super::prepared::PreparedRecordValueSource::Expression(child) => {
                                CheckedLocalInputStep::Expression(child)
                            }
                            super::prepared::PreparedRecordValueSource::Local(local) => {
                                let ordinal = u32::try_from(ordinal)
                                    .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
                                let source = projected
                                    .record_source_at(ordinal)
                                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                                if source.local != local {
                                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                                }
                                binding_count += 1;
                                CheckedLocalInputStep::Input(source.clone())
                            }
                        });
                    }
                    if binding_count != projected.sources.len() {
                        return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                    }
                    pending.extend(ordered.into_iter().rev());
                } else {
                    if projected.descends {
                        pending.extend(
                            children(owner)?
                                .into_iter()
                                .rev()
                                .map(CheckedLocalInputStep::Expression),
                        );
                    }
                    pending.extend(
                        projected
                            .sources
                            .into_iter()
                            .rev()
                            .map(CheckedLocalInputStep::Input),
                    );
                }
            }
        }
    }
    Ok(inputs)
}

/// Issues free-input evidence from one exact root and its selected inventory.
/// The same collector consumes a callback traversal or an eager execution fold.
pub(super) struct CheckedFreeLocalCollector<'a, 'coordinate, F> {
    root: CheckedSemanticPath,
    type_scope: crate::types::GenericScope,
    coordinates: &'a SemanticCoordinateIndex<'coordinate, 'coordinate>,
    local_type: F,
    captured: BTreeSet<LocalId>,
    captures: Vec<CheckedExecutableCapture>,
}

impl<'a, 'coordinate, F: Fn(LocalId) -> Option<TypeKind>>
    CheckedFreeLocalCollector<'a, 'coordinate, F>
{
    pub(super) fn new(
        root: ExprId,
        coordinates: &'a SemanticCoordinateIndex<'coordinate, 'coordinate>,
        local_type: F,
    ) -> Result<Self, FinalSemanticAnalysisError> {
        let root = coordinates
            .expression_evidence(root)
            .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?
            .into_coordinate();
        Ok(Self::at_path(
            root,
            coordinates,
            local_type,
            crate::types::GenericScope::default(),
        ))
    }

    pub(super) fn at_path(
        root: CheckedSemanticPath,
        coordinates: &'a SemanticCoordinateIndex<'coordinate, 'coordinate>,
        local_type: F,
        type_scope: crate::types::GenericScope,
    ) -> Self {
        Self {
            root,
            type_scope,
            coordinates,
            local_type,
            captured: BTreeSet::new(),
            captures: Vec::new(),
        }
    }

    pub(super) fn include(
        &mut self,
        inputs: CheckedCaptureExpression,
    ) -> Result<(), FinalSemanticAnalysisError> {
        self.include_sources(inputs.sources)
    }

    /// Projects the same authenticated free sources for an executable input
    /// ABI. Consumers retain occurrences; the collector alone decides which
    /// bindings are external to the root and authenticates their type/origin.
    pub(super) fn include_with_free_sources(
        &mut self,
        inputs: CheckedCaptureExpression,
        mut free: impl FnMut(CheckedLocalInputSource),
    ) -> Result<(), FinalSemanticAnalysisError> {
        for source in inputs.sources {
            if self.include_source(&source)? {
                free(source);
            }
        }
        Ok(())
    }

    fn include_sources(
        &mut self,
        sources: Vec<CheckedLocalInputSource>,
    ) -> Result<(), FinalSemanticAnalysisError> {
        for source in sources {
            self.include_source(&source)?;
        }
        Ok(())
    }

    fn include_source(
        &mut self,
        source: &CheckedLocalInputSource,
    ) -> Result<bool, FinalSemanticAnalysisError> {
        let accepted = (self.local_type)(source.local).ok_or(
            FinalSemanticAnalysisError::LocalTypeUnavailable {
                owner: source.local,
            },
        )?;
        let origin = self
            .coordinates
            .binding(source.local)
            .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?;
        if accepted
            .semantic_identity_digest()
            .or_else(|_| accepted.semantic_identity_digest_in_scope(&self.type_scope))?
            != source.ty
            || !source.admits_origin(&origin)
        {
            return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
        }
        if origin.path().is_at_or_below(&self.root) {
            return Ok(false);
        }
        if self.captured.insert(source.local) {
            self.captures.push(CheckedExecutableCapture::new(
                source.local,
                origin,
                accepted,
            ));
        }
        Ok(true)
    }

    pub(super) fn finish(self) -> Box<[CheckedExecutableCapture]> {
        self.captures.into_boxed_slice()
    }
}

/// Collects a callback body's inputs through the one selected edge authority.
pub(super) fn collect_checked_free_locals(
    root: ExprId,
    coordinates: &SemanticCoordinateIndex<'_, '_>,
    structural_edges: &CheckedStructuralEdgeDraft,
    type_scope: crate::types::GenericScope,
    expression: impl FnMut(ExprId) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError>,
    local_type: impl Fn(LocalId) -> Option<TypeKind>,
) -> Result<Box<[CheckedExecutableCapture]>, FinalSemanticAnalysisError> {
    let root_coordinate = coordinates
        .expression_evidence(root)
        .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?
        .into_coordinate();
    let mut collector =
        CheckedFreeLocalCollector::at_path(root_coordinate, coordinates, local_type, type_scope);
    let sources = ordered_checked_local_inputs(
        root,
        expression,
        |owner| {
            structural_edges
                .free_capture_children(owner)
                .map(Iterator::collect)
                .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)
        },
        |_| true,
    )?;
    collector.include_sources(sources)?;
    Ok(collector.finish())
}

impl super::FinalSemanticAnalysis {
    pub(super) fn checked_capture_inputs(
        &self,
        owner: ExprId,
    ) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError> {
        let checked = self
            .expression(owner)
            .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
        self.capture_inputs_for(owner, checked)
    }

    pub(super) fn checked_body_capture_inputs(
        &self,
        owner: ExprId,
    ) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError> {
        let checked = self
            .expression(owner)
            .ok_or(FinalSemanticAnalysisError::ExpressionTypeUnavailable { owner })?;
        let body = match checked.resolution() {
            CheckedExpressionResolution::ImplicitCallable(callable) => match callable.body() {
                super::CheckedImplicitCallableBody::Plain(body) => body,
                _ => return Err(FinalSemanticAnalysisError::WrongPayloadFamily),
            },
            _ => checked,
        };
        self.capture_inputs_for(owner, body)
    }

    fn capture_inputs_for(
        &self,
        owner: ExprId,
        checked: &CheckedExpression,
    ) -> Result<CheckedCaptureExpression, FinalSemanticAnalysisError> {
        if let CheckedExpressionResolution::Closure(closure) = checked.resolution() {
            for capture in closure.captures() {
                let capture_type = self
                    .capture(capture.capture())
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                let binding = self
                    .local(capture.local())
                    .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?;
                if capture_type.ty() != binding.ty() {
                    return Err(FinalSemanticAnalysisError::WrongPayloadFamily);
                }
            }
        }
        let fields = self
            .checked_expression_edge_fact(owner)
            .map_err(|_| FinalSemanticAnalysisError::WrongPayloadFamily)?
            .record_fields();
        let access = self
            .hir_topology()
            .module(owner.module())
            .and_then(|module| module.expression_uses().row(owner))
            .ok_or(FinalSemanticAnalysisError::WrongPayloadFamily)?
            .capture_access();
        CheckedCaptureExpression::from_checked(
            owner,
            checked,
            fields,
            |local| self.local(local).map(|binding| binding.ty().clone()),
            |child| self.expression(child),
            access,
        )
    }
}
