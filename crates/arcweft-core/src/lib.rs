mod action;
pub mod aot;
pub mod audio;
pub mod awbc;
mod canonical_varint;
pub mod character_nominal;
pub mod effect;
pub mod effect_row;
pub mod engine;
pub mod entry;
pub mod executor;
pub mod line_task;
pub mod math;
pub mod observation;
mod ordered_rows;
pub mod pattern;
pub mod plan;
pub mod presentation;
pub mod program_invocation;
pub mod program_types;
pub mod pure;
pub mod root;
pub mod runtime_id;
pub mod scope;
pub mod step;
pub mod stream;
pub mod task;
pub mod time;
pub mod value;

#[cfg(test)]
mod tests;

#[cfg(any(test, doctest))]
mod api_contracts;
