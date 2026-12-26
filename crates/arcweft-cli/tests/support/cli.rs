use std::ffi::OsStr;
use std::io;
use std::process::{Command, Output};

pub fn arcw_command() -> Command {
    Command::new(env!("CARGO_BIN_EXE_arcw"))
}

#[derive(Debug)]
pub struct CommandOutput {
    output: Output,
}

impl CommandOutput {
    pub fn run<I, S>(args: I) -> io::Result<Self>
    where
        I: IntoIterator<Item = S>,
        S: AsRef<OsStr>,
    {
        arcw_command()
            .args(args)
            .output()
            .map(|output| Self { output })
    }

    #[must_use]
    pub fn stdout(&self) -> &[u8] {
        &self.output.stdout
    }

    #[track_caller]
    pub fn assert_exit(&self, code: i32) {
        assert_eq!(self.output.status.code(), Some(code), "{:?}", self.output);
    }

    #[track_caller]
    pub fn assert_success(&self) {
        self.assert_exit(0);
    }

    #[track_caller]
    pub fn json(&self) -> serde_json::Value {
        serde_json::from_slice(self.stdout())
            .unwrap_or_else(|error| panic!("invalid command JSON: {error}\n{:?}", self.output))
    }
}
