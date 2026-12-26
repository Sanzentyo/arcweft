//! Module, syntax and declaration identities have distinct issuers.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! Only the issuing database can create a generation or name a raw slot.
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::HirDatabaseId;
//! let _ = HirDatabaseId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::HirRevision;
//! let _ = HirRevision;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::LocalGeneration;
//! let _ = LocalGeneration;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::ItemId;
//! let _ = ItemId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::ScopeId;
//! let _ = ScopeId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::LocalId;
//! let _ = LocalId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::ExprId;
//! let _ = ExprId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::StmtId;
//! let _ = StmtId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::TypeId;
//! let _ = TypeId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::PatternId;
//! let _ = PatternId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::CaptureId;
//! let _ = CaptureId;
//! ```
//!
//! ```compile_fail
//! use arcweft_source::identity::SourceGeneration;
//! let _ = SourceGeneration;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::HirModuleId;
//!
//! fn rebuild(value: HirModuleId) -> HirModuleId {
//!     HirModuleId { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::HirSnapshotId;
//!
//! fn rebuild(value: HirSnapshotId) -> HirSnapshotId {
//!     HirSnapshotId { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::RawHirIdView;
//!
//! fn raw(value: RawHirIdView) {
//!     let _ = value.slot;
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::HirModuleId;
//! fn raw(module: HirModuleId) { let _ = module.slot(); }
//! ```
//!
//! Synthetic IDs preserve their typed owner and role.
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::RawHirId;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::SyntheticOwner;
//! fn raw(owner: SyntheticOwner) { let _ = owner.raw_for_fingerprint(); }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::SyntheticKey;
//! let _ = SyntheticKey::try_new;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::identity::SyntheticKey;
//!
//! fn rebuild(value: SyntheticKey) -> SyntheticKey {
//!     SyntheticKey { ..value }
//! }
//! ```
//!
//! The linking table controls both the external ID and the original bindings.
//!
//! ```compile_fail
//! use arcweft_lang_hir::symbol::ExternalDeclarationId;
//! let _ = ExternalDeclarationId(7);
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::symbol::ExternalDeclarationId;
//! fn raw(id: ExternalDeclarationId) { let _ = id.index(); }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::symbol::ExternalDeclarationSeed;
//!
//! fn rebuild(value: ExternalDeclarationSeed) -> ExternalDeclarationSeed {
//!     ExternalDeclarationSeed { ..value }
//! }
//! ```
//!
//! Invocations, selections and thread bodies retain checked child relationships.
//!
//! ```compile_fail
//! use arcweft_lang_hir::expr::HirCallInvocation;
//!
//! fn rebuild(value: HirCallInvocation) -> HirCallInvocation {
//!     HirCallInvocation { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::expr::HirSelectExpr;
//!
//! fn rebuild(value: HirSelectExpr) -> HirSelectExpr {
//!     HirSelectExpr { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::expr::HirThreadBody;
//!
//! fn rebuild(value: HirThreadBody) -> HirThreadBody {
//!     HirThreadBody { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_hir::expr::HirSelectExpr;
//! let _ = HirSelectExpr::new;
//! ```

use crate::{
    dialogue_application::HirDialogueMarkId,
    expr::{HirCallInvocation, HirSelectExpr, HirSelectedMember, HirThreadBody},
    identity::{
        CaptureId, ExprId, HirDatabaseId, HirModuleId, HirRevision, HirSnapshotId, ItemId,
        LocalGeneration, LocalId, PatternId, RawHirIdView, ScopeId, StmtId, SyntheticKey,
        SyntheticKeyFingerprintInput, SyntheticOwner, TypeId,
    },
    stmt::{HirTrigger, HirUnsafeAuditIdentity},
    symbol::ProofArtifactId,
};
use arcweft_id::UnsafeAuditId;
use arcweft_source::identity::{SourceGeneration, SourceSnapshotId};
use serde::{Serialize, de::DeserializeOwned};
use static_assertions::assert_not_impl_any;

// A changed payload type fails here regardless of which other types might be offered.
const _: fn(HirDialogueMarkId) -> HirTrigger = HirTrigger::Mark;
const _: fn(UnsafeAuditId) -> HirUnsafeAuditIdentity = HirUnsafeAuditIdentity::Accepted;
const _: fn(&HirSelectExpr) -> &HirSelectedMember = HirSelectExpr::member;

// Session-local handles and nodes cannot be reconstructed through Serde.
assert_not_impl_any!(HirDatabaseId: Serialize, DeserializeOwned);
assert_not_impl_any!(HirModuleId: Serialize, DeserializeOwned);
assert_not_impl_any!(HirRevision: Serialize, DeserializeOwned);
assert_not_impl_any!(HirSnapshotId: Serialize, DeserializeOwned);
assert_not_impl_any!(ItemId: Serialize, DeserializeOwned);
assert_not_impl_any!(ScopeId: Serialize, DeserializeOwned);
assert_not_impl_any!(LocalId: Serialize, DeserializeOwned);
assert_not_impl_any!(ExprId: Serialize, DeserializeOwned);
assert_not_impl_any!(StmtId: Serialize, DeserializeOwned);
assert_not_impl_any!(TypeId: Serialize, DeserializeOwned);
assert_not_impl_any!(PatternId: Serialize, DeserializeOwned);
assert_not_impl_any!(CaptureId: Serialize, DeserializeOwned);
assert_not_impl_any!(RawHirIdView: Serialize, DeserializeOwned);
assert_not_impl_any!(LocalGeneration: Serialize, DeserializeOwned);
assert_not_impl_any!(SourceGeneration: Serialize, DeserializeOwned);
assert_not_impl_any!(SourceSnapshotId: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntheticOwner: Serialize, DeserializeOwned);
assert_not_impl_any!(ProofArtifactId: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntheticKey: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntheticKeyFingerprintInput: Serialize, DeserializeOwned);
assert_not_impl_any!(HirCallInvocation: Serialize, DeserializeOwned);
assert_not_impl_any!(HirSelectExpr: Serialize, DeserializeOwned);
assert_not_impl_any!(HirThreadBody: Serialize, DeserializeOwned);
