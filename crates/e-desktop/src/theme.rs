pub use e_native_ui::theme::*;
use e_runtime::component_theme::{ComponentColors, ComponentRadius, ComponentTheme};
use std::{fs, io::ErrorKind, path::Path, rc::Rc};
use yummy_gpui::kit::{App, Global};

fn load(path: &Path) -> Themes {
    let result = match fs::read_to_string(path) {
        Ok(source) => Themes::new(&source),
        Err(e) if e.kind() == ErrorKind::NotFound => Themes::new(""),
        Err(e) => Err(e.into()),
    };
    result.unwrap_or_else(|error| {
        eprintln!("{}: {error:#}; using built-in themes", path.display());
        Themes::default()
    })
}

pub fn configured(config_dir: Option<&Path>) -> Themes {
    config_dir.map_or_else(Themes::default, |dir| load(&dir.join("desktop-theme.toml")))
}

pub fn install(preset: Preset, themes: Themes, cx: &mut App) {
    themes.install(preset, cx);
    resolve_component_theme(preset, cx);
    crate::content::install(cx);
}

pub fn apply(preset: Preset, cx: &mut App) {
    e_native_ui::theme::apply(preset, cx);
    resolve_component_theme(preset, cx);
}

struct ResolvedComponentTheme(Rc<ComponentTheme>);
impl Global for ResolvedComponentTheme {}

pub fn component_theme(cx: &App) -> Rc<ComponentTheme> {
    cx.global::<ResolvedComponentTheme>().0.clone()
}

fn resolve_component_theme(preset: Preset, cx: &mut App) {
    let colors = colors(cx);
    let radius = radius(cx);
    macro_rules! map_colors {
        ($($field:ident),+ $(,)?) => { ComponentColors { $($field: format!("#{:06X}", colors.$field)),+ } };
    }
    cx.set_global(ResolvedComponentTheme(Rc::new(ComponentTheme {
        preset: preset.label().to_ascii_lowercase(),
        light: preset == Preset::Light,
        colors: map_colors!(
            background,
            panel,
            surface,
            border,
            text,
            text_secondary,
            text_muted,
            accent,
            link,
            link_hover,
            hover,
            active,
            success,
            warning,
            error,
            message,
            message_secondary,
            message_user,
            message_user_text,
            mist,
            rose,
            activity,
            activity_detail,
            diff_added,
            diff_removed
        ),
        radius: ComponentRadius {
            xs: radius.xs,
            sm: radius.sm,
            md: radius.md,
            lg: radius.lg,
            xl: radius.xl,
            xxl: radius.xxl,
        },
    })));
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
