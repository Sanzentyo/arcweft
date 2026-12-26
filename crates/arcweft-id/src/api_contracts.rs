//! Public IDs must pass the validation for their specific role.
//!
//! Each example is compiled as a separate downstream crate.
//!
//! An arbitrary public ID or text key cannot serve as a dialogue identity.
//!
//! ```compile_fail
//! use arcweft_id::{PublicId, dialogue::DialogueLineId};
//! fn forge(id: PublicId) -> DialogueLineId { DialogueLineId(id) }
//! ```
//!
//! ```compile_fail
//! use arcweft_id::{TextKey, dialogue::DialogueTextKey};
//! fn forge(key: TextKey) -> DialogueTextKey { DialogueTextKey(key) }
//! ```
//!
//! A presentation handle cannot be constructed or altered through its backing string.
//!
//! ```compile_fail
//! use arcweft_id::presentation::PresentationHandleId;
//! let _ = PresentationHandleId(String::from("bad handle"));
//! ```
//!
//! ```compile_fail
//! use arcweft_id::presentation::PresentationHandleId;
//! fn change(handle: &mut PresentationHandleId) { handle.0.clear(); }
//! ```

use crate::dialogue::{DialogueLineId, DialogueTextKey};
use serde::{Serialize, de::DeserializeOwned};
use static_assertions::assert_not_impl_any;

assert_not_impl_any!(DialogueLineId: Serialize, DeserializeOwned);
assert_not_impl_any!(DialogueTextKey: Serialize, DeserializeOwned);
