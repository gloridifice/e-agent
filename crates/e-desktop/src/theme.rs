pub use e_native_ui::theme::*;
use std::{fs, io::ErrorKind, path::Path};
use yummy_gpui::kit::App;

const LIGHT: &str = include_str!("../assets/themes/light.toml");

fn builtins() -> Themes {
    Themes::with_daylight(Some(LIGHT), "").expect("embedded desktop themes")
}

fn load(path: &Path) -> Themes {
    let result = match fs::read_to_string(path) {
        Ok(source) => Themes::with_daylight(Some(LIGHT), &source),
        Err(e) if e.kind() == ErrorKind::NotFound => return builtins(),
        Err(e) => Err(e.into()),
    };
    result.unwrap_or_else(|error| {
        eprintln!("{}: {error:#}; using built-in themes", path.display());
        builtins()
    })
}

pub fn configured(config_dir: Option<&Path>) -> Themes {
    config_dir.map_or_else(builtins, |dir| load(&dir.join("desktop-theme.toml")))
}

#[cfg(target_os = "linux")]
fn window_style(cx: &mut App) {
    use yummy_gpui::kit::{component::Theme, px};
    Theme::update(cx, |theme| {
        theme.window_radius = theme.radius_lg.min(px(12.));
    });
}

pub(crate) static SVG_THEME: std::sync::LazyLock<
    tokio::sync::watch::Sender<Option<(bool, Colors)>>,
> = std::sync::LazyLock::new(|| tokio::sync::watch::channel(None).0);

pub fn publish_svg(cx: &mut App) {
    fn publish(cx: &mut App) {
        SVG_THEME.send_replace(Some((is_light(cx), colors(cx))));
    }
    publish(cx);
    cx.observe_global::<Themes>(publish).detach();
}

#[cfg(target_os = "linux")]
pub fn apply(preset: Preset, cx: &mut App) {
    e_native_ui::theme::apply(preset, cx);
    window_style(cx);
}

pub fn install(preset: Preset, themes: Themes, cx: &mut App) {
    themes.install(preset, cx);
    #[cfg(target_os = "linux")]
    window_style(cx);
    crate::content::install(cx);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_overrides_preserve_each_base_and_invalid_files_fall_back_as_a_unit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-theme.toml");
        let default = load(&path);
        fs::write(&path, "[colors]\naccent='#aB0102'\n[radius]\nxl=0\nxxl=32").unwrap();
        let custom = load(&path);
        for preset in Preset::ALL {
            let theme = custom.get(preset);
            assert_eq!(theme.colors.accent, 0xab0102);
            assert_eq!(theme.colors.panel, default.get(preset).colors.panel);
            assert_eq!((theme.radius.xl, theme.radius.xxl), (0, 32));
        }
        for invalid in [
            "[unknown]",
            "acccent='#123456'",
            "text='#123'",
            "text=123456",
            "text='#+12345'",
            "[radius]\nxl=-1",
            "[radius]\nsm=33",
            "[radius]\nlg=2.5",
            "[",
        ] {
            fs::write(&path, format!("[colors]\naccent='#123456'\n{invalid}")).unwrap();
            let fallback = load(&path);
            for preset in Preset::ALL {
                assert_eq!(
                    fallback.get(preset).colors.accent,
                    default.get(preset).colors.accent,
                    "{invalid}"
                );
            }
        }
    }
}
