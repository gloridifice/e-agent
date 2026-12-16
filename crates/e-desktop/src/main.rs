#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use]
mod profile;
mod attachments;
mod content;
mod crash;
mod demo;
mod desktop;
mod i18n;
mod layout;
mod live;
mod motion;
mod port;
mod pty;
mod settings;
mod shell;
mod shortcuts;
mod theme;
mod typography;
mod ui;
mod voice;

use anyhow::{Context as _, bail};
use desktop::{Desktop, Startup};
use settings::Saved;
use std::path::PathBuf;
use yummy_gpui::kit::{self, component::TitleBar, *};

assets::icon_assets!(
    ExtraIcons,
    [
        TextCursor, Keyboard, RotateCcw, Terminal, Pencil, Hourglass, Trash
    ]
);

macro_rules! key_icon {
    ($name:literal, $path:literal) => {
        (concat!("keys/", $name, ".svg"), concat!(
            r#"<svg xmlns="http://www.w3.org/2000/svg" width="16" height="16" viewBox="0 0 16 16" fill="none" stroke="black" stroke-width="1.65" stroke-linecap="round" stroke-linejoin="round"><path d=""#,
            $path, r#""/></svg>"#
        ).as_bytes())
    };
}

const DESKTOP_ICONS: &[(&str, &[u8])] = &[
    key_icon!("ctrl", "M2 10.5 8 4.5 14 10.5"),
    key_icon!("alt", "M1.5 3h4l5 10h4M10 3h4.5"),
    key_icon!(
        "cmd",
        "M5.5 5.5H3.4a2.1 2.1 0 1 1 2.1-2.1v9.2a2.1 2.1 0 1 1-2.1-2.1h9.2a2.1 2.1 0 1 1-2.1 2.1V3.4a2.1 2.1 0 1 1 2.1 2.1Z"
    ),
    key_icon!("shift", "M8 1.5 1.5 8h3.6v5.5h5.8V8h3.6Z"),
    key_icon!("enter", "M14 3v7H2m4-4-4 4 4 4"),
    key_icon!("left", "M14 8H2m5-5-5 5 5 5"),
    key_icon!("right", "M2 8h12M9 3l5 5-5 5"),
    key_icon!("up", "M8 14V2M3 7l5-5 5 5"),
    key_icon!("down", "M8 2v12m-5-5 5 5 5-5"),
    (
        "temporary-session.svg",
        include_bytes!("../assets/temporary-session.svg"),
    ),
    (
        "agents/claude.svg",
        include_bytes!("../assets/agents/claude.svg"),
    ),
    // Monochrome marks from @lobehub/icons-static-svg 1.107.0 (assets/agents/LICENSE-LobeHub).
    ("agents/pi.svg", include_bytes!("../assets/agents/pi.svg")),
    ("agents/dsh.svg", include_bytes!("../assets/agents/dsh.svg")),
    (
        "agents/codex.svg",
        include_bytes!("../assets/agents/codex.svg"),
    ),
    (
        "agents/antigravity.svg",
        include_bytes!("../assets/agents/antigravity.svg"),
    ),
    (
        "agents/cursor.svg",
        include_bytes!("../assets/agents/cursor.svg"),
    ),
];

struct DesktopAssets;

impl AssetSource for DesktopAssets {
    fn load(&self, path: &str) -> anyhow::Result<Option<std::borrow::Cow<'static, [u8]>>> {
        if let Some((_, bytes)) = DESKTOP_ICONS.iter().find(|(name, _)| *name == path) {
            return Ok(Some(std::borrow::Cow::Borrowed(bytes)));
        }
        match ExtraIcons.load(path)? {
            Some(bytes) => Ok(Some(bytes)),
            None => assets::Assets.load(path),
        }
    }

    fn list(&self, path: &str) -> anyhow::Result<Vec<SharedString>> {
        let mut names = assets::Assets.list(path)?;
        names.extend(ExtraIcons.list(path)?);
        names.extend(
            DESKTOP_ICONS
                .iter()
                .filter(|(name, _)| name.starts_with(path))
                .map(|(name, _)| SharedString::from(*name)),
        );
        Ok(names)
    }
}

fn main() -> anyhow::Result<()> {
    let _diagnostics =
        e_runtime::session_diagnostics::start(e_runtime::session_diagnostics::Process::Desktop);
    #[cfg(feature = "tracy")]
    let _tracy =
        (std::env::var("EAGENT_TRACY").as_deref() == Ok("1")).then(tracy_client::Client::start);
    let mut args = std::env::args_os().skip(1);
    let mut source = None;
    let mut state = None;
    let mut cwd = std::env::current_dir()?;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--mock") => source = Some(include_str!("demo.json").to_owned()),
            Some("--fixture") => {
                source = Some(std::fs::read_to_string(
                    args.next().context("missing JSON file")?,
                )?)
            }
            Some("--state-dir") => {
                state = Some(std::path::absolute(PathBuf::from(
                    args.next().context("missing state directory")?,
                ))?)
            }
            Some("--cwd") => {
                cwd = std::path::absolute(PathBuf::from(
                    args.next().context("missing working directory")?,
                ))?;
                anyhow::ensure!(cwd.is_dir(), "not a directory: {}", cwd.display());
            }
            Some("--help" | "-h") => {
                println!(
                    "e-desktop [--cwd DIR] [--state-dir DIR] [--mock | --fixture FILE]\nDefault: local e-server. --mock and --fixture never connect to the server."
                );
                return Ok(());
            }
            _ => bail!("unknown argument: {}", arg.to_string_lossy()),
        }
    }
    e_server::storage::initialize_environment()?;
    let demo = source.is_some();
    crash::install(state.clone());
    let path = Saved::path(demo, state.as_deref())?;
    let (commands, events, statuses) = if let Some(source) = source {
        demo::start(&source)?
    } else {
        let (tx, rx) = live::start(state);
        (tx, rx, Default::default())
    };
    let initial = Saved::load(&path);
    let preset = initial.as_ref().map(|s| s.theme).unwrap_or_default();
    let start = Startup {
        initial,
        demo,
        commands,
        events,
        statuses,
        cwd,
        path,
    };
    application().with_assets(DesktopAssets).run(move |cx| {
        kit::init(cx);
        component::set_locale("zh-CN");
        if let Err(error) = typography::register_fonts(cx) {
            eprintln!("Could not register bundled fonts: {error:#}");
        }
        let mut fonts = cx.text_system().all_font_names();
        let defaults = typography::Typography::default();
        fonts.extend([defaults.regular, defaults.mono]);
        fonts.retain(|name| !name.is_empty() && !name.starts_with('@'));
        fonts.sort_by_cached_key(|name| name.to_lowercase());
        fonts.dedup();
        start
            .initial
            .as_ref()
            .map(|s| s.typography.clone())
            .unwrap_or_default()
            .install(&fonts, cx);
        theme::install(preset, settings::config_dir().as_deref(), cx);
        #[cfg(target_os = "windows")]
        yummy_gpui::sync_system_preference(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let mut options = if cfg!(target_os = "windows") {
            TitleBar::window_options()
        } else {
            WindowOptions::default()
        };
        options.window_bounds = Some(WindowBounds::Windowed(Bounds::centered(
            None,
            size(px(1440.), px(900.)),
            cx,
        )));
        options.window_min_size = Some(size(px(560.), px(380.)));
        options.titlebar.get_or_insert_default().title = Some(
            if demo {
                "e Desktop · Demo"
            } else {
                "e Desktop"
            }
            .into(),
        );
        kit::open_window(options, cx, move |w, cx| {
            cx.new(|cx| Desktop::new(start, fonts, w, cx))
        })
        .expect("open e Desktop");
        cx.activate(true);
    });
    Ok(())
}
