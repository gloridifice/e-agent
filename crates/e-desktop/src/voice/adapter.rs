use super::{engine::Engine, *};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "SavedAdapter", into = "SavedAdapter")]
pub enum Adapter {
    #[cfg(target_os = "macos")]
    #[default]
    MacOs,
    #[cfg_attr(not(target_os = "macos"), default)]
    Whisper,
    SenseVoice,
    Cloud,
}

// An explicit pair of false flags in older preferences means Whisper, not first use.
#[derive(Serialize, Deserialize)]
struct SavedAdapter {
    cloud: Option<bool>,
    sensevoice: Option<bool>,
    #[cfg(target_os = "macos")]
    #[serde(default)]
    macos: bool,
}

impl From<SavedAdapter> for Adapter {
    fn from(saved: SavedAdapter) -> Self {
        #[cfg(target_os = "macos")]
        if saved.macos {
            return Self::MacOs;
        }
        match (saved.cloud, saved.sensevoice) {
            (Some(true), _) => Self::Cloud,
            (_, Some(true)) => Self::SenseVoice,
            (None, None) => Self::default(),
            _ => Self::Whisper,
        }
    }
}

impl From<Adapter> for SavedAdapter {
    fn from(adapter: Adapter) -> Self {
        Self {
            cloud: Some(adapter == Adapter::Cloud),
            sensevoice: Some(adapter == Adapter::SenseVoice),
            #[cfg(target_os = "macos")]
            macos: adapter == Adapter::MacOs,
        }
    }
}

pub(super) enum Recognizer {
    Local {
        preview: mpsc::SyncSender<Vec<f32>>,
        last: Instant,
        engine: std::thread::JoinHandle<Result<Engine>>,
    },
    Cloud(Config),
    #[cfg(target_os = "macos")]
    MacOs(macos::Speech),
}

impl Recognizer {
    pub(super) fn start(worker: &Worker, config: Config, dir: PathBuf) -> Result<Self> {
        match config.adapter {
            Adapter::Cloud => return Ok(Self::Cloud(config)),
            #[cfg(target_os = "macos")]
            Adapter::MacOs => return macos::Speech::new(&config).map(Self::MacOs),
            Adapter::Whisper | Adapter::SenseVoice => (),
        }
        let model = config.local_model().context("Missing local speech model")?;
        let (preview, rx) = mpsc::sync_channel::<Vec<f32>>(0);
        let tx = worker.tx.clone();
        let control = worker.control.clone();
        let engine = std::thread::spawn(move || {
            let mut ctx = Engine::start(&dir, model, &config.vocabulary, control.clone())?;
            while let Ok(samples) = rx.recv() {
                if control.cancel.load(Relaxed) || control.stop.load(Relaxed) {
                    break;
                }
                let text = ctx.transcribe(&samples)?;
                if !control.stop.load(Relaxed) {
                    let _ = tx.try_send(Event::Partial(text));
                }
            }
            Ok(ctx)
        });
        Ok(Self::Local {
            preview,
            last: Instant::now(),
            engine,
        })
    }

    pub(super) fn update(&mut self, _worker: &Worker, audio: &[f32], voiced: bool) -> Result<()> {
        match self {
            Self::Local { preview, last, .. }
                if voiced && last.elapsed() >= Duration::from_secs(2) =>
            {
                let _ = preview.try_send(audio[audio.len().saturating_sub(16000 * 12)..].to_vec());
                *last = Instant::now();
            }
            #[cfg(target_os = "macos")]
            Self::MacOs(speech) => speech.update(_worker, audio, false)?,
            _ => (),
        }
        Ok(())
    }

    pub(super) fn finish(self, worker: &Worker, audio: &[f32]) -> Result<String> {
        match self {
            Self::Cloud(config) => config.cloud_text(audio),
            Self::Local {
                preview, engine, ..
            } => {
                drop(preview);
                let mut ctx = engine
                    .join()
                    .map_err(|_| anyhow::anyhow!("Local transcription failed"))??;
                worker.check()?;
                ctx.transcribe(audio)
            }
            #[cfg(target_os = "macos")]
            Self::MacOs(speech) => speech.finish(worker, audio),
        }
    }
}
