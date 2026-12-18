use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use std::{cell::OnceCell, fs, io::ErrorKind, path::Path};
use yummy_gpui::kit::{
    App, FontWeight, Global, Overflow, StyleRefinement, Styled, base,
    component::theme::{Theme, ThemeMode},
    px, rems, rgb, transparent_black,
};

use crate::typography::{code_size, mono, mono_font};

#[derive(Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Preset {
    Dark,
    Light,
    #[default]
    #[serde(other)]
    Ferra,
}

impl Preset {
    pub const ALL: [Self; 3] = [Self::Ferra, Self::Dark, Self::Light];

    pub fn label(self) -> &'static str {
        match self {
            Self::Ferra => "Ferra",
            Self::Dark => "Dark",
            Self::Light => "Light",
        }
    }
}

struct Themes {
    markdown: OnceCell<base::TextViewStyle>,
    selected: Preset,
    ferra: DesktopTheme,
    dark: DesktopTheme,
    light: DesktopTheme,
}

impl Themes {
    fn new(source: &str) -> anyhow::Result<Self> {
        Ok(Self {
            markdown: OnceCell::new(),
            selected: Preset::default(),
            ferra: parse(include_str!("../assets/themes/ferra.toml"), source)?,
            dark: parse(include_str!("../assets/themes/dark.toml"), source)?,
            light: parse(include_str!("../assets/themes/light.toml"), source)?,
        })
    }

    fn get(&self, preset: Preset) -> &DesktopTheme {
        match preset {
            Preset::Ferra => &self.ferra,
            Preset::Dark => &self.dark,
            Preset::Light => &self.light,
        }
    }
}

#[derive(Deserialize)]
struct DesktopTheme {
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
    pub link: u32,
    pub link_hover: u32,
    pub hover: u32,
    pub active: u32,
    pub success: u32,
    pub warning: u32,
    pub error: u32,
    pub message: u32,
    pub message_secondary: u32,
    pub message_user: u32,
    pub message_user_text: u32,
    pub mist: u32,
    pub rose: u32,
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

impl Global for Themes {}

pub fn selected(cx: &App) -> Preset {
    cx.global::<Themes>().selected
}

pub fn is_light(cx: &App) -> bool {
    selected(cx) == Preset::Light
}

pub fn palette(preset: Preset, cx: &App) -> Colors {
    cx.global::<Themes>().get(preset).colors
}

pub fn colors(cx: &App) -> Colors {
    palette(selected(cx), cx)
}

pub fn radius(cx: &App) -> Radius {
    cx.global::<Themes>().get(selected(cx)).radius
}

pub(crate) fn invalidate_markdown_style(cx: &mut App) {
    if cx.has_global::<Themes>() {
        cx.global_mut::<Themes>().markdown.take();
    }
}

pub fn markdown_style(cx: &App) -> &base::TextViewStyle {
    cx.global::<Themes>().markdown.get_or_init(|| {
        let colors = colors(cx);
        let radius = radius(cx);
        let mut table = StyleRefinement::default()
            .border_0()
            .bg(transparent_black())
            .rounded(px(radius.md.into()));
        table.overflow.x = Some(Overflow::Scroll);
        base::TextViewStyle::from_theme(&base::Theme::global(cx))
            .with_foreground(rgb(colors.message).into())
            .with_muted_foreground(rgb(colors.message_secondary).into())
            .with_link(rgb(colors.link).into())
            .with_paragraph_gap(rems(0.55))
            .with_border(rgb(colors.activity_detail).opacity(0.30).into())
            .with_table(table)
            .with_table_head(
                StyleRefinement::default()
                    .bg(rgb(colors.surface))
                    .rounded(px(radius.md.into()))
                    .border_b_0()
                    .font_weight(FontWeight::SEMIBOLD),
            )
            .with_table_cell(
                StyleRefinement::default()
                    .border_color(transparent_black())
                    .px(px(8.))
                    .py(px(5.)),
            )
            .with_table_row_hover(transparent_black())
            .with_code_background(rgb(colors.background).into())
            .with_code_block(
                StyleRefinement::default()
                    .rounded(px(radius.md.into()))
                    .font(mono_font(cx))
                    .text_size(code_size(cx, 13.))
                    .line_height(code_size(cx, 22.)),
            )
            .with_inline_code_style(
                StyleRefinement::default()
                    .font(mono_font(cx))
                    .text_size(mono(cx, 13.))
                    .text_color(rgb(colors.accent))
                    .bg(rgb(colors.hover).opacity(0.55))
                    .px(px(4.))
                    .rounded(px(radius.xs.into())),
            )
    })
}

fn parse(base: &str, source: &str) -> anyhow::Result<DesktopTheme> {
    let mut theme: toml::Table = toml::from_str(base)?;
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

fn load(path: &Path) -> Themes {
    let result = match fs::read_to_string(path) {
        Ok(source) => Themes::new(&source),
        Err(e) if e.kind() == ErrorKind::NotFound => Themes::new(""),
        Err(e) => Err(e.into()),
    };
    result.unwrap_or_else(|error| {
        eprintln!("{}: {error:#}; using built-in themes", path.display());
        Themes::new("").expect("embedded desktop themes")
    })
}

pub fn install(preset: Preset, config_dir: Option<&Path>, cx: &mut App) {
    let themes = config_dir.map_or_else(
        || Themes::new("").expect("embedded desktop themes"),
        |dir| load(&dir.join("desktop-theme.toml")),
    );
    cx.set_global(themes);
    apply(preset, cx);
}

pub fn apply(preset: Preset, cx: &mut App) {
    cx.global_mut::<Themes>().selected = preset;
    let typography = crate::typography::current(cx).clone();
    let c = colors(cx);
    let r = radius(cx);
    match preset {
        Preset::Ferra => yummy_gpui::theme::install(cx),
        Preset::Dark => Theme::change(ThemeMode::Dark, None, cx),
        Preset::Light => Theme::change(ThemeMode::Light, None, cx),
    }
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
        t.radius = px(r.sm.into());
        t.radius_lg = px(r.lg.into());
        typography.set_theme(t);
    });
    invalidate_markdown_style(cx);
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
