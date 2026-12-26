//! Syntax attachments preserve their origin and node kind.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! Only the parser can construct a diagnostic with revision-bound recovery information.
//!
//! ```compile_fail
//! use arcweft_lang_syntax::incremental::SyntaxDiagnostic;
//! fn rebuild(value: SyntaxDiagnostic) -> SyntaxDiagnostic {
//!     SyntaxDiagnostic { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_syntax::parser::FragmentDiagnostic;
//! fn rebuild(value: FragmentDiagnostic) -> FragmentDiagnostic {
//!     FragmentDiagnostic { ..value }
//! }
//! ```
//!
//! A syntax node cannot be forged by assigning a slot or reinterpreting a handle.
//!
//! ```compile_fail
//! use arcweft_lang_syntax::attachment::{SyntaxLineageId, SyntaxNodeId};
//! use std::num::NonZeroU64;
//! fn forge(lineage: SyntaxLineageId, slot: NonZeroU64) -> SyntaxNodeId {
//!     SyntaxNodeId { lineage, slot }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_syntax::attachment::{AstNode, SourceFileKind, SyntaxNodeHandle};
//! fn forge(handle: SyntaxNodeHandle) {
//!     let _ = AstNode::<SourceFileKind>::new(handle);
//! }
//! ```
//!
//! A flow declaration cannot be reassembled outside the attachment pass.
//!
//! ```compile_fail
//! use arcweft_lang_syntax::attachment::AttachedFlowDeclaration;
//!
//! fn rebuild(value: AttachedFlowDeclaration) -> AttachedFlowDeclaration {
//!     AttachedFlowDeclaration { ..value }
//! }
//! ```
//!
//! Neither bound nor unbound expression fragments are complete source files.
//!
//! ```compile_fail
//! use arcweft_lang_syntax::{incremental::ParsedSource, parser::{ExpressionFragment, UnboundFragment}};
//! fn as_file(fragment: &UnboundFragment<ExpressionFragment>) -> &ParsedSource { fragment }
//! ```
//!
//! ```compile_fail
//! use arcweft_lang_syntax::{incremental::ParsedSource, parser::{AttachedFragment, ExpressionFragment}};
//! fn as_file(fragment: &AttachedFragment<ExpressionFragment>) -> &ParsedSource { fragment }
//! ```

use crate::attachment::{SyntaxDatabaseId, SyntaxLineageId, SyntaxNodeId, SyntaxSnapshotId};
use serde::{Serialize, de::DeserializeOwned};
use static_assertions::assert_not_impl_any;

assert_not_impl_any!(SyntaxDatabaseId: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntaxLineageId: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntaxSnapshotId: Serialize, DeserializeOwned);
assert_not_impl_any!(SyntaxNodeId: Serialize, DeserializeOwned);

assert_not_impl_any!(crate::incremental::SyntaxDiagnostic: From<crate::parser::FragmentDiagnostic>, DeserializeOwned);
