use super::*;
use crate::i18n::tr;
use block2::RcBlock;
use objc2::{class, msg_send, rc::autoreleasepool, runtime::Bool};
use objc2_foundation::{NSBundle, NSString, ns_string};

#[link(name = "AVFoundation", kind = "framework")]
unsafe extern "C" {
    static AVMediaTypeAudio: &'static NSString;
}

pub(super) fn authorize(worker: &Worker) -> Result<bool> {
    let active = || !worker.control.cancel.load(Relaxed) && !worker.control.stop.load(Relaxed);
    if !active() {
        return Ok(false);
    }
    let (tx, rx) = mpsc::channel();
    autoreleasepool(|_| -> Result<()> {
        // macOS may terminate a process that requests access without a usage description.
        let bundle = NSBundle::mainBundle();
        ensure!(
            bundle.bundlePath().to_string().ends_with(".app")
                && bundle
                    .objectForInfoDictionaryKey(ns_string!("NSMicrophoneUsageDescription"))
                    .and_then(|v| v.downcast::<NSString>().ok())
                    .is_some_and(|s| !s.to_string().trim().is_empty()),
            tr(
                "请从安装的应用程序包启动桌面端以使用麦克风。",
                "Launch the installed Desktop app bundle to use the microphone."
            )
        );
        let reply = RcBlock::new(move |granted: Bool| {
            let _ = tx.send(granted.as_bool());
        });
        // AVFoundation copies the BOOL completion block and reuses any prior TCC decision.
        unsafe {
            let _: () = msg_send![class!(AVCaptureDevice),
                requestAccessForMediaType: AVMediaTypeAudio,
                completionHandler: &*reply
            ];
        }
        Ok(())
    })?;

    let start = Instant::now();
    while active() {
        match rx.recv_timeout(METER_INTERVAL) {
            Ok(true) => return Ok(active()),
            Ok(false) => bail!(tr(
                "请在系统设置 → 隐私与安全性 → 麦克风中允许桌面端访问。",
                "Allow Desktop in System Settings → Privacy & Security → Microphone."
            )),
            Err(mpsc::RecvTimeoutError::Timeout) if start.elapsed() < RECORD_LIMIT => (),
            Err(_) => bail!(tr(
                "麦克风授权请求未完成。",
                "Microphone permission request did not complete."
            )),
        }
    }
    Ok(false)
}
