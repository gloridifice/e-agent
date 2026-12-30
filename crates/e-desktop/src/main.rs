#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

#[macro_use(zone)]
extern crate e_native_ui;

#[macro_use]
mod profile;
#[cfg(all(windows, debug_assertions, feature = "acceptance"))]
mod acceptance;
mod attachments;
mod content;
mod correction;
mod crash;
mod demo;
mod desktop;
mod drafts;
#[cfg(windows)]
mod hidden;
mod i18n;
mod installation;
#[cfg(all(test, windows))]
mod interaction_perf;
mod layout;
mod live;
#[cfg(target_os = "macos")]
mod macos;
mod motion;
mod notifications;
mod port;
mod prompts;
mod pty;
mod releases;
mod settings;
mod shell;
mod shortcuts;
mod statistics;
mod theme;
mod ui;
#[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
mod update;
mod voice;

use anyhow::{Context as _, bail};
use desktop::{Desktop, Startup};
use settings::Saved;
use std::{io::Write as _, path::PathBuf};
use yummy_gpui::kit::{self, component::TitleBar, *};

use e_native_ui::{NativeAssets, typography};

fn lan_enabled() -> bool {
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if std::env::var_os("EAGENT_ACCEPTANCE").is_some() {
        return false;
    }
    cfg!(any(debug_assertions, feature = "device-entry")) && e_runtime::lan::SUPPORTED
}

fn local_package_time() -> Option<&'static str> {
    if cfg!(any(debug_assertions, feature = "update-rehearsal"))
        || releases::PREVIEW_TAG.is_some()
        || option_env!("E_DESKTOP_UPDATE_CHANNEL") != Some("disabled")
    {
        return None;
    }
    option_env!("E_DESKTOP_LOCAL_PACKAGE_TIME")
}

fn local_package_label() -> Option<String> {
    let time = local_package_time()?;
    let variant = if cfg!(feature = "preview") {
        "Preview"
    } else {
        "Stable"
    };
    Some(format!("{variant} {time}"))
}

fn build_info() -> anyhow::Result<()> {
    let variant = if cfg!(debug_assertions) {
        "debug"
    } else if cfg!(feature = "preview") {
        "preview"
    } else {
        "release"
    };
    let mut capabilities = Vec::new();
    if cfg!(any(debug_assertions, feature = "device-entry")) {
        capabilities.push("device-entry");
    }
    if cfg!(all(windows, target_arch = "x86_64", feature = "preview")) {
        capabilities.push("local-update");
    }
    if cfg!(all(
        windows,
        target_arch = "x86_64",
        feature = "update-rehearsal"
    )) {
        capabilities.push("update-rehearsal");
    }
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let (update_trust, update_key) = update::trust_info()?;
    #[cfg(not(all(any(windows, target_os = "linux"), target_arch = "x86_64")))]
    let (update_trust, update_key) = (None::<&str>, None::<String>);
    let mut info = serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "variant": variant,
        "capabilities": capabilities,
        "channel": option_env!("E_DESKTOP_UPDATE_CHANNEL").unwrap_or("disabled"),
        "previewTag": releases::PREVIEW_TAG,
        "updateTrust": update_trust,
        "updateKeySha256": update_key,
    });
    if let Some(time) = local_package_time() {
        info["localPackageTime"] = time.into();
    }
    let mut stdout = std::io::stdout().lock();
    serde_json::to_writer(&mut stdout, &info)?;
    writeln!(stdout)?;
    stdout.flush()?;
    Ok(())
}

fn main() -> anyhow::Result<()> {
    let mut args = std::env::args_os().skip(1).peekable();
    if args.len() == 1 && args.peek().is_some_and(|arg| arg == "--build-info") {
        return build_info();
    }
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    if args.len() == 1
        && args
            .peek()
            .is_some_and(|arg| arg == "--verify-previous-appimage")
        && update::configured()
    {
        return update::verify_previous();
    }
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let (argv, restart, update_dir) = {
        #[cfg(windows)]
        if args.peek().is_some_and(|arg| arg == update::WORKER_ARG) {
            args.next();
            return update::worker(args);
        }
        let restart = if args.peek().is_some_and(|arg| arg == update::RESTART_ARG) {
            args.next();
            Some(args.next().context("Missing restart identity")?)
        } else {
            None
        };
        let argv: Vec<_> = args.collect();
        (argv, restart, None::<PathBuf>)
    };
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let mut args = argv.iter().cloned().peekable();
    #[cfg(all(windows, target_arch = "x86_64", feature = "preview"))]
    let mut update_dir = update_dir;
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    if args.len() == 1 {
        match args.peek().and_then(|s| s.to_str()) {
            Some("--ledger") => return acceptance::ledger(false),
            Some("--records") => return acceptance::ledger(true),
            Some("--inspect-model") => return acceptance::inspect_model(),
            Some("--inventory") => return acceptance::inventory(true),
            Some("--installed") => return acceptance::inventory(false),
            Some("--acceptance-build") => {
                println!("desktop-acceptance-v1");
                return Ok(());
            }
            _ => {}
        }
    }
    let _diagnostics =
        e_runtime::session_diagnostics::start(e_runtime::session_diagnostics::Process::Desktop);
    #[cfg(feature = "tracy")]
    let _tracy =
        (std::env::var("EAGENT_TRACY").as_deref() == Ok("1")).then(tracy_client::Client::start);
    let mut source = None;
    let mut sources = 0;
    let mut state = None;
    let mut hidden = false;
    let mut cwd = std::env::current_dir()?;
    #[cfg(all(windows, debug_assertions, feature = "acceptance"))]
    let integration = if args.len() == 1 && args.peek().is_some_and(|arg| arg == "--acceptance") {
        state = Some(acceptance::prepare(&cwd)?);
        args.next();
        true
    } else {
        false
    };
    #[cfg(not(all(windows, debug_assertions, feature = "acceptance")))]
    let integration = false;
    while let Some(arg) = args.next() {
        match arg.to_str() {
            Some("--hidden") => hidden = true,
            #[cfg(all(windows, target_arch = "x86_64", feature = "preview"))]
            Some("--update-dir") => {
                anyhow::ensure!(update_dir.is_none(), "Select at most one update directory");
                update_dir = Some(std::path::absolute(PathBuf::from(
                    args.next().context("missing update directory")?,
                ))?);
            }
            Some("--mock") => {
                sources += 1;
                source = None;
            }
            Some("--fixture") => {
                sources += 1;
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
                    "e-desktop [--cwd DIR] [--state-dir DIR] [--mock | --fixture FILE] [--hidden]\ne-desktop --build-info  Print build identity as JSON and exit.\nDefault: local e-server. --mock and --fixture never connect to the server.\n--hidden: Windows fixture testing over stdin/stdout (JSONL). Requires --mock or --fixture."
                );
                #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
                if update::recovery_available() {
                    println!(
                        "--verify-previous-appimage  Verify this AppImage's previous version offline and exit."
                    );
                }
                #[cfg(all(windows, target_arch = "x86_64", feature = "preview"))]
                println!(
                    "--update-dir DIR: use a local signed Windows update feed instead of GitHub."
                );
                return Ok(());
            }
            _ => bail!("unknown argument: {}", arg.to_string_lossy()),
        }
    }
    let demo = sources != 0;
    anyhow::ensure!(!hidden || cfg!(windows), "--hidden requires Windows");
    #[cfg(all(windows, target_arch = "x86_64", feature = "update-rehearsal"))]
    let rehearsal = update_dir.is_some();
    #[cfg(not(all(windows, target_arch = "x86_64", feature = "update-rehearsal")))]
    let rehearsal = false;
    anyhow::ensure!(
        !hidden || sources == 1 || (rehearsal && sources == 0),
        "--hidden requires exactly one of --mock or --fixture FILE"
    );
    if rehearsal {
        anyhow::ensure!(
            !demo && state.is_none() && std::env::var_os("EAGENT_CONFIG_DIR").is_none(),
            "Rehearsal requires the live driver and private portable storage, without overrides"
        );
    }
    let hidden = hidden || integration;
    let scratch = (hidden && !rehearsal && state.is_none())
        .then(tempfile::tempdir)
        .transpose()?;
    if let Some(dir) = &scratch {
        state = Some(dir.path().to_owned());
    }
    e_agent_store::offline::initialize_environment()?;
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let mut updates = {
        let state_dir = (restart.is_some()
            || update::configured() && !demo && (!hidden || rehearsal))
            .then(|| e_agent_store::offline::resolve_state_root(state.clone()))
            .transpose()?;
        update::Launch::new(update_dir, state_dir, argv, restart)?
    };
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let (update_ui, update_receipt) = updates.take_ui();
    crash::install(state.clone());
    let path = Saved::path(demo, state.as_deref())?;
    let first_run = !hidden && !demo && !path.try_exists()?;
    let drafts = (!demo).then(|| drafts::Drafts::start(state.clone()));
    let (commands, events, statuses) = if let Some(source) = source {
        demo::start(&source)?
    } else if demo {
        demo::bundled()?
    } else {
        let (tx, rx) = live::start(state, first_run || hidden);
        (tx, rx, Default::default())
    };
    let initial = Saved::load(&path);
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    let initial = initial.map(|mut saved| {
        if updates.skip_open_tabs() {
            saved.layout = crate::layout::Layout::new(Vec::new());
            saved.tabs.clear();
        }
        saved
    });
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
    let themes = theme::configured(settings::config_dir().as_deref());
    let open = move |cx: &mut App| {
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
        theme::install(preset, themes, cx);
        if !demo {
            theme::publish_svg(cx);
        }
        #[cfg(target_os = "windows")]
        yummy_gpui::sync_system_preference(cx);
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
        let mut options = if cfg!(any(windows, target_os = "macos", target_os = "linux")) {
            TitleBar::window_options()
        } else {
            WindowOptions::default()
        };
        #[cfg(target_os = "macos")]
        macos::configure(&mut options);
        #[cfg(any(
            target_os = "linux",
            all(windows, any(debug_assertions, feature = "device-entry"))
        ))]
        cx.set_app_identity("e-desktop", "e Desktop");
        #[cfg(target_os = "linux")]
        {
            options.app_id = Some("e-desktop".into());
            options.window_decorations = Some(WindowDecorations::Client);
            options.icon = Some(
                image::load_from_memory_with_format(
                    include_bytes!("../assets/e.ico"),
                    image::ImageFormat::Ico,
                )?
                .into_rgba8()
                .into(),
            );
        }
        let bounds = Bounds::centered(None, size(px(1440.), px(900.)), cx);
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let display = cx.active_display();
        #[cfg(target_os = "linux")]
        // Wayland has no primary output or focused window at startup.
        let display = display
            .or_else(|| cx.primary_display())
            .or_else(|| cx.displays().into_iter().next());
        #[cfg(any(target_os = "macos", target_os = "linux"))]
        let bounds = display.map_or(bounds, |display| {
            let visible = display.visible_bounds();
            let limit = size(visible.size.width * 0.9, visible.size.height * 0.9);
            Bounds::centered_at(visible.center(), bounds.size.min(&limit))
        });
        options.window_bounds = Some(WindowBounds::Windowed(bounds));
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
            #[cfg(all(windows, target_arch = "x86_64"))]
            if let Some(path) = update_receipt {
                w.on_next_frame(move |_, cx| update::acknowledge(path, cx));
            }
            cx.new(|cx| {
                let mut desktop = Desktop::new(start, fonts, w, cx);
                #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
                {
                    desktop.update = update_ui;
                    desktop.start_update_checks(cx);
                }
                match drafts {
                    Some(Ok(drafts)) => desktop.drafts = Some(drafts),
                    Some(Err(error)) => {
                        desktop.report(notifications::Notification::new(
                            notifications::Source::Local,
                            notifications::Kind::Transient,
                            notifications::Level::Warning,
                            None,
                            format!(
                                "{}: {error}",
                                i18n::tr("草稿仅保留在内存中", "Drafts are in memory only")
                            ),
                        ));
                    }
                    None => {}
                }
                if first_run {
                    desktop.open_setup(true, w, cx);
                }
                desktop
            })
        })
    };
    #[cfg(windows)]
    if hidden {
        return hidden::run(open);
    }
    let app = application().with_assets(NativeAssets);
    #[cfg(target_os = "macos")]
    app.on_reopen(|cx| {
        if let Some(window) = cx.windows().first() {
            let _ = window.update(cx, |_, w, _| w.activate_window());
        }
    });
    app.run(move |cx| {
        let (_window, _desktop) = open(cx).expect("open e Desktop");
        #[cfg(feature = "devtools")]
        {
            gpui_devtools::init(cx);
            if demo {
                _window
                    .update(cx, |_, window, cx| window.toggle_inspector(cx))
                    .expect("open demo inspector");
            }
        }
        #[cfg(target_os = "macos")]
        macos::install(_window, &_desktop, cx);
        cx.activate(true);
        #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
        if let Some(socket) = update_receipt {
            update::acknowledge(socket);
        }
    });
    #[cfg(all(target_os = "linux", target_arch = "x86_64"))]
    updates.finish()?;
    Ok(())
}
