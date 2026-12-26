//! Runtime values retain the identities and shapes checked at admission.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! Only the issuing execution or record can assign these identities.
//!
//! ```compile_fail
//! use arcweft_core::runtime_id::ExecutionInstanceId;
//! let _ = ExecutionInstanceId(std::num::NonZeroU64::MIN);
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::RuntimeRecordFieldId;
//! let _ = RuntimeRecordFieldId(std::num::NonZeroU32::MIN);
//! ```
//!
//! Raw fields and columns cannot bypass the admission checks.
//!
//! ```compile_fail
//! use arcweft_core::value::RuntimeNominalRecordFieldExpr;
//!
//! fn rebuild(value: RuntimeNominalRecordFieldExpr) -> RuntimeNominalRecordFieldExpr {
//!     RuntimeNominalRecordFieldExpr { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::RuntimeFieldValue;
//!
//! fn rebuild(value: RuntimeFieldValue) -> RuntimeFieldValue {
//!     RuntimeFieldValue { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::RecordSeqField;
//!
//! fn rebuild(value: RecordSeqField) -> RecordSeqField {
//!     RecordSeqField { ..value }
//! }
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::RuntimeRecordValue;
//! let _ = RuntimeRecordValue { fields: Vec::new() };
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::RecordSeq;
//! let _ = RecordSeq { len: 0, fields: Vec::new() };
//! ```
//!
//! ```compile_fail
//! use arcweft_core::value::TupleSeq;
//! let _ = TupleSeq { len: 0, columns: Vec::new() };
//! ```
//!
//! A caller cannot assign a nominal identity to an unchecked record.
//!
//! ```compile_fail
//! use arcweft_core::value::RuntimeNominalRecordValue;
//! let _ = RuntimeNominalRecordValue::new;
//! ```

use crate::plan::{RuntimeControlEffectContractSeedId, RuntimeFlowInvocation};
use crate::value::{RuntimeSeq, RuntimeSeqError};
use static_assertions::assert_not_impl_any;

// Columns enter through named sequences. Runtime field identities are assigned internally.
const _: fn(usize, Vec<(String, RuntimeSeq)>) -> Result<RuntimeSeq, RuntimeSeqError> =
    RuntimeSeq::record_columns;

assert_not_impl_any!(RuntimeFlowInvocation: Clone);
assert_not_impl_any!(RuntimeControlEffectContractSeedId: serde::Deserialize<'static>);
