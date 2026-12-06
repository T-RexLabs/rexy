#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub(super) enum Termination {
    Exited,
    Prerequisite,
    Cancelled,
    TimedOut,
    OutputLimit,
}

#[derive(Debug)]
pub(super) struct RunOutput {
    pub(super) termination: Termination,
    pub(super) exit_code: Option<i32>,
    pub(super) stdout: String,
    pub(super) stderr: String,
}

impl RunOutput {
    pub(super) fn is_success(&self) -> bool {
        self.termination == Termination::Exited && self.exit_code == Some(0)
    }

    pub(super) fn empty(termination: Termination) -> Self {
        Self {
            termination,
            exit_code: None,
            stdout: String::new(),
            stderr: String::new(),
        }
    }
}
