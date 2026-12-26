//! Filesystem-backed incremental cache adapter.
//!
//! This module stores immutable content-addressed objects and immutable
//! key-addressed records. It does not execute compiler queries.

pub mod external_payload;
pub mod inspect;
pub mod lock;
pub mod mirror;
pub mod persistent_query;
pub mod record;
pub mod release;
pub mod store;
