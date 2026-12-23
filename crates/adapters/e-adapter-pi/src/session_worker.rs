use super::process::PiLaunchOptions;
use e_runtime::{side::SideSessionSeed, Binding, RuntimeError, RuntimeHandle};

pub struct PiFactory;
impl PiFactory {
    pub fn open_dispatch(
        binding: Binding,
        options: PiLaunchOptions,
    ) -> Result<RuntimeHandle, RuntimeError> {
        Self::open_dispatch_with_compaction(binding, options, None)
    }

    pub fn open_dispatch_with_compaction(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
    ) -> Result<RuntimeHandle, RuntimeError> {
        super::dispatch_worker::open(binding, options, compaction_path, None)
    }

    /// Open an isolated side candidate; its selection and adoption remain runner-owned.
    pub fn open_dispatch_seeded(
        binding: Binding,
        options: PiLaunchOptions,
        compaction_path: Option<std::path::PathBuf>,
        seed: SideSessionSeed,
    ) -> Result<RuntimeHandle, RuntimeError> {
        super::dispatch_worker::open(binding, options, compaction_path, Some(seed))
    }
}
