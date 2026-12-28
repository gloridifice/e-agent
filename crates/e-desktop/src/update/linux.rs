mod files;
pub(super) mod worker;

use super::{
    Plan, Source, UpdateUi,
    guard::ImageGuard,
    manifest::{Manifest, Package},
    running_tag, trust,
};
use anyhow::{Context as _, Result, bail, ensure};
use files::Identity;
use std::{
    env,
    ffi::OsString,
    fs,
    os::unix::{fs::MetadataExt, net::UnixStream},
    path::{Path, PathBuf},
    sync::{Arc, mpsc},
};

pub(crate) use worker::verify_previous;

pub(crate) fn recovery_available() -> bool {
    super::configured() && matches!(Installation::running(), Ok(Installation::Image { .. }))
}

#[derive(Clone)]
pub(super) enum Installation {
    Image { path: PathBuf, original: Identity },
    Managed(Package),
}

impl Installation {
    fn running() -> Result<Self> {
        Self::detect(&env::current_exe()?.canonicalize()?)
    }

    fn detect(exe: &Path) -> Result<Self> {
        let marker = exe.with_file_name("install-kind");
        let kind = files::marker(&marker)?;
        if exe == Path::new("/usr/lib/e-desktop/e-desktop") {
            for path in [exe, &marker].into_iter().chain(exe.ancestors().skip(1)) {
                let meta = fs::symlink_metadata(path)?;
                ensure!(
                    meta.uid() == 0 && meta.mode() & 0o022 == 0,
                    "Unsafe system installation"
                );
            }
            return Ok(Self::Managed(match kind.as_slice() {
                b"deb\n" => Package::Deb,
                b"rpm\n" => Package::Rpm,
                _ => bail!("Unrecognized system installation"),
            }));
        }
        ensure!(
            kind == b"appimage\n" && env::var_os("APPIMAGE_EXTRACT_AND_RUN").is_none(),
            "Not an installed AppImage"
        );
        let root = PathBuf::from(env::var_os("APPDIR").context("Missing AppDir")?);
        files::mounted(&root, exe)?;
        let path = PathBuf::from(env::var_os("APPIMAGE").context("Missing outer AppImage")?);
        ensure!(
            path.is_absolute()
                && !path.starts_with(&root)
                && path.canonicalize()?.as_os_str() == path.as_os_str(),
            "Invalid outer AppImage path"
        );
        files::directory(path.parent().context("Missing AppImage directory")?)?;
        let original = Identity::read(&path, true)?;
        Ok(Self::Image { path, original })
    }

    pub(super) fn verify_baseline(&self, baseline: &Manifest) -> Result<()> {
        if let Self::Image { path, original } = self {
            files::directory(path.parent().unwrap())?;
            original.verify(path, baseline.asset(Package::AppImage).1, true)?;
        }
        Ok(())
    }

    pub(super) fn package(&self) -> Package {
        match self {
            Self::Image { .. } => Package::AppImage,
            Self::Managed(kind) => *kind,
        }
    }
}

#[derive(Clone)]
pub(super) struct ImageHandoff {
    guard: Arc<ImageGuard>,
    tx: mpsc::Sender<worker::Pending>,
}

impl Plan {
    pub(super) fn reserve_image(&self) -> Result<super::guard::Reservation> {
        let Installation::Image { path, original } = &self.installation else {
            bail!("Not an AppImage")
        };
        let parent = files::directory(path.parent().context("Missing AppImage directory")?)?;
        ensure!(
            Identity::read(path, true)? == *original,
            "AppImage identity changed"
        );
        self.handoff
            .as_ref()
            .context("Missing image guard")?
            .guard
            .reserve(parent)
    }
}

#[derive(Default)]
pub(crate) struct Launch {
    ui: UpdateUi,
    receipt: Option<UnixStream>,
    _image_guard: Option<Arc<ImageGuard>>,
    skip: bool,
    pending: Option<mpsc::Receiver<worker::Pending>>,
}

impl Launch {
    pub(crate) fn new(
        local: Option<PathBuf>,
        state: Option<PathBuf>,
        args: Vec<OsString>,
        restart: Option<OsString>,
    ) -> Result<Self> {
        ensure!(local.is_none(), "No Linux local feed");
        let (Some(trust), Some(state)) = (trust()?, state) else {
            ensure!(
                restart.is_none(),
                "An update restart requires a configured live build"
            );
            return Ok(Self::default());
        };
        let exe = env::current_exe()?.canonicalize()?;
        let installation = match Installation::detect(&exe) {
            Ok(installation) => installation,
            Err(_) if restart.is_none() => return Ok(Self::default()),
            Err(error) => return Err(error),
        };
        let image_guard = if let Installation::Image { path, original } = &installation {
            let image = files::regular(path)?;
            ensure!(original.matches(&image)?, "AppImage changed during launch");
            let guard = ImageGuard::shared(image)?;
            ensure!(
                Identity::read(path, true)? == *original,
                "AppImage changed during launch"
            );
            Some(Arc::new(guard))
        } else {
            None
        };
        let state_dir = e_runtime::local_ipc::Endpoint::new(state)?
            .state_dir()
            .to_owned();
        let (tx, pending) = mpsc::channel();
        let plan = Plan {
            tag: running_tag(trust.channel)?,
            trust,
            source: Source::Remote,
            install: exe
                .parent()
                .context("Missing Desktop directory")?
                .to_owned(),
            installation,
            state_dir,
            args,
            handoff: image_guard.clone().map(|guard| ImageHandoff { guard, tx }),
        };
        let (receipt, skip) = if let Some(tag) = restart {
            ensure!(tag == plan.tag.as_str(), "Unexpected replacement tag");
            let (socket, skip) = worker::verify_restart(&plan)?;
            (Some(socket), skip)
        } else {
            (None, false)
        };
        Ok(Self {
            ui: UpdateUi::new(plan, None),
            receipt,
            _image_guard: image_guard,
            skip,
            pending: Some(pending),
        })
    }

    pub(crate) fn take_ui(&mut self) -> (UpdateUi, Option<UnixStream>) {
        (std::mem::take(&mut self.ui), self.receipt.take())
    }

    pub(crate) fn skip_open_tabs(&self) -> bool {
        self.skip
    }

    pub(crate) fn finish(self) -> Result<()> {
        // Keep the original AppImage mount and IPC peer PID alive until GPUI exits.
        if let Some(pending) = self.pending.and_then(|rx| rx.try_recv().ok()) {
            pending.install()?;
        }
        Ok(())
    }
}
