use anyhow::{Context as _, ensure};
use serde::Deserialize;
use std::{fs, io::ErrorKind, path::Path};
use yummy_gpui::kit::{App, Global, component::theme::Theme, px, rgb};

const FERRA: &str = include_str!("../assets/themes/ferra.toml");

#[derive(Deserialize)]
pub struct DesktopTheme {
    pub colors: Colors,
    pub radius: Radius,
}

#[derive(Clone, Copy, Deserialize)]
pub struct Colors {
    pub background: u32,
    pub panel: u32,
    pub surface: u32,
    pub border: u32,
    pub text: u32,
    pub text_secondary: u32,
    pub text_muted: u32,
    pub accent: u32,
    pub hover: u32,
    pub active: u32,
    pub success: u32,
    pub warning: u32,
    pub error: u32,
    pub message: u32,
    pub message_secondary: u32,
    pub message_user: u32,
    pub message_user_text: u32,
    pub activity: u32,
    pub activity_detail: u32,
    pub diff_added: u32,
    pub diff_removed: u32,
}

#[derive(Clone, Copy, Deserialize)]
pub struct Radius {
    pub xs: u8,
    pub sm: u8,
    pub md: u8,
    pub lg: u8,
    pub xl: u8,
    pub xxl: u8,
}

impl Global for DesktopTheme {}

pub fn colors(cx: &App) -> Colors {
    cx.global::<DesktopTheme>().colors
}

pub fn radius(cx: &App) -> Radius {
    cx.global::<DesktopTheme>().radius
}

fn parse(source: &str) -> anyhow::Result<DesktopTheme> {
    let mut theme: toml::Table = toml::from_str(FERRA)?;
    for (section, entries) in toml::from_str::<toml::Table>(source)? {
        let defaults = theme
            .get_mut(&section)
            .and_then(toml::Value::as_table_mut)
            .with_context(|| format!("unknown section `{section}`"))?;
        let toml::Value::Table(entries) = entries else {
            anyhow::bail!("expected a [{section}] table");
        };
        for (key, value) in entries {
            ensure!(defaults.contains_key(&key), "unknown key `{section}.{key}`");
            defaults.insert(key, value);
        }
    }
    for (key, value) in theme["colors"].as_table_mut().unwrap() {
        let hex = value
            .as_str()
            .and_then(|s| s.strip_prefix('#'))
            .filter(|s| s.len() == 6 && s.bytes().all(|b| b.is_ascii_hexdigit()))
            .with_context(|| format!("colors.{key}: expected #RRGGBB"))?;
        *value = toml::Value::Integer(i64::from_str_radix(hex, 16)?);
    }
    for (key, value) in theme["radius"].as_table().unwrap() {
        ensure!(
            matches!(value.as_integer(), Some(0..=32)),
            "radius.{key}: expected an integer from 0 to 32"
        );
    }
    Ok(theme.try_into()?)
}

fn load(path: &Path) -> DesktopTheme {
    let result = match fs::read_to_string(path) {
        Ok(source) => parse(&source),
        Err(e) if e.kind() == ErrorKind::NotFound => return parse("").expect("embedded Ferra"),
        Err(e) => Err(e.into()),
    };
    result.unwrap_or_else(|error| {
        eprintln!("{}: {error:#}; using Ferra", path.display());
        parse("").expect("embedded Ferra")
    })
}

pub fn install(cx: &mut App) {
    let theme = crate::settings::config_dir().map_or_else(
        || parse("").expect("embedded Ferra"),
        |dir| load(&dir.join("desktop-theme.toml")),
    );
    let c = theme.colors;
    yummy_gpui::theme::install(cx);
    Theme::update(cx, |t| {
        t.background = rgb(c.background).into();
        t.foreground = rgb(c.text).into();
        t.muted_foreground = rgb(c.text_secondary).into();
        t.sidebar = rgb(c.panel).into();
        t.sidebar_foreground = t.foreground;
        t.primary = rgb(c.accent).into();
        t.primary_foreground = t.background;
        t.ring = t.primary;
        t.drag_border = t.primary;
        t.caret = t.primary;
        t.selection = rgb(c.accent).opacity(0.25).into();
        t.secondary = rgb(c.surface).into();
        t.secondary_foreground = t.foreground;
        t.secondary_hover = rgb(c.hover).into();
        t.secondary_active = rgb(c.active).into();
        t.muted = t.secondary;
        t.button = t.secondary;
        t.button_hover = t.secondary_hover;
        t.button_active = t.secondary_active;
        t.button_foreground = t.foreground;
        t.accent = t.secondary_active;
        t.accent_foreground = t.foreground;
        t.border = rgb(c.border).into();
        t.sidebar_border = t.border;
        t.input = t.border;
        t.popover = t.secondary;
        t.popover_foreground = t.foreground;
        t.colors.list = t.popover;
        t.list_hover = t.secondary_hover;
        t.list_active = t.secondary_active;
        t.danger = rgb(c.error).into();
        t.success = rgb(c.success).into();
        t.warning = rgb(c.warning).into();
        t.radius = px(theme.radius.sm.into());
        t.radius_lg = px(theme.radius.lg.into());
        #[cfg(target_os = "windows")]
        {
            t.font_family = "Microsoft YaHei UI".into();
        }
    });
    cx.set_global(theme);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_overrides_preserve_ferra_and_invalid_files_fall_back_as_a_unit() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("desktop-theme.toml");
        let default = load(&path);
        fs::write(&path, "[colors]\naccent='#aB0102'\n[radius]\nxl=0\nxxl=32").unwrap();
        let custom = load(&path);
        assert_eq!(custom.colors.accent, 0xab0102);
        assert_eq!(custom.colors.panel, default.colors.panel);
        assert_eq!((custom.radius.xl, custom.radius.xxl), (0, 32));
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
            assert_eq!(
                load(&path).colors.accent,
                default.colors.accent,
                "{invalid}"
            );
        }
    }
}
