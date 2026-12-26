//! Only a checked site can admit triggers and assertion failures.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! The raw constructors cannot be called by a downstream crate.
//!
//! ```compile_fail
//! use arcweft_runtime_plan::assertion_identity::RuntimeAssertionFault;
//! let _ = RuntimeAssertionFault::new;
//! ```
//!
//! ```compile_fail
//! use arcweft_runtime_plan::semantic_facts::RuntimeTriggerAdmission;
//! let _ = RuntimeTriggerAdmission::new;
//! ```

use crate::assertion_identity::{
    AssertionConditionIndex, AssertionPresentation, RuntimeAssertionFault,
    RuntimeAssertionFaultIdentity, RuntimeAssertionInventory, RuntimeAssertionMode,
    RuntimeAssertionSite,
};
use serde::{Serialize, de::DeserializeOwned};
use static_assertions::assert_not_impl_any;

assert_not_impl_any!(RuntimeAssertionMode: Serialize, DeserializeOwned);
assert_not_impl_any!(AssertionConditionIndex: Serialize, DeserializeOwned);
assert_not_impl_any!(AssertionPresentation: Serialize, DeserializeOwned);
assert_not_impl_any!(RuntimeAssertionSite: Serialize, DeserializeOwned);
assert_not_impl_any!(RuntimeAssertionInventory: Serialize, DeserializeOwned);
assert_not_impl_any!(RuntimeAssertionFaultIdentity: Serialize, DeserializeOwned);
assert_not_impl_any!(RuntimeAssertionFault: Serialize, DeserializeOwned);
