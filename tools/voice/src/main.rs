//! One process per recording. Model path is the only argument; audio never touches disk.
use anyhow::{Context, Result, ensure};
use std::io::{BufReader, Read, Write};

fn frame(input: &mut impl Read, max: usize) -> Result<Vec<u8>> {
    let mut len = [0; 4];
    input.read_exact(&mut len)?;
    let n = u32::from_le_bytes(len) as usize;
    ensure!(n <= max, "Invalid frame size");
    let mut bytes = vec![0; n];
    input.read_exact(&mut bytes)?;
    Ok(bytes)
}

fn main() -> Result<()> {
    let path = std::env::args().nth(1).context("Missing model")?;
    let mut input = BufReader::new(std::io::stdin().lock());
    let words = String::from_utf8(frame(&mut input, 4096)?)?;
    let mut decode = engine(path, words)?;
    let mut out = std::io::stdout().lock();
    loop {
        let bytes = frame(&mut input, 16000 * 121 * 4)?;
        if bytes.is_empty() {
            break;
        }
        ensure!(bytes.len().is_multiple_of(4), "Incomplete PCM");
        let audio: Vec<_> = bytes
            .as_chunks::<4>()
            .0
            .iter()
            .map(|b| f32::from_le_bytes(*b))
            .collect();
        let text = decode(&audio)?;
        writeln!(out, "{}", serde_json::to_string(&text)?)?;
        out.flush()?;
    }
    Ok(())
}

#[cfg(feature = "whisper")]
fn engine(path: String, words: String) -> Result<impl FnMut(&[f32]) -> Result<String>> {
    use whisper_rs::{FullParams, SamplingStrategy, WhisperContext, WhisperContextParameters};
    let ctx = WhisperContext::new_with_params(path, WhisperContextParameters::default())?;
    Ok(move |samples: &[f32]| {
        let mut params = FullParams::new(SamplingStrategy::Greedy { best_of: 1 });
        params.set_language(None);
        params.set_print_progress(false);
        params.set_print_realtime(false);
        params.set_print_timestamps(false);
        params.set_print_special(false);
        params.set_no_context(true);
        params.set_temperature_inc(0.);
        if !words.is_empty() {
            params.set_initial_prompt(&words);
        }
        let mut state = ctx.create_state()?;
        state.full(params, samples)?;
        let mut text = String::new();
        for seg in state.as_iter() {
            text.push_str(&seg.to_str_lossy()?);
        }
        Ok(text)
    })
}

#[cfg(feature = "sensevoice")]
fn engine(path: String, _words: String) -> Result<impl FnMut(&[f32]) -> Result<String>> {
    use sherpa_onnx::{OfflineRecognizer, OfflineRecognizerConfig, OfflineSenseVoiceModelConfig};
    let mut config = OfflineRecognizerConfig::default();
    config.model_config.tokens = Some(
        std::path::Path::new(&path)
            .with_file_name("tokens.txt")
            .to_string_lossy()
            .into(),
    );
    config.model_config.sense_voice = OfflineSenseVoiceModelConfig {
        model: Some(path),
        language: Some("auto".into()),
        use_itn: true,
    };
    config.model_config.num_threads =
        std::thread::available_parallelism().map_or(2, |v| v.get().min(4) as i32);
    let engine = OfflineRecognizer::create(&config).context("Cannot load SenseVoice")?;
    Ok(move |samples: &[f32]| {
        let stream = engine.create_stream();
        stream.accept_waveform(16000, samples);
        engine.decode(&stream);
        Ok(stream.get_result().context("No result")?.text)
    })
}
