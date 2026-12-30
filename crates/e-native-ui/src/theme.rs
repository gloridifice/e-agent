use anyhow::{Context as _, ensure};
use serde::{Deserialize, Serialize};
use std::cell::OnceCell;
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

pub struct Themes {
    markdown: OnceCell<base::TextViewStyle>,
    selected: Preset,
    ferra: ThemeValues,
    dark: ThemeValues,
    light: ThemeValues,
    light_control_fill: u32,
}

impl Default for Themes {
    fn default() -> Self {
        Self::new("").expect("embedded native themes")
    }
}

impl Themes {
    pub fn install(self, preset: Preset, cx: &mut App) {
        cx.set_global(self);
        apply(preset, cx);
    }

    pub fn new(source: &str) -> anyhow::Result<Self> {
        Self::with_daylight(None, source)
    }

    pub fn with_daylight(palette: Option<&str>, source: &str) -> anyhow::Result<Self> {
        let light = parse(
            include_str!("../assets/themes/light.toml"),
            &[palette.unwrap_or_default(), source],
        )?;
        // Daylight uses activity as readable ink, not an opaque selection background.
        let light_control_fill = if palette.is_some() {
            light.colors.active
        } else {
            light.colors.activity
        };
        Ok(Self {
            markdown: OnceCell::new(),
            selected: Preset::default(),
            ferra: parse(include_str!("../assets/themes/ferra.toml"), &[source])?,
            dark: parse(include_str!("../assets/themes/dark.toml"), &[source])?,
            light,
            light_control_fill,
        })
    }

    pub fn get(&self, preset: Preset) -> &ThemeValues {
        match preset {
            Preset::Ferra => &self.ferra,
            Preset::Dark => &self.dark,
            Preset::Light => &self.light,
        }
    }
}

#[derive(Deserialize)]
pub struct ThemeValues {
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

impl Colors {
    pub fn svg_roles(self) -> [(&'static str, u32); 10] {
        [
            ("background", self.panel),
            ("surface", self.surface),
            ("border", self.border),
            ("text", self.message),
            ("text-secondary", self.message_secondary),
            ("accent", self.accent),
            ("link", self.link),
            ("success", self.success),
            ("warning", self.warning),
            ("error", self.error),
        ]
    }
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

pub fn control_selection(cx: &App) -> u32 {
    let themes = cx.global::<Themes>();
    match themes.selected {
        Preset::Light => themes.light_control_fill,
        preset => themes.get(preset).colors.activity,
    }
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
            .bg(transparent_black());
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

fn overlay(theme: &mut toml::Table, source: &str) -> anyhow::Result<()> {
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
    Ok(())
}

fn parse(base: &str, sources: &[&str]) -> anyhow::Result<ThemeValues> {
    let mut theme: toml::Table = toml::from_str(base)?;
    for source in sources {
        overlay(&mut theme, source)?;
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
