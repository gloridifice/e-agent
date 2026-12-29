use super::*;
use cpal::{
    FromSample, SampleFormat, SizedSample,
    traits::{DeviceTrait, HostTrait, StreamTrait},
};
use std::f32::consts::TAU;

pub(super) fn play(prefs: Preferences, event: Reminder, sender: Sender<Feedback>) {
    use std::sync::atomic::{AtomicBool, Ordering};
    static PLAYING: AtomicBool = AtomicBool::new(false);
    if prefs.volume == 0 || PLAYING.swap(true, Ordering::Relaxed) {
        return;
    }
    let errors = sender.clone();
    let message = tr("无法播放提示音", "Cannot play alert");
    let task = std::thread::Builder::new()
        .name("alert-audio".into())
        .spawn(move || {
            let result = output(prefs, event);
            PLAYING.store(false, Ordering::Relaxed);
            if let Err(error) = result {
                let _ = errors.try_send(Feedback::Error(format!("{message}: {error}")));
            }
        });
    if let Err(error) = task {
        PLAYING.store(false, Ordering::Relaxed);
        let _ = sender.try_send(Feedback::Error(format!("{message}: {error}")));
    }
}

fn output(prefs: Preferences, event: Reminder) -> anyhow::Result<()> {
    let device = cpal::default_host()
        .default_output_device()
        .ok_or_else(|| anyhow::anyhow!("No audio output device"))?;
    let config = device.default_output_config()?;
    let hz = match event {
        Reminder::Outcome(Outcome::Completed) => 880.,
        Reminder::Outcome(Outcome::Failed) => 330.,
        Reminder::Decision(Decision::Approval) => 660.,
        Reminder::Decision(Decision::Question) => 740.,
    };
    let hz = if prefs.soft { hz * 0.75 } else { hz };
    let level = f32::from(prefs.volume) / 100. * 0.25;
    let stream = match config.sample_format() {
        SampleFormat::F32 => stream::<f32>,
        SampleFormat::I16 => stream::<i16>,
        SampleFormat::I32 => stream::<i32>,
        SampleFormat::U16 => stream::<u16>,
        SampleFormat::F64 => stream::<f64>,
        other => anyhow::bail!("Unsupported audio format: {other}"),
    };
    stream(&device, &config.config(), hz, level)
}

fn stream<T: SizedSample + FromSample<f32>>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    hz: f32,
    level: f32,
) -> anyhow::Result<()> {
    let channels = usize::from(config.channels);
    let rate = config.sample_rate as f32;
    let mut index = 0usize;
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    let error = tx.clone();
    let stream = device.build_output_stream(
        config,
        move |buffer: &mut [T], _| {
            for frame in buffer.chunks_exact_mut(channels) {
                let t = index as f32 / rate;
                let sample = if t < 0.24 {
                    let envelope = (t * 100.).min(1.) * (1. - t / 0.24).powi(2);
                    level * envelope * (TAU * hz * t).sin()
                } else {
                    0.
                };
                frame.fill(T::from_sample(sample));
                index += 1;
                if index == (rate * 0.35) as usize {
                    let _ = tx.try_send(Ok(()));
                }
            }
        },
        move |e| {
            let _ = error.try_send(Err(e));
        },
        None,
    )?;
    stream.play()?;
    rx.recv_timeout(Duration::from_secs(3))??;
    Ok(())
}
