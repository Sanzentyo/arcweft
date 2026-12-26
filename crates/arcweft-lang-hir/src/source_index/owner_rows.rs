//! Borrow the rows of one source owner without copying the frozen index.

use std::collections::BTreeMap;

use super::{
    HirDeclarationSourceRole, HirExprSourceRole, HirItemSourceRole, HirLocalSourceRole,
    HirPatternSourceRole, HirScopeSourceRole, HirSourceIndex, HirSourceQuery, HirSourceRequirement,
    HirSourceSite, HirStmtSourceRole, HirThreadBodySourceRole, HirTypeSourceRole,
};
use crate::expr::HirThreadBodyOwner;
use crate::identity::{ItemId, SyntheticOwner};

impl HirSourceQuery {
    // Derived Ord groups each query family by owner, then by role. Whole is
    // the first role even when the slot stores it instead of the index.
    fn first(owner: SyntheticOwner) -> Option<Self> {
        Some(match owner {
            SyntheticOwner::Item(owner) => Self::Item {
                owner,
                role: HirItemSourceRole::Declaration(HirDeclarationSourceRole::Whole),
            },
            SyntheticOwner::Expr(owner) => Self::Expr {
                owner,
                role: HirExprSourceRole::Whole,
            },
            SyntheticOwner::Pattern(owner) => Self::Pattern {
                owner,
                role: HirPatternSourceRole::Whole,
            },
            SyntheticOwner::Type(owner) => Self::Type {
                owner,
                role: HirTypeSourceRole::Whole,
            },
            SyntheticOwner::Stmt(owner) => Self::Stmt {
                owner,
                role: HirStmtSourceRole::Whole,
            },
            SyntheticOwner::Scope(owner) => Self::Scope {
                owner,
                role: HirScopeSourceRole::Whole,
            },
            SyntheticOwner::Local(owner) => Self::Local {
                owner,
                role: HirLocalSourceRole::Whole,
            },
            SyntheticOwner::Capture(_) => return None,
        })
    }

    fn first_body(owner: HirThreadBodyOwner) -> Self {
        Self::ThreadBody {
            owner,
            role: HirThreadBodySourceRole::Whole,
        }
    }

    fn rows<T>(self, table: &BTreeMap<Self, T>) -> impl Iterator<Item = (&Self, &T)> {
        let owner = self.owner();
        let family = std::mem::discriminant(&self);
        table.range(self..).take_while(move |(query, _)| {
            std::mem::discriminant(*query) == family && query.owner() == owner
        })
    }
}

impl HirSourceIndex {
    // A Flow, Thread expression or nested scope also owns an independent
    // ThreadBody family. Its rows never count as declaration or expression roles.
    pub(super) fn requirements_for(
        &self,
        owner: SyntheticOwner,
    ) -> impl Iterator<Item = (&HirSourceQuery, &HirSourceRequirement)> {
        HirSourceQuery::first(owner)
            .into_iter()
            .flat_map(|first| first.rows(&self.requirements))
    }

    pub(super) fn components_for(
        &self,
        owner: SyntheticOwner,
    ) -> impl Iterator<Item = (&HirSourceQuery, &HirSourceSite)> {
        HirSourceQuery::first(owner)
            .into_iter()
            .flat_map(|first| first.rows(&self.components))
    }

    pub(super) fn has_rows(&self, owner: SyntheticOwner) -> bool {
        self.requirements_for(owner).next().is_some() || self.components_for(owner).next().is_some()
    }

    pub(super) fn has_typed_owner(&self, owner: SyntheticOwner) -> bool {
        if self.syntax_owners.contains_key(&owner) || self.has_rows(owner) {
            return true;
        }
        let body = match owner {
            SyntheticOwner::Item(id) => HirThreadBodyOwner::Flow(id),
            SyntheticOwner::Expr(id) => HirThreadBodyOwner::ThreadExpression(id),
            SyntheticOwner::Scope(id) => HirThreadBodyOwner::NestedScope(id),
            SyntheticOwner::Local(_)
            | SyntheticOwner::Pattern(_)
            | SyntheticOwner::Type(_)
            | SyntheticOwner::Stmt(_)
            | SyntheticOwner::Capture(_) => return false,
        };
        !self.body_row_counts_match(body, 0)
    }

    pub(super) fn body_row_counts_match(&self, owner: HirThreadBodyOwner, count: usize) -> bool {
        HirSourceQuery::first_body(owner)
            .rows(&self.requirements)
            .count()
            == count
            && HirSourceQuery::first_body(owner)
                .rows(&self.components)
                .count()
                == count
    }

    pub(super) fn item_manifest_matches<'expected>(
        &'expected self,
        owner: ItemId,
        include: fn(&HirItemSourceRole) -> bool,
        requirements: impl IntoIterator<
            Item = (&'expected HirSourceQuery, &'expected HirSourceRequirement),
        >,
        components: impl IntoIterator<Item = (&'expected HirSourceQuery, &'expected HirSourceSite)>,
    ) -> bool {
        let owner = SyntheticOwner::Item(owner);
        let covers = |query: &HirSourceQuery| matches!(query, HirSourceQuery::Item { role, .. } if include(role));
        self.requirements_for(owner)
            .filter(|(query, _)| covers(query))
            .eq(requirements)
            && self
                .components_for(owner)
                .filter(|(query, _)| covers(query))
                .eq(components)
    }

    pub(super) fn matches_manifest<R: Ord>(
        &self,
        owner: SyntheticOwner,
        role: fn(&HirSourceQuery) -> Option<&R>,
        requirements: &BTreeMap<R, HirSourceRequirement>,
        components: &BTreeMap<R, HirSourceSite>,
    ) -> bool {
        self.requirements_for(owner)
            .map(|(query, value)| (role(query), value))
            .eq(requirements.iter().map(|(key, value)| (Some(key), value)))
            && self
                .components_for(owner)
                .map(|(query, value)| (role(query), value))
                .eq(components.iter().map(|(key, value)| (Some(key), value)))
            && components.keys().all(|key| requirements.contains_key(key))
            && requirements.iter().all(|(key, requirement)| {
                *requirement != HirSourceRequirement::Required || components.contains_key(key)
            })
    }
}
