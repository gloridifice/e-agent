use super::input;
use anyhow::{Result, anyhow};
use async_channel::{Receiver, Sender};
use image::{ImageEncoder as _, RgbaImage, codecs::png::PngEncoder};
use serde::Deserialize;
use serde_json::{Value, json};
use std::io::{self, BufRead, BufWriter, Read, Write};

const MAX_LINE: u64 = 64 * 1024;

#[derive(Deserialize)]
#[serde(tag = "op", rename_all = "snake_case", deny_unknown_fields)]
pub(super) enum Command {
    Status {},
    #[cfg(all(debug_assertions, feature = "acceptance"))]
    Observe {},
    Screenshot {},
    Resize {
        width: u32,
        height: u32,
    },
    Wait {
        ms: u64,
    },
    Move {
        x: u32,
        y: u32,
    },
    Click(input::Click),
    Drag {
        x: u32,
        y: u32,
        to_x: u32,
        to_y: u32,
    },
    Scroll {
        x: u32,
        y: u32,
        #[serde(default)]
        dx: i32,
        dy: i32,
    },
    Key {
        key: String,
    },
    Text {
        text: String,
    },
    Quit {},
}

pub(super) enum Reply {
    Json(Value),
    Png(Value, RgbaImage),
}

impl Reply {
    fn finish(self) -> Result<(Value, Option<tempfile::TempPath>)> {
        match self {
            Self::Json(value) => Ok((value, None)),
            Self::Png(mut info, image) => {
                // The runner can reclaim even an unfinished frame after a forced shutdown.
                #[cfg(all(debug_assertions, feature = "acceptance"))]
                let dir = std::env::var_os("EAGENT_ACCEPTANCE_FRAMES")
                    .map(std::path::PathBuf::from)
                    .unwrap_or_else(std::env::temp_dir);
                #[cfg(not(all(debug_assertions, feature = "acceptance")))]
                let dir = std::env::temp_dir();
                let mut file = tempfile::Builder::new()
                    .prefix("e-desktop-")
                    .suffix(".png")
                    .tempfile_in(dir)?;
                let mut out = BufWriter::new(file.as_file_mut());
                PngEncoder::new(&mut out).write_image(
                    image.as_raw(),
                    image.width(),
                    image.height(),
                    image::ExtendedColorType::Rgba8,
                )?;
                out.flush()?;
                drop(out);
                info["path"] = serde_json::to_value(file.path())?;
                Ok((info, Some(file.into_temp_path())))
            }
        }
    }
}

pub(super) async fn run(
    ready: Value,
    mut execute: impl AsyncFnMut(Command) -> Result<Reply>,
) -> Result<()> {
    let (tx, commands) = async_channel::bounded(1);
    let (replies, rx) = async_channel::bounded(1);
    let worker = std::thread::Builder::new()
        .name("desktop-hidden-stdio".into())
        .spawn(move || exchange(io::stdin().lock(), io::stdout(), ready, tx, rx))?;
    while let Ok(command) = commands.recv().await {
        if replies.send(execute(command).await).await.is_err() {
            break;
        }
    }
    // The stream owner has dropped its channels, so no I/O can block this join.
    worker
        .join()
        .map_err(|_| anyhow!("hidden desktop I/O thread panicked"))?
}

fn exchange(
    mut reader: impl BufRead,
    mut writer: impl Write,
    ready: Value,
    commands: Sender<Command>,
    replies: Receiver<Result<Reply>>,
) -> Result<()> {
    writeln!(writer, "{ready}")?;
    writer.flush()?;
    let mut line = Vec::new();
    loop {
        line.clear();
        let n = reader
            .by_ref()
            .take(MAX_LINE + 1)
            .read_until(b'\n', &mut line)?;
        if n == 0 {
            break;
        }
        let parsed = if n as u64 > MAX_LINE {
            if line.last() != Some(&b'\n') {
                reader.skip_until(b'\n')?;
            }
            Err(anyhow!("request exceeds {MAX_LINE} bytes"))
        } else {
            serde_json::from_slice(&line).map_err(anyhow::Error::from)
        };
        let quit = matches!(parsed, Ok(Command::Quit {}));
        let reply = match parsed {
            Ok(command) => {
                commands.send_blocking(command)?;
                replies.recv_blocking()?.and_then(Reply::finish)
            }
            Err(error) => Err(error),
        };
        let (message, png) =
            reply.unwrap_or_else(|e| (json!({"ok":false,"error":format!("{e:#}")}), None));
        writeln!(writer, "{message}")?;
        writer.flush()?;
        // The launcher owns the file only after its path has been delivered.
        if let Some(mut png) = png {
            png.disable_cleanup(true);
        }
        if quit {
            break;
        }
    }
    Ok(())
}
