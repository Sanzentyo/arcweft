//! Source-first dialogue editing and translation export.

mod export;
mod stabilize;

use clap::{Args, Subcommand, ValueEnum};
use std::{path::PathBuf, process::ExitCode};

use super::project::{
    ProfileOptions, ProjectDiagnosticOutput, analyze_selection, resolve_source_selection,
};

#[derive(Debug, Args)]
pub(super) struct Source {
    /// One standalone source, or select a project with --profile.
    path: Option<PathBuf>,
    #[command(flatten)]
    profile: ProfileOptions,
    /// Print the structured report and diagnostics.
    #[arg(long)]
    json: bool,
}

#[derive(Clone, Copy, Debug, Default, ValueEnum)]
pub(super) enum Format {
    #[default]
    Json,
    Csv,
}

#[derive(Debug, Subcommand)]
pub(super) enum LocaleCommand {
    /// Preview explicit line IDs and resolved references. Use --write to apply.
    Stabilize {
        #[command(flatten)]
        source: Source,
        #[arg(long)]
        write: bool,
    },
    /// Export all accepted, stable dialogue lines with their translation keys.
    Export {
        #[command(flatten)]
        source: Source,
        /// Previous successful JSON export used to detect reassignment and changes.
        #[arg(long)]
        baseline: Option<PathBuf>,
        /// Defaults to JSON. CSV contains one row for each translation key.
        #[arg(long, value_enum, default_value_t)]
        format: Format,
        /// Save the verified export to a new file instead of stdout.
        #[arg(long)]
        out: Option<PathBuf>,
    },
}

pub(super) fn run(command: LocaleCommand) -> Result<(), ExitCode> {
    let source = match &command {
        LocaleCommand::Stabilize { source, .. } | LocaleCommand::Export { source, .. } => source,
    };
    let selection = resolve_source_selection(source.path.as_ref(), &source.profile)?;
    let output = ProjectDiagnosticOutput::for_json(source.json);
    let (analysis, _) = analyze_selection(&selection, output)?;
    match command {
        LocaleCommand::Stabilize { source, write } => {
            stabilize::run(&selection, &analysis, write, source.json)
        }
        LocaleCommand::Export {
            source,
            baseline,
            format,
            out,
        } => export::run(
            &analysis,
            baseline.as_deref(),
            out.as_deref(),
            format,
            source.json,
        ),
    }
}

fn failure(error: impl std::fmt::Display) -> ExitCode {
    eprintln!("error: {error}");
    ExitCode::FAILURE
}
