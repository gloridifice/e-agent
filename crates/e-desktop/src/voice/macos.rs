use super::*;
use crate::i18n::tr;
use block2::RcBlock;
use objc2::{
    AnyThread, class, msg_send,
    rc::{Retained, autoreleasepool},
    runtime::Bool,
};
use objc2_avf_audio::{AVAudioFormat, AVAudioPCMBuffer};
use objc2_foundation::{NSArray, NSBundle, NSError, NSString, ns_string};
use objc2_speech::{
    SFSpeechAudioBufferRecognitionRequest, SFSpeechRecognitionResult, SFSpeechRecognitionTask,
    SFSpeechRecognitionTaskHint, SFSpeechRecognizer, SFSpeechRecognizerAuthorizationStatus,
};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

pub(super) fn authorize(worker: &Worker, adapter: Adapter) -> Result<bool> {
    let active = || !worker.control.cancel.load(Relaxed) && !worker.control.stop.load(Relaxed);
    let speech = adapter == Adapter::MacOs;
    autoreleasepool(|_| -> Result<()> {
        // macOS may terminate a process that requests access without a usage description.
        let bundle = NSBundle::mainBundle();
        let described = |key| {
            bundle
                .objectForInfoDictionaryKey(key)
                .and_then(|v| v.downcast::<NSString>().ok())
                .is_some_and(|s| !s.to_string().trim().is_empty())
        };
        ensure!(
            bundle.bundlePath().to_string().ends_with(".app")
                && described(ns_string!("NSMicrophoneUsageDescription"))
                && (!speech || described(ns_string!("NSSpeechRecognitionUsageDescription"))),
            tr(
                "请从安装的应用程序包启动桌面端以使用听写。",
                "Launch the installed Desktop app bundle to use dictation."
            )
        );
        Ok(())
    })?;
    for recognition in [false, true] {
        if !active() || (recognition && !speech) {
            break;
        }
        let (tx, rx) = mpsc::channel();
        // Both frameworks copy the completion block, which owns only the reply sender.
        autoreleasepool(|_| unsafe {
            if recognition {
                SFSpeechRecognizer::requestAuthorization(&RcBlock::new(move |status| {
                    let _ = tx.send(status == SFSpeechRecognizerAuthorizationStatus::Authorized);
                }));
            } else {
                let reply = RcBlock::new(move |granted: Bool| {
                    let _ = tx.send(granted.as_bool());
                });
                let _: () = msg_send![class!(AVCaptureDevice),
                    requestAccessForMediaType: AVMediaTypeAudio,
                    completionHandler: &*reply
                ];
            }
        });
        let start = Instant::now();
        while active() {
            match rx.recv_timeout(METER_INTERVAL) {
                Ok(true) => break,
                Ok(false) if recognition => bail!(tr(
                    "请在系统设置 → 隐私与安全性 → 语音识别中允许桌面端访问。",
                    "Allow Desktop in System Settings → Privacy & Security → Speech Recognition."
                )),
                Ok(false) => bail!(tr(
                    "请在系统设置 → 隐私与安全性 → 麦克风中允许桌面端访问。",
                    "Allow Desktop in System Settings → Privacy & Security → Microphone."
                )),
                Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() < RECORD_LIMIT => (),
                Err(_) => bail!(tr(
                    "听写授权请求未完成。",
                    "Dictation permission request did not complete."
                )),
            }
        }
    }
    Ok(active())
}

// End each request below Apple's one-minute limit. Capture continues into the
// recording buffer while the previous request drains its final callbacks.
const SEGMENT_SAMPLES: usize = 50 * 16000;
const FINAL_TIMEOUT: Duration = Duration::from_secs(10);

pub(super) struct Speech {
    recognizer: Retained<SFSpeechRecognizer>,
    format: Retained<AVAudioFormat>,
    words: Retained<NSArray<NSString>>,
    on_device: bool,
    segment: Option<Segment>,
    sent: usize,
    transcript: Transcript,
}

#[derive(Default)]
struct Transcript {
    text: String,
    committed: usize,
}

impl Transcript {
    fn revise(&mut self, text: &str, is_final: bool) {
        let text = text.trim();
        if !text.is_empty() {
            self.text.truncate(self.committed);
            if self.text.ends_with(|c: char| c.is_ascii())
                && text.starts_with(|c: char| c.is_ascii_alphanumeric())
            {
                self.text.push(' ');
            }
            self.text.push_str(text);
        }
        if is_final {
            // A blank final must not erase the last usable hypothesis.
            self.committed = self.text.len();
        }
    }
}

struct Segment {
    request: Retained<SFSpeechAudioBufferRecognitionRequest>,
    task: Retained<SFSpeechRecognitionTask>,
    replies: mpsc::Receiver<Result<(String, bool)>>,
    limit: usize,
    ending: Option<Instant>,
}

impl Drop for Segment {
    fn drop(&mut self) {
        unsafe { self.task.cancel() };
    }
}

impl Speech {
    pub(super) fn new(config: &Config) -> Result<Self> {
        autoreleasepool(|_| unsafe {
            let recognizer = SFSpeechRecognizer::init(SFSpeechRecognizer::alloc()).context(tr(
                "macOS 不支持当前语音语言。",
                "macOS does not support the current speech language.",
            ))?;
            let on_device = recognizer.supportsOnDeviceRecognition();
            ensure!(
                on_device || config.allow_apple_online,
                "{} ({})",
                tr(
                    "本机语音资源不可用。请在系统设置 → 键盘 → 听写中启用相应语言，或在语音输入中允许 Apple 在线识别。",
                    "On-device speech unavailable. Enable the language in System Settings → Keyboard → Dictation or allow online recognition by Apple in Voice Input.",
                ),
                recognizer.locale().localeIdentifier()
            );
            ensure!(
                recognizer.isAvailable(),
                tr(
                    "macOS 语音识别暂不可用。",
                    "macOS speech recognition is currently unavailable."
                )
            );
            let format = AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                16000.,
                1,
            )
            .context("Cannot create macOS speech audio format")?;
            let words = config
                .vocabulary
                .split([',', '，'])
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .take(100)
                .map(NSString::from_str)
                .collect::<Vec<_>>();
            Ok(Self {
                recognizer,
                format,
                words: NSArray::from_retained_slice(&words),
                on_device,
                segment: None,
                sent: 0,
                transcript: Transcript::default(),
            })
        })
    }

    fn start_segment(&self) -> Result<Segment> {
        let (tx, replies) = mpsc::channel();
        let handler = RcBlock::new(
            move |result: *mut SFSpeechRecognitionResult, error: *mut NSError| {
                // Borrow the framework's callback arguments only for the duration of the call.
                let reply = unsafe {
                    if let Some(result) = result.as_ref() {
                        Ok((
                            result.bestTranscription().formattedString().to_string(),
                            result.isFinal(),
                        ))
                    } else if error.as_ref().is_some_and(|e| {
                        e.code() == 1110 && &*e.domain() == ns_string!("kAFAssistantErrorDomain")
                    }) {
                        Ok((String::new(), true)) // No speech in this segment.
                    } else if error.as_ref().is_some_and(|e| {
                        (e.code() == 201 && &*e.domain() == ns_string!("kLSRErrorDomain"))
                            || (e.code() == 1101
                                && &*e.domain() == ns_string!("kAFAssistantErrorDomain"))
                    }) {
                        Err(anyhow::anyhow!(tr(
                            "macOS 语音识别失败。请在「系统设置 → 键盘 → 听写」中确认已开启听写。",
                            "macOS speech recognition failed. Check that Dictation is on in System Settings → Keyboard → Dictation."
                        )))
                    } else {
                        Err(anyhow::anyhow!(tr(
                            "macOS 语音识别失败。",
                            "macOS speech recognition failed."
                        )))
                    }
                };
                let _ = tx.send(reply);
            },
        );
        unsafe {
            ensure!(
                !self.on_device || self.recognizer.supportsOnDeviceRecognition(),
                tr(
                    "本机语音资源不可用。",
                    "On-device speech resources are unavailable.",
                )
            );
            let request = SFSpeechAudioBufferRecognitionRequest::new();
            request.setRequiresOnDeviceRecognition(self.on_device);
            request.setShouldReportPartialResults(true);
            request.setTaskHint(SFSpeechRecognitionTaskHint::Dictation);
            request.setAddsPunctuation(true);
            request.setContextualStrings(&self.words);
            let task = self
                .recognizer
                .recognitionTaskWithRequest_resultHandler(&request, &handler);
            Ok(Segment {
                request,
                task,
                replies,
                limit: self.sent + SEGMENT_SAMPLES,
                ending: None,
            })
        }
    }

    pub(super) fn update(&mut self, worker: &Worker, audio: &[f32], finish: bool) -> Result<()> {
        autoreleasepool(|_| {
            while self.segment.is_some() || self.sent < audio.len() {
                worker.check()?;
                if self.segment.is_none() {
                    self.segment = Some(self.start_segment()?);
                }
                let segment = self.segment.as_mut().unwrap();
                if let Some(start) = segment.ending {
                    ensure!(
                        start.elapsed() < FINAL_TIMEOUT,
                        tr(
                            "macOS 语音识别超时。",
                            "macOS speech recognition timed out."
                        )
                    );
                }
                let wait = if finish && segment.ending.is_some() {
                    METER_INTERVAL
                } else {
                    Duration::ZERO
                };
                match segment.replies.recv_timeout(wait) {
                    Ok(reply) => {
                        let (text, is_final) = reply?;
                        self.transcript.revise(&text, is_final);
                        if !text.trim().is_empty() {
                            worker.emit(Event::Partial(self.transcript.text.clone()));
                        }
                        if is_final {
                            self.segment = None;
                        }
                        continue;
                    }
                    Err(mpsc::RecvTimeoutError::Disconnected) => {
                        bail!("macOS speech recognition stopped")
                    }
                    Err(mpsc::RecvTimeoutError::Timeout) => (),
                }
                if segment.ending.is_none() {
                    let end = audio.len().min(segment.limit).min(self.sent + 4096);
                    if self.sent < end {
                        let pcm = pcm_buffer(&self.format, &audio[self.sent..end])?;
                        unsafe { segment.request.appendAudioPCMBuffer(&pcm) };
                        self.sent = end;
                    }
                    if end == segment.limit || (finish && end == audio.len()) {
                        unsafe { segment.request.endAudio() };
                        segment.ending = Some(Instant::now());
                    } else if end < audio.len() {
                        continue;
                    }
                }
                if !finish {
                    break;
                }
            }
            Ok(())
        })
    }

    pub(super) fn finish(mut self, worker: &Worker, audio: &[f32]) -> Result<String> {
        self.update(worker, audio, true)?;
        Ok(self.transcript.text)
    }
}

fn pcm_buffer(format: &AVAudioFormat, samples: &[f32]) -> Result<Retained<AVAudioPCMBuffer>> {
    let frames = u32::try_from(samples.len())?;
    // The standard mono format has one contiguous Float32 channel, with
    // capacity for exactly this slice. No borrowed memory escapes to Speech.
    unsafe {
        let pcm = AVAudioPCMBuffer::initWithPCMFormat_frameCapacity(
            AVAudioPCMBuffer::alloc(),
            format,
            frames,
        )
        .context("Cannot allocate macOS speech buffer")?;
        pcm.setFrameLength(frames);
        let channel = pcm
            .floatChannelData()
            .as_ref()
            .context("Expected Float32 audio")?;
        channel
            .as_ptr()
            .copy_from_nonoverlapping(samples.as_ptr(), samples.len());
        Ok(pcm)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn late_revisions_and_empty_finals_preserve_prior_speech_across_requests() {
        let mut transcript = Transcript::default();
        transcript.revise("草稿", false);
        transcript.revise("请修改", true);
        transcript.revise("文件", false);
        transcript.revise("文件名", false);
        transcript.revise("", true);
        transcript.revise("。", true);
        assert_eq!(transcript.text, "请修改文件名。");
    }

    #[test]
    fn speech_pcm_owns_the_exact_mono_frames_after_the_capture_buffer_changes() -> Result<()> {
        autoreleasepool(|_| unsafe {
            let format = AVAudioFormat::initStandardFormatWithSampleRate_channels(
                AVAudioFormat::alloc(),
                16000.,
                1,
            )
            .unwrap();
            let mut samples = [0.25, -0.75, 0.];
            let pcm = pcm_buffer(&format, &samples)?;
            samples.fill(1.);
            assert_eq!(pcm.frameLength(), 3);
            let channel = pcm.floatChannelData().as_ref().unwrap();
            assert_eq!(
                std::slice::from_raw_parts(channel.as_ptr(), 3),
                &[0.25, -0.75, 0.]
            );
            Ok(())
        })
    }
}
