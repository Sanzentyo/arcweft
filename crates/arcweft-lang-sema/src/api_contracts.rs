//! Consumers receive published semantic facts and source-backed declarations.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! A query needs a document. A source revision alone does not supply its contents.
//!
//! ```compile_fail
//! use arcweft_lang_hir::module::HirModule;
//! use arcweft_lang_sema::{
//!     final_analysis::FinalSemanticAnalysis,
//!     registration::RegisteredSemanticWorld,
//!     signature::{SignatureQuery, SignatureQueryControl},
//! };
//! use arcweft_source::identity::SourceSnapshotId;
//!
//! fn lookup<'a>(
//!     world: &'a RegisteredSemanticWorld,
//!     snapshot: &'a SourceSnapshotId,
//!     module: &'a HirModule,
//!     analysis: &'a FinalSemanticAnalysis,
//!     control: SignatureQueryControl<'a>,
//! ) {
//!     let _ = SignatureQuery::production(world, snapshot, module, analysis, 0, control);
//! }
//! ```
//!
//! Unpublished analysis and checked references stay within the checker.
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedMatchRef;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::FinalSemanticAnalysisDraft;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::PreparedMethodExpression;
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::callable::ResolvedCallable;
//! let _ = ResolvedCallable::try_new;
//! ```
//!
//! Checked statements, targets and their coordinates cannot be assembled by callers.
//!
//! ```compile_fail
//! use arcweft_lang_sema::semantic_coordinate::StableCheckedDialogueMarkCoordinate;
//!
//! fn rebuild(value: StableCheckedDialogueMarkCoordinate) -> StableCheckedDialogueMarkCoordinate {
//!     StableCheckedDialogueMarkCoordinate { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::checked_rich_text::CheckedDialogueMark;
//!
//! fn rebuild(value: CheckedDialogueMark) -> CheckedDialogueMark {
//!     CheckedDialogueMark { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedTrigger;
//!
//! fn rebuild(value: CheckedTrigger) -> CheckedTrigger {
//!     CheckedTrigger { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedSelectStatement;
//!
//! fn rebuild(value: CheckedSelectStatement) -> CheckedSelectStatement {
//!     CheckedSelectStatement { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedUnsafeAudit;
//!
//! fn rebuild(value: CheckedUnsafeAudit) -> CheckedUnsafeAudit {
//!     CheckedUnsafeAudit { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedIncludeFlowTarget;
//!
//! fn rebuild(value: CheckedIncludeFlowTarget) -> CheckedIncludeFlowTarget {
//!     CheckedIncludeFlowTarget { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedStatement;
//!
//! fn rebuild(value: CheckedStatement) -> CheckedStatement {
//!     CheckedStatement { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_sema::final_analysis::CheckedThread;
//!
//! fn rebuild(value: CheckedThread) -> CheckedThread {
//!     CheckedThread { ..value }
//! }
//! ```

use crate::{
    callable::TypeReceiverInstantiation, registration::CharacterInventoryDescriptorV1,
    types::TypeKind,
};
use arcweft_character::{
    manifest::registration::SourceBackedCharacterManifest,
    registration_catalog::{SourceBackedCharacterCatalog, SourceBackedCharacterCatalogError},
};
use arcweft_source::{SourceDocumentIdentity, identity::SourceSnapshotId};
use static_assertions::assert_not_impl_any;

const _: fn(
    SourceDocumentIdentity,
    Vec<SourceBackedCharacterManifest>,
) -> Result<SourceBackedCharacterCatalog, SourceBackedCharacterCatalogError> =
    SourceBackedCharacterCatalog::try_new;

assert_not_impl_any!(TypeKind: Into<TypeReceiverInstantiation>);
assert_not_impl_any!(SourceSnapshotId: Into<SourceDocumentIdentity>);
assert_not_impl_any!(CharacterInventoryDescriptorV1: serde::Serialize);
