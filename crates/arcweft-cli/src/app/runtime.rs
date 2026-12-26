pub mod bench;
pub mod cli;
pub mod entry;
pub mod executor;
pub mod expectations;
pub mod invocation;
pub mod options;
pub mod parse;
pub mod plan;
pub mod profile;
pub mod profile_cmd;
pub mod reports;
pub mod run;
pub mod script_bench;
pub mod script_test;
pub mod serve;
pub mod source;
pub mod steps;

/// A bounded observation is successful until the observed program itself fails.
/// Keep reporting (including profiling data) independent of process success.
pub(super) fn publish_run(
    report: &impl serde::Serialize,
    outcome: arcweft_core::engine::FlowRunOutcome,
    json: bool,
    plain: impl FnOnce(&str),
) -> Result<(), std::process::ExitCode> {
    let failed = outcome == arcweft_core::engine::FlowRunOutcome::Failed;
    if json {
        super::shared::print_json(report)?;
    } else {
        plain(if failed { "failed" } else { "ok" });
    }
    if failed {
        Err(std::process::ExitCode::FAILURE)
    } else {
        Ok(())
    }
}
