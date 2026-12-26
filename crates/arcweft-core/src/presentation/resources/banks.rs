//! One custody owner for all execution banks and their pending retirements.

use super::*;
use crate::value::ownership::RuntimeValueOwnershipRequirement;
use crate::value::{
    AwbcRuntimeValueSnapshot, AwbcRuntimeValueSnapshotError, RuntimePayload,
    RuntimeRetainedValueAdmission, RuntimeStoredValue,
};

/// Bank cursors survive empty scopes and dialogue completion. Recreating a bank
/// would let an old token alias a newly issued resource with the same cursor.
#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(
    deny_unknown_fields,
    bound(
        serialize = "L: Serialize, V: Serialize",
        deserialize = "L: Deserialize<'de>, V: Deserialize<'de>"
    )
)]
pub struct PresentationBanks<V, L = PresentationLedger<V>> {
    #[serde(with = "crate::ordered_rows")]
    ledgers: BTreeMap<RuntimePresentationBankId, L>,
    pub(super) retirements: Vec<PresentationRetirement<V>>,
}

/// The same owning grammar with inert ledger storage and no program or policy
/// authority. Only this storage specialization has a wire reader.
pub(crate) type PresentationBanksSaveSnapshot = PresentationBanks<
    PresentationBody<AwbcRuntimeValueSnapshot>,
    PresentationLedgerState<PresentationBody<AwbcRuntimeValueSnapshot>>,
>;

impl<V, L> PresentationBanks<V, L> {
    pub(crate) fn bank_ids(&self) -> impl Iterator<Item = RuntimePresentationBankId> + '_ {
        self.ledgers.keys().copied()
    }
}

impl<V> PresentationBanks<V> {
    pub(super) fn active_leases(&self) -> impl Iterator<Item = &PresentationLease<V>> {
        self.ledgers.values().flat_map(|ledger| {
            ledger
                .state
                .leases
                .values()
                .filter(|lease| lease.body.is_some())
        })
    }

    /// A read/removal never creates a ledger or advances an identity frontier.
    pub(crate) fn validate_slot_bank(
        &self,
        program: &RuntimeProgramOwner,
        bank: RuntimePresentationBankId,
    ) -> Result<(), RuntimePresentationError> {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        root.validate_program(program)?;
        if !bank.matches_artifact(root.state.artifact) {
            return Err(RuntimePresentationError::Program);
        }
        if let Some(ledger) = self.ledgers.get(&bank) {
            ledger.validate_program(program)?;
        }
        Ok(())
    }

    pub(crate) fn clear_slot(
        &mut self,
        program: &RuntimeProgramOwner,
        bank: RuntimePresentationBankId,
        address: &PresentationSlotAddress,
    ) -> Result<Option<V>, RuntimePresentationError> {
        self.validate_slot_bank(program, bank)?;
        self.ledgers
            .get_mut(&bank)
            .map(|ledger| ledger.clear(program, address))
            .transpose()
            .map(Option::flatten)
    }

    /// Read-only admission precedes minting a grant in the caller's real scope.
    /// A not-yet-created bank has no occupant to displace.
    pub(crate) fn preflight_registration_site(
        &self,
        program: &RuntimeProgramOwner,
        bank: RuntimePresentationBankId,
        site: &PresentationRegistrationSite,
    ) -> Result<(), RuntimePresentationError> {
        self.preflight_register(program)?;
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        if !bank.matches_artifact(root.state.artifact) {
            return Err(RuntimePresentationError::Program);
        }
        let Some(ledger) = self.ledgers.get(&bank) else {
            return if self.ledgers.len() >= root.limits.scopes {
                Err(RuntimePresentationError::ScopeCapacity)
            } else {
                Ok(())
            };
        };
        ledger.preflight_register(program)?;
        let displaced = match site {
            PresentationRegistrationSite::Independent(_) => false,
            PresentationRegistrationSite::Slot(address) => ledger.state.leases.values().any(
                |lease| matches!(&lease.site, PresentationRegistrationSite::Slot(actual) if actual == address)
                    && lease.body.is_some(),
            ),
        };
        if displaced && self.retirements.len() >= ledger.limits.handles {
            return Err(RuntimePresentationError::RetirementCapacity);
        }
        Ok(())
    }

    /// Registers one occupant and retains the displaced body's original token.
    /// Queue capacity and every ledger check precede displacement or issuance.
    pub(crate) fn register_and_retire(
        &mut self,
        program: &RuntimeProgramOwner,
        scope: PresentationScopeOwner,
        site: PresentationRegistrationSite,
        body: V,
    ) -> Result<RuntimePresentationHandleToken, PresentationRegisterError<V>> {
        let prepared = (|| {
            self.preflight_registration_site(program, scope.bank, &site)?;
            let ledger = self
                .ledgers
                .get(&scope.bank)
                .ok_or(RuntimePresentationError::Owner)?;
            ledger.validate_scope(scope)?;
            Ok(())
        })();
        if let Err(cause) = prepared {
            return Err(PresentationRegisterError { cause, body });
        }
        let (token, displaced) = self
            .ledgers
            .get_mut(&scope.bank)
            .expect("exclusive preflight retains the issuing ledger")
            .register(program, scope, site, body)?;
        self.retirements.extend(displaced);
        Ok(token)
    }

    /// One handle method changes its original bank. Queue admission precedes
    /// consuming a terminal handle, so rejection preserves the complete owner.
    pub(crate) fn apply_handle_method(
        &mut self,
        program: &RuntimeProgramOwner,
        token: &RuntimePresentationHandleToken,
        owner: Option<PresentationScopeOwner>,
        method: arcweft_interaction_model::presentation::PresentationHandleMethodId,
    ) -> Result<(), RuntimePresentationError> {
        use arcweft_interaction_model::presentation::PresentationHandleOperation;
        let ledger = self
            .ledgers
            .get(&token.bank())
            .ok_or(RuntimePresentationError::Owner)?;
        let issuance = ledger.preflight_handle_method(program, token, owner, method)?;
        if matches!(method.operation(), PresentationHandleOperation::Retire)
            && ledger.state.leases[&issuance].body.is_some()
            && self.retirements.len() >= ledger.limits.handles
        {
            return Err(RuntimePresentationError::RetirementCapacity);
        }
        let body = self
            .ledgers
            .get_mut(&token.bank())
            .expect("exclusive admission retains the original bank")
            .apply_handle_method(program, token, owner, method)?;
        if let Some(body) = body {
            self.retirements.push(PresentationRetirement {
                token: token.clone(),
                body,
            });
        }
        Ok(())
    }

    /// Selects a grant only from the executing owner's actual scope bindings.
    /// Coordinates decoded from a token cannot manufacture this authority.
    pub(crate) fn handle_scope<'scope>(
        &self,
        program: &RuntimeProgramOwner,
        token: &RuntimePresentationHandleToken,
        bindings: impl IntoIterator<Item = &'scope RuntimePresentationScopeBinding>,
    ) -> Result<Option<PresentationScopeOwner>, RuntimePresentationError> {
        let ledger = self
            .ledgers
            .get(&token.bank())
            .ok_or(RuntimePresentationError::Owner)?;
        let lease = ledger
            .state
            .leases
            .get(&token.issuance())
            .ok_or(RuntimePresentationError::UnknownHandle)?;
        ledger.validate_handle(program, token, lease.owner)?;
        if let Some(owner) = lease.owner
            && !bindings.into_iter().any(|binding| {
                binding.program.same_program(program)
                    && binding
                        .grants
                        .get(&token.bank())
                        .is_some_and(|grant| grant.owner == owner)
            })
        {
            return Err(RuntimePresentationError::Owner);
        }
        Ok(lease.owner)
    }

    /// Rebinds one original receipt to an admitted destination without retiring its issuer scope.
    pub(crate) fn promote_handle(
        &mut self,
        program: &RuntimeProgramOwner,
        token: &RuntimePresentationHandleToken,
        source: Option<PresentationScopeOwner>,
        destination: PresentationScopeExit<PresentationScopeTarget<'_>>,
    ) -> Result<(), RuntimePresentationError> {
        self.ledgers
            .get(&token.bank())
            .ok_or(RuntimePresentationError::UnknownHandle)?
            .validate_handle(program, token, source)?;
        self.transition_scope_contour(
            program,
            Vec::new(),
            Some(destination),
            std::slice::from_ref(token),
            &[],
        )
    }

    /// Retires every lease held by the checked displaced storage in one commit.
    pub(crate) fn discard_displaced_handles<'scope, I>(
        &mut self,
        program: &RuntimeProgramOwner,
        tokens: &[RuntimePresentationHandleToken],
        bindings: impl Fn() -> I,
    ) -> Result<(), RuntimePresentationError>
    where
        I: IntoIterator<Item = &'scope RuntimePresentationScopeBinding>,
    {
        for token in tokens {
            self.handle_scope(program, token, bindings())?;
        }
        self.transition_scope_contour(program, Vec::new(), None, &[], tokens)
    }

    pub(crate) fn new(
        program: RuntimeProgramOwner,
        artifact: RuntimeArtifactFingerprint,
        limits: PresentationLedgerLimits,
    ) -> Self {
        Self {
            ledgers: std::iter::once((
                RuntimePresentationBankId::Root,
                PresentationLedger::new(program, artifact, RuntimePresentationBankId::Root, limits),
            ))
            .collect(),
            retirements: Vec::new(),
        }
    }

    pub(crate) fn ledger_mut(
        &mut self,
        bank: RuntimePresentationBankId,
    ) -> Result<&mut PresentationLedger<V>, RuntimePresentationError> {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        if !bank.matches_artifact(root.state.artifact) {
            return Err(RuntimePresentationError::Program);
        }
        if !self.ledgers.contains_key(&bank) && self.ledgers.len() >= root.limits.scopes {
            return Err(RuntimePresentationError::ScopeCapacity);
        }
        let program = root.program.clone();
        let artifact = root.state.artifact;
        let limits = root.limits;
        Ok(self
            .ledgers
            .entry(bank)
            .or_insert_with(|| PresentationLedger::new(program, artifact, bank, limits)))
    }

    pub(crate) fn preflight_register(
        &self,
        program: &RuntimeProgramOwner,
    ) -> Result<(), RuntimePresentationError> {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        root.validate_program(program)?;
        if self
            .ledgers
            .values()
            .map(|ledger| ledger.state.leases.len())
            .try_fold(0usize, usize::checked_add)
            .is_none_or(|count| count >= root.limits.handles)
        {
            return Err(RuntimePresentationError::Capacity);
        }
        Ok(())
    }

    pub(crate) fn retire_bound_scope(
        &mut self,
        program: &RuntimeProgramOwner,
        execution: ExecutionInstanceId,
        fiber: RuntimePersistentFiberId,
        target: PresentationScopeTarget<'_>,
    ) -> Result<(), RuntimePresentationError> {
        self.retire_bound_scopes(program, execution, fiber, vec![target])
    }

    /// Retires an actual lexical/frame contour in caller-supplied unwind order.
    /// Every grant and the aggregate queue capacity precedes the first mutation.
    pub(crate) fn retire_bound_scopes(
        &mut self,
        program: &RuntimeProgramOwner,
        execution: ExecutionInstanceId,
        fiber: RuntimePersistentFiberId,
        targets: Vec<PresentationScopeTarget<'_>>,
    ) -> Result<(), RuntimePresentationError> {
        self.retire_scope_contour(
            program,
            targets
                .into_iter()
                .map(|scope| PresentationScopeExit {
                    execution,
                    fiber,
                    scope,
                })
                .collect(),
        )
    }

    pub(crate) fn preflight_scope_contour<'scope>(
        &self,
        program: &RuntimeProgramOwner,
        targets: impl IntoIterator<Item = PresentationScopeExit<PresentationScopeRef<'scope>>>,
    ) -> Result<(), RuntimePresentationError> {
        let owners = self.inspect_scope_contour(program, targets)?;
        self.preflight_scope_retirements(
            &owners,
            &std::collections::BTreeSet::new(),
            &std::collections::BTreeSet::new(),
        )
    }

    fn inspect_scope_contour<'scope>(
        &self,
        program: &RuntimeProgramOwner,
        targets: impl IntoIterator<Item = PresentationScopeExit<PresentationScopeRef<'scope>>>,
    ) -> Result<std::collections::BTreeSet<PresentationScopeOwner>, RuntimePresentationError> {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        root.validate_program(program)?;
        let mut seen = std::collections::BTreeSet::new();
        for target in targets {
            let Some(binding) = target.scope.binding else {
                continue;
            };
            if binding.grants.is_empty() {
                return Err(RuntimePresentationError::InvalidState);
            }
            if !binding.program.same_program(program) {
                return Err(RuntimePresentationError::Owner);
            }
            for (bank, grant) in &binding.grants {
                if *bank != grant.owner.bank {
                    return Err(RuntimePresentationError::Owner);
                }
                let ledger = self
                    .ledgers
                    .get(bank)
                    .ok_or(RuntimePresentationError::Owner)?;
                ledger.validate_bound_scope(
                    program,
                    target.execution,
                    target.fiber,
                    PresentationScopeRef {
                        binding: Some(binding),
                        anchor: target.scope.anchor,
                    },
                )?;
                if ledger.limits != root.limits || !seen.insert(grant.owner) {
                    return Err(RuntimePresentationError::InvalidState);
                }
            }
        }
        Ok(seen)
    }

    fn preflight_scope_retirements(
        &self,
        owners: &std::collections::BTreeSet<PresentationScopeOwner>,
        escaping: &std::collections::BTreeSet<RuntimePresentationHandleToken>,
        discarding: &std::collections::BTreeSet<RuntimePresentationHandleToken>,
    ) -> Result<(), RuntimePresentationError> {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        let retiring = self
            .ledgers
            .values()
            .flat_map(|ledger| ledger.state.leases.values())
            .filter(|lease| {
                (lease.owner.is_some_and(|owner| owners.contains(&owner))
                    || discarding.contains(&lease.token))
                    && lease.body.is_some()
                    && !escaping.contains(&lease.token)
            })
            .count();
        if self
            .retirements
            .len()
            .checked_add(retiring)
            .is_none_or(|count| count > root.limits.handles)
        {
            return Err(RuntimePresentationError::RetirementCapacity);
        }
        Ok(())
    }

    pub(crate) fn retire_scope_contour(
        &mut self,
        program: &RuntimeProgramOwner,
        targets: Vec<PresentationScopeExit<PresentationScopeTarget<'_>>>,
    ) -> Result<(), RuntimePresentationError> {
        self.preflight_scope_contour(
            program,
            targets.iter().map(|target| PresentationScopeExit {
                execution: target.execution,
                fiber: target.fiber,
                scope: target.scope.as_ref(),
            }),
        )?;
        for mut target in targets {
            let Some(binding) = target.scope.binding() else {
                continue;
            };
            let banks = binding.banks().collect::<Vec<_>>();
            for bank in banks {
                self.retirements.extend(
                    self.ledgers
                        .get_mut(&bank)
                        .expect("every issuing ledger was preflighted")
                        .exit_bound_scope(
                            program,
                            target.execution,
                            target.fiber,
                            target.scope.reborrow(),
                        )
                        .expect("exclusive contour and ledger borrows retain the preflight"),
                );
            }
        }
        Ok(())
    }

    #[cfg(test)]
    pub(crate) fn retirements(&self) -> &[PresentationRetirement<V>] {
        &self.retirements
    }

    #[cfg(test)]
    pub(crate) fn retirements_mut(&mut self) -> &mut Vec<PresentationRetirement<V>> {
        &mut self.retirements
    }
}

impl<V> PresentationBanks<PresentationBody<V>> {
    /// All headers across all banks precede every retained body, under the same
    /// original-program allowance. Equal local cursors never share custody.
    pub(crate) fn admit_retained(
        &self,
        program: &RuntimeProgramOwner,
        artifact: RuntimeArtifactFingerprint,
        admission: &mut RuntimeRetainedValueAdmission,
    ) -> Result<(), AwbcRuntimeValueSnapshotError>
    where
        V: RuntimeStoredValue,
    {
        self.admit_retained_for_slot_removal(program, artifact, admission, None)
    }

    pub(crate) fn admit_retained_for_slot_removal(
        &self,
        program: &RuntimeProgramOwner,
        artifact: RuntimeArtifactFingerprint,
        admission: &mut RuntimeRetainedValueAdmission,
        removal: Option<PresentationSlotRemovalAdmission<'_>>,
    ) -> Result<(), AwbcRuntimeValueSnapshotError>
    where
        V: RuntimeStoredValue,
    {
        let result = (|| {
            if let Some(removal) = removal {
                self.validate_slot_bank(program, removal.bank)?;
                removal
                    .address
                    .validate()
                    .map_err(|_| RuntimePresentationError::InvalidState)?;
            }
            let root = self
                .ledgers
                .get(&RuntimePresentationBankId::Root)
                .ok_or(RuntimePresentationError::InvalidState)?;
            admission.validate_metadata_collection(self.ledgers.len())?;
            if self.ledgers.len() > root.limits.scopes {
                return Err(RuntimePresentationError::InvalidState.into());
            }
            let mut proof: Option<PresentationAdmission> = None;
            let mut handles = 0usize;
            for (bank, ledger) in &self.ledgers {
                admission.validate_metadata(bank)?;
                if *bank != ledger.bank || ledger.limits != root.limits {
                    return Err(RuntimePresentationError::InvalidState.into());
                }
                handles = handles
                    .checked_add(ledger.state.leases.len())
                    .ok_or(RuntimePresentationError::Capacity)?;
                if handles > root.limits.handles {
                    return Err(RuntimePresentationError::Capacity.into());
                }
                let next = ledger.admit_ownership(program, artifact, admission)?;
                if let Some(proof) = &mut proof {
                    proof.merge(next)?;
                } else {
                    proof = Some(next);
                }
            }
            admission.validate_metadata_collection(self.retirements.len())?;
            if self.retirements.len() > root.limits.handles {
                return Err(RuntimePresentationError::RetirementCapacity.into());
            }
            let mut retired_ids = std::collections::BTreeSet::new();
            let mut proof = proof.ok_or(RuntimePresentationError::InvalidState)?;
            for retired in &self.retirements {
                admission.validate_metadata(&retired.token)?;
                self.ledgers
                    .get(&retired.token.bank())
                    .ok_or(RuntimePresentationError::InvalidState)?
                    .validate_retirement(&retired.token)?;
                if !retired_ids.insert(retired.token.clone()) {
                    return Err(RuntimePresentationError::InvalidState.into());
                }
                proof.include_retirement(&retired.token);
            }
            admission.bind_presentation_custody(proof)?;
            let mut selected = false;
            for ledger in self.ledgers.values() {
                selected |= ledger.admit_bodies(admission, removal)?;
            }
            if let Some(removal) = removal.filter(|_| !selected) {
                admission.validate_option_preview(
                    None,
                    removal.result,
                    removal.binding,
                    RuntimeValueOwnershipRequirement::Owned,
                )?;
            }
            for retired in &self.retirements {
                retired.body.admit_retained(admission)?;
            }
            Ok(())
        })();
        result.inspect_err(|error: &AwbcRuntimeValueSnapshotError| {
            admission.retain_failure(error.clone())
        })
    }
}

impl<L: Clone> Clone for PresentationBanks<PresentationBody<AwbcRuntimeValueSnapshot>, L> {
    fn clone(&self) -> Self {
        Self {
            ledgers: self.ledgers.clone(),
            retirements: self.retirements.clone(),
        }
    }
}

impl<V, L> PresentationBanks<PresentationBody<V>, L> {
    pub(crate) fn visit_value_roots<E>(
        &self,
        visit: &mut impl FnMut(&V) -> Result<(), E>,
    ) -> Result<(), E>
    where
        L: AsRef<PresentationLedgerState<PresentationBody<V>>>,
    {
        for ledger in self.ledgers.values() {
            for body in ledger
                .as_ref()
                .leases
                .values()
                .filter_map(|lease| lease.body.as_ref())
            {
                visit(&body.value)?;
            }
        }
        for retired in &self.retirements {
            visit(&retired.body.value)?;
        }
        Ok(())
    }
}

impl PresentationBanks<PresentationBody<RuntimePayload>> {
    pub(crate) fn snapshot_admitted(
        &self,
    ) -> Result<
        PresentationBanks<PresentationBody<AwbcRuntimeValueSnapshot>>,
        AwbcRuntimeValueSnapshotError,
    > {
        let root = self
            .ledgers
            .get(&RuntimePresentationBankId::Root)
            .ok_or(RuntimePresentationError::InvalidState)?;
        Ok(PresentationBanks {
            ledgers: self
                .ledgers
                .iter()
                .map(|(bank, ledger)| Ok((*bank, ledger.snapshot_admitted()?)))
                .collect::<Result<_, AwbcRuntimeValueSnapshotError>>()?,
            retirements: self
                .retirements
                .iter()
                .map(|retired| {
                    Ok(PresentationRetirement {
                        token: retired.token.clone(),
                        body: retired.body.snapshot_admitted(&root.program)?,
                    })
                })
                .collect::<Result<_, AwbcRuntimeValueSnapshotError>>()?,
        })
    }
}

impl PresentationBanks<PresentationBody<AwbcRuntimeValueSnapshot>> {
    pub(crate) fn inert_state_admitted(&self) -> PresentationBanksSaveSnapshot {
        PresentationBanks {
            ledgers: self
                .ledgers
                .iter()
                .map(|(bank, ledger)| (*bank, ledger.state.clone()))
                .collect(),
            retirements: self.retirements.clone(),
        }
    }

    pub(crate) fn into_admitted_live<'a>(
        self,
        context: impl Into<crate::value::RuntimeValueRestoreContext<'a>>,
    ) -> Result<PresentationBanks<PresentationBody<RuntimePayload>>, AwbcRuntimeValueSnapshotError>
    {
        let context = context.into();
        Ok(PresentationBanks {
            ledgers: self
                .ledgers
                .into_iter()
                .map(|(bank, ledger)| Ok((bank, ledger.into_admitted_live(context)?)))
                .collect::<Result<_, AwbcRuntimeValueSnapshotError>>()?,
            retirements: self
                .retirements
                .into_iter()
                .map(|retired| {
                    Ok(PresentationRetirement {
                        token: retired.token,
                        body: retired.body.into_admitted_live(context)?,
                    })
                })
                .collect::<Result<_, AwbcRuntimeValueSnapshotError>>()?,
        })
    }
}

impl PresentationBanksSaveSnapshot {
    /// Attaches the selected original lease to inert storage only. Product must
    /// still admit the whole owning contour before constructing any live value.
    pub(crate) fn retain_program(
        self,
        program: &RuntimeProgramOwner,
        limits: PresentationLedgerLimits,
    ) -> PresentationBanks<PresentationBody<AwbcRuntimeValueSnapshot>> {
        PresentationBanks {
            ledgers: self
                .ledgers
                .into_iter()
                .map(|(bank, state)| (bank, state.retain_program(program.clone(), bank, limits)))
                .collect(),
            retirements: self.retirements,
        }
    }
}

#[cfg(test)]
mod tests;

mod transition;
