#[macro_use]
mod profile;
mod attachments;
mod content;
mod demo;
mod desktop;
mod i18n;
mod layout;
mod live;
mod motion;
mod port;
mod settings;
mod ui;

use anyhow::{Context as _, bail};
use desktop::{Desktop, Startup};
use settings::Saved;
use std::path::PathBuf;
use yummy_gpui::{
    kit::{
        self,
        component::{TitleBar, theme::Theme},
        *,
    },
    theme,
};

fn main() -> anyhow::Result<()> {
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
    let demo = source.is_some();
    let path = Saved::path(demo, state.as_deref())?;
    let (commands, events, statuses) = if let Some(source) = source {
        demo::start(&source)?
    } else {
        let (tx, rx) = live::start(state);
        (tx, rx, Default::default())
    };
    let start = Startup {
        demo,
        commands,
        events,
        statuses,
        cwd,
        path,
    };
    application().with_assets(assets::Assets).run(move |cx| {
        kit::init(cx);
        component::set_locale("zh-CN");
        theme::install(cx);
        Theme::update(cx, |t| {
            t.background = rgb(0x1b1a1d).into();
            t.foreground = rgb(0xe8e5e9).into();
            t.muted_foreground = rgb(0xaba5af).into();
            t.sidebar = rgb(0x232225).into();
            t.primary = rgb(0xffbc96).into();
            t.ring = t.primary;
            t.secondary_hover = rgb(0x3e393f).into();
            t.secondary_active = rgb(0x484248).into();
            t.border = rgb(0x49444a).into();
            t.popover = rgb(0x302e32).into();
            #[cfg(target_os = "windows")]
            {
                t.font_family = "Microsoft YaHei UI".into();
            }
        });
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
            cx.new(|cx| Desktop::new(start, w, cx))
        })
        .expect("open e Desktop");
        cx.activate(true);
    });
    Ok(())
}
