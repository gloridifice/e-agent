use crate::prompts::Registration;
use e_runtime::shared_session::LocalContinuity;

pub(super) struct LocalFrontend {
    pub(super) registration: Registration,
    pub(super) pid: Option<u32>,
    pub(super) continuity: Option<LocalContinuity>,
}
