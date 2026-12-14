//! Desktop-only dictation. Audio stays in memory; no agent ever receives audio.
#[cfg(test)]
mod tests;
use anyhow::{Context, Result, bail, ensure};
use async_channel::Sender;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering::Relaxed},
        mpsc,
    },
    time::{Duration, Instant},
};
use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(default)]
pub struct Config {
    pub cloud: bool,
    pub model: String,
    pub endpoint: String,
    pub cloud_model: String,
    pub key_env: String,
    pub vocabulary: String,
    pub hold_space: bool,
    pub refine: bool,
}
impl Default for Config {
    fn default() -> Self {
        Self {
            cloud: false,
            model: String::new(),
            endpoint: "https://api.openai.com/v1/audio/transcriptions".into(),
            cloud_model: "whisper-1".into(),
            key_env: "OPENAI_API_KEY".into(),
            vocabulary: String::new(),
            hold_space: true,
            refine: false,
        }
    }
}

pub struct Model {
    pub id: &'static str,
    pub label: &'static str,
    size: u64,
    digest: &'static str,
}
pub const MODELS: &[Model] = &[
    Model {
        id: "tiny",
        label: "Whisper Tiny · 78 MB",
        size: 77691713,
        digest: "be07e048e1e599ad46341c8d2a135645097a538221678b7acdd1b1919c6e1b21",
    },
    Model {
        id: "base",
        label: "Whisper Base · 148 MB",
        size: 147951465,
        digest: "60ed5bc3dd14eea856493d334349b405782ddcaf0028d4b5df4088345fba2efe",
    },
    Model {
        id: "small",
        label: "Whisper Small · 488 MB",
        size: 487601967,
        digest: "1be3a9b2063867b937e64e2ec7483364a79917e157fa98c5d94b5c1fffea987b",
    },
];
impl Model {
    fn path(&self, dir: &Path) -> PathBuf {
        dir.join(format!("ggml-{}.bin", self.id))
    }
    pub fn installed(&self, dir: &Path) -> bool {
        self.path(dir)
            .metadata()
            .is_ok_and(|m| m.is_file() && m.len() == self.size)
    }
    pub fn remove(&self, dir: &Path) -> Result<()> {
        std::fs::remove_file(self.path(dir))?;
        Ok(())
    }
    pub fn download(&'static self, dir: PathBuf) -> Job {
        Job::start(move |worker| {
            std::fs::create_dir_all(&dir)?;
            let mut file = tempfile::NamedTempFile::new_in(&dir)?;
            let url = format!(
                "https://huggingface.co/ggerganov/whisper.cpp/resolve/main/ggml-{}.bin",
                self.id
            );
            let mut reader = ureq::Agent::config_builder()
                .timeout_global(Some(Duration::from_secs(1800)))
                .timeout_recv_body(Some(Duration::from_secs(60)))
                .build()
                .new_agent()
                .get(url)
                .call()?
                .into_body()
                .into_reader();
            let mut digest = Sha256::new();
            let mut bytes = 0;
            let mut buffer = vec![0; 65536];
            let mut progress = 0;
            loop {
                worker.check()?;
                let n = reader.read(&mut buffer)?;
                if n == 0 {
                    break;
                }
                bytes += n as u64;
                ensure!(bytes <= self.size, "Model exceeds expected size");
                file.write_all(&buffer[..n])?;
                digest.update(&buffer[..n]);
                let percent = 100 * bytes / self.size;
                if percent != progress {
                    progress = percent;
                    worker.emit(Event::Progress(percent));
                }
            }
            ensure!(
                bytes == self.size
                    && digest
                        .finalize()
                        .iter()
                        .map(|b| format!("{b:02x}"))
                        .collect::<String>()
                        == self.digest,
                "Model checksum mismatch"
            );
            file.as_file().sync_all()?;
            worker.check()?;
            file.persist(self.path(&dir))?;
            Ok(Event::Installed(self.id))
        })
    }
}

impl Config {
    pub fn ready(&self, dir: &Path) -> bool {
        if self.cloud {
            self.credentials().is_ok()
        } else {
            MODELS
                .iter()
                .any(|m| m.id == self.model && m.installed(dir))
        }
    }
    fn credentials(&self) -> Result<Option<String>> {
        let url = url::Url::parse(&self.endpoint)?;
        let local = matches!(url.host_str(), Some("localhost" | "127.0.0.1" | "[::1]"));
        ensure!(
            (url.scheme() == "https" || local && url.scheme() == "http")
                && url.username().is_empty()
                && url.password().is_none()
                && !self.cloud_model.trim().is_empty(),
            "Use HTTPS or a loopback URL and specify a model"
        );
        if self.key_env.is_empty() && local {
            return Ok(None);
        }
        ensure!(
            self.key_env
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_'),
            "Use an environment variable name, not a key"
        );
        let token = std::env::var(&self.key_env)
            .context("Set the API key environment variable and restart Desktop")?;
        ensure!(!token.trim().is_empty(), "Empty API key");
        Ok(Some(token))
    }
    fn cloud_text(&self, samples: &[f32]) -> Result<String> {
        let token = self.credentials()?;
        let boundary = format!(
            "e-{:x}",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)?
                .as_nanos()
        );
        let mut data = Vec::new();
        for (field, value) in [("model", &self.cloud_model), ("prompt", &self.vocabulary)] {
            if !value.is_empty() {
                write!(
                    data,
                    "--{boundary}\r\nContent-Disposition: form-data; name=\"{field}\"\r\n\r\n{value}\r\n"
                )?;
            }
        }
        write!(
            data,
            "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"voice.wav\"\r\nContent-Type: audio/wav\r\n\r\n"
        )?;
        let len = samples.len() as u32 * 2;
        data.extend_from_slice(b"RIFF");
        data.extend((36 + len).to_le_bytes());
        data.extend_from_slice(b"WAVEfmt \x10\0\0\0\x01\0\x01\0");
        data.extend(16000u32.to_le_bytes());
        data.extend(32000u32.to_le_bytes());
        data.extend_from_slice(b"\x02\0\x10\0data");
        data.extend(len.to_le_bytes());
        for x in samples {
            data.extend(((x * 32767.) as i16).to_le_bytes());
        }
        write!(data, "\r\n--{boundary}--\r\n")?;
        let agent = ureq::Agent::config_builder()
            .max_redirects(0)
            .timeout_global(Some(Duration::from_secs(60)))
            .build()
            .new_agent();
        let mut request = agent.post(&self.endpoint).header(
            "Content-Type",
            format!("multipart/form-data; boundary={boundary}"),
        );
        if let Some(key) = token {
            request = request.header("Authorization", format!("Bearer {key}"));
        }
        let body = request
            .send(&data[..])
            .map_err(|_| {
                anyhow::anyhow!("Transcription request failed. Check URL, model and credentials.")
            })?
            .into_body()
            .into_with_config()
            .limit(256 * 1024)
            .read_to_string()?;
        #[derive(Deserialize)]
        struct Response {
            text: String,
        }
        Ok(serde_json::from_str::<Response>(&body)?.text)
    }
}

pub enum Event {
    Level(f32),
    Partial(String),
    Final(String),
    Error(String),
    Progress(u64),
    Installed(&'static str),
    Transcribing,
}
#[derive(Default)]
struct Control {
    stop: AtomicBool,
    cancel: AtomicBool,
}
pub struct Job {
    pub events: async_channel::Receiver<Event>,
    control: Arc<Control>,
}
struct Worker {
    tx: Sender<Event>,
    control: Arc<Control>,
}
impl Worker {
    fn check(&self) -> Result<()> {
        ensure!(!self.control.cancel.load(Relaxed), "Cancelled");
        Ok(())
    }
    fn emit(&self, event: Event) {
        let _ = self.tx.try_send(event);
    }
}
impl Drop for Job {
    fn drop(&mut self) {
        self.control.cancel.store(true, Relaxed);
    }
}
impl Job {
    fn start(f: impl FnOnce(&Worker) -> Result<Event> + Send + 'static) -> Self {
        let (tx, events) = async_channel::unbounded();
        let control = Arc::new(Control::default());
        let worker = Worker {
            tx,
            control: control.clone(),
        };
        std::thread::spawn(move || {
            let result = f(&worker);
            worker.emit(result.unwrap_or_else(|e| Event::Error(e.to_string())));
        });
        Self { events, control }
    }
    pub fn stop(&self) {
        self.control.stop.store(true, Relaxed);
    }
    pub fn record(config: Config, dir: PathBuf) -> Self {
        Self::start(move |worker| record(worker, config, dir))
    }
}

fn capture<T: cpal::SizedSample + Copy>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    tx: mpsc::SyncSender<Vec<f32>>,
    lost: Arc<AtomicBool>,
) -> Result<cpal::Stream>
where
    f32: cpal::FromSample<T>,
{
    let channels = config.channels as usize;
    let failed = lost.clone();
    Ok(device.build_input_stream(
        config,
        move |input: &[T], _| {
            let audio = input
                .chunks_exact(channels)
                .map(|frame| {
                    frame
                        .iter()
                        .map(|x| cpal::Sample::to_sample::<f32>(*x))
                        .sum::<f32>()
                        / channels as f32
                })
                .collect();
            if tx.try_send(audio).is_err() {
                lost.store(true, Relaxed);
            }
        },
        move |_| failed.store(true, Relaxed),
        None,
    )?)
}

fn transcribe(ctx: &WhisperContext, samples: &[f32], words: &str) -> Result<String> {
    let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
    params.set_language(None);
    params.set_print_progress(false);
    params.set_print_realtime(false);
    params.set_print_timestamps(false);
    params.set_print_special(false);
    params.set_no_context(true);
    params.set_temperature_inc(0.);
    if !words.is_empty() {
        params.set_initial_prompt(words);
    }
    let mut state = ctx.create_state()?;
    state.full(params, samples)?;
    let mut text = String::new();
    for seg in state.as_iter() {
        text.push_str(&seg.to_str_lossy()?);
    }
    Ok(text)
}

fn record(worker: &Worker, config: Config, dir: PathBuf) -> Result<Event> {
    ensure!(config.ready(&dir), "Configure voice input first");
    ensure!(
        !config.vocabulary.contains('\0') && config.vocabulary.len() <= 4096,
        "Invalid voice vocabulary"
    );
    let device = cpal::default_host()
        .default_input_device()
        .context("No default microphone")?;
    let supported = device.default_input_config()?;
    let cfg = supported.config();
    let rate = cfg.sample_rate as usize;
    ensure!(rate > 0 && cfg.channels > 0, "Invalid microphone format");
    let (tx, rx) = mpsc::sync_channel(256);
    let lost = Arc::new(AtomicBool::new(false));
    let stream = match supported.sample_format() {
        cpal::SampleFormat::F32 => capture::<f32>(&device, &cfg, tx, lost.clone()),
        cpal::SampleFormat::I16 => capture::<i16>(&device, &cfg, tx, lost.clone()),
        cpal::SampleFormat::U16 => capture::<u16>(&device, &cfg, tx, lost.clone()),
        cpal::SampleFormat::I32 => capture::<i32>(&device, &cfg, tx, lost.clone()),
        _ => bail!("Unsupported microphone format"),
    }?;
    worker.check()?;
    stream.play()?;
    let (preview_tx, preview_rx) = mpsc::sync_channel::<Vec<f32>>(0);
    let local = if config.cloud {
        None
    } else {
        let model = MODELS
            .iter()
            .find(|m| m.id == config.model)
            .context("Unknown speech model")?;
        let tx = worker.tx.clone();
        let words = config.vocabulary.clone();
        let control = worker.control.clone();
        Some(std::thread::spawn(move || -> Result<WhisperContext> {
            whisper_rs::install_logging_hooks();
            let ctx = WhisperContext::new_with_params(
                model.path(&dir),
                WhisperContextParameters::default(),
            )?;
            while let Ok(samples) = preview_rx.recv() {
                if control.cancel.load(Relaxed) || control.stop.load(Relaxed) {
                    break;
                }
                let text = transcribe(&ctx, &samples, &words)?;
                if !control.stop.load(Relaxed) {
                    let _ = tx.try_send(Event::Partial(text));
                }
            }
            Ok(ctx)
        }))
    };
    let mut audio = Vec::new();
    let mut remaining = rate;
    let mut weighted = 0.;
    let mut meter = Instant::now();
    let mut preview = Instant::now();
    let mut peak = 0f32;
    let mut voiced = false;
    while !worker.control.stop.load(Relaxed) && audio.len() < 16000 * 120 {
        worker.check()?;
        ensure!(!lost.load(Relaxed), "Microphone disconnected or audio lost");
        let chunk = rx
            .recv_timeout(Duration::from_secs(2))
            .context("Microphone stopped responding")?;
        for sample in chunk {
            peak = peak.max(sample.abs());
            // Average each 16 kHz interval, including fractional input frames at 44.1 kHz.
            let mut width = 16000;
            while width != 0 {
                let part = remaining.min(width);
                weighted += sample * part as f32;
                width -= part;
                remaining -= part;
                if remaining == 0 {
                    audio.push(weighted / rate as f32);
                    weighted = 0.;
                    remaining = rate;
                }
            }
        }
        if meter.elapsed() >= Duration::from_millis(70) {
            voiced |= peak > 0.006;
            worker.emit(Event::Level((peak * 4.).min(1.)));
            peak = 0.;
            meter = Instant::now();
        }
        if local.is_some() && voiced && preview.elapsed() >= Duration::from_secs(2) {
            let _ = preview_tx.try_send(audio[audio.len().saturating_sub(16000 * 12)..].to_vec());
            preview = Instant::now();
        }
    }
    worker.control.stop.store(true, Relaxed);
    drop(stream);
    drop(preview_tx);
    worker.check()?;
    ensure!(voiced && audio.len() >= 3200, "No speech detected");
    worker.emit(Event::Transcribing);
    let text = if let Some(local) = local {
        let ctx = local
            .join()
            .map_err(|_| anyhow::anyhow!("Local transcription failed"))??;
        worker.check()?;
        transcribe(&ctx, &audio, &config.vocabulary)?
    } else {
        config.cloud_text(&audio)?
    };
    let text = text.trim();
    ensure!(!text.is_empty(), "No speech detected");
    Ok(Event::Final(text.into()))
}
