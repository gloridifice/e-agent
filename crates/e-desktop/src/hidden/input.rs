use super::tick;
use anyhow::{Result, ensure};
use serde::Deserialize;
use yummy_gpui::kit::*;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Click {
    x: u32,
    y: u32,
    #[serde(default)]
    button: Button,
    #[serde(default = "single_click")]
    count: u8,
    #[serde(default, with = "ClickModifiers")]
    modifiers: Modifiers,
}

// GPUI's own deserializer silently drops unknown modifier names.
#[derive(Default, Deserialize)]
#[serde(remote = "Modifiers", default, deny_unknown_fields)]
struct ClickModifiers {
    #[serde(alias = "ctrl")]
    control: bool,
    alt: bool,
    shift: bool,
    platform: bool,
    function: bool,
}

fn single_click() -> u8 {
    1
}

#[derive(Default, Deserialize)]
#[serde(rename_all = "lowercase")]
enum Button {
    #[default]
    Left,
    Right,
    Middle,
}

fn position(w: &Window, x: u32, y: u32) -> Result<Point<Pixels>> {
    let p = point(
        px(x as f32 / w.scale_factor()),
        px(y as f32 / w.scale_factor()),
    );
    let size = w.viewport_size();
    ensure!(
        p.x < size.width && p.y < size.height,
        "point outside the screenshot"
    );
    Ok(p)
}

fn emit(w: &mut Window, cx: &mut App, event: impl InputEvent) {
    w.dispatch_event(event.to_platform_input(), cx);
}

fn move_to(
    w: &mut Window,
    cx: &mut App,
    position: Point<Pixels>,
    pressed_button: Option<MouseButton>,
) {
    emit(
        w,
        cx,
        MouseMoveEvent {
            position,
            pressed_button,
            modifiers: Modifiers::default(),
        },
    );
}

pub(super) fn reset(w: &mut Window, cx: &mut App) {
    // GPUI samples the physical cursor when creating and resizing the window.
    move_to(w, cx, point(px(-1.), px(-1.)), None);
    emit(w, cx, ModifiersChangedEvent::default());
}

pub(super) fn hover(w: &mut Window, cx: &mut App, x: u32, y: u32) -> Result<()> {
    move_to(w, cx, position(w, x, y)?, None);
    Ok(())
}

pub(super) fn click(w: &mut Window, cx: &mut App, click: Click) -> Result<()> {
    ensure!(
        (1..=3).contains(&click.count),
        "click count must be 1, 2 or 3"
    );
    let position = position(w, click.x, click.y)?;
    let button = match click.button {
        Button::Left => MouseButton::Left,
        Button::Right => MouseButton::Right,
        Button::Middle => MouseButton::Middle,
    };
    let modifiers = click.modifiers;
    move_to(w, cx, position, None);
    for click_count in 1..=usize::from(click.count) {
        emit(
            w,
            cx,
            MouseDownEvent {
                position,
                button,
                modifiers,
                click_count,
                first_mouse: false,
            },
        );
        emit(
            w,
            cx,
            MouseUpEvent {
                position,
                button,
                modifiers,
                click_count,
            },
        );
    }
    if modifiers != Modifiers::default() {
        emit(w, cx, ModifiersChangedEvent::default());
    }
    Ok(())
}

pub(super) fn scroll(w: &mut Window, cx: &mut App, x: u32, y: u32, dx: i32, dy: i32) -> Result<()> {
    let position = position(w, x, y)?;
    let scale = w.scale_factor();
    move_to(w, cx, position, None);
    emit(
        w,
        cx,
        ScrollEvent {
            position,
            delta: ScrollDelta::Pixels(point(px(dx as f32 / scale), px(dy as f32 / scale))),
            ..Default::default()
        },
    );
    Ok(())
}

pub(super) async fn drag(
    window: &mut AsyncWindowContext,
    x: u32,
    y: u32,
    to_x: u32,
    to_y: u32,
) -> Result<()> {
    let (from, to) = window.update(|w, cx| -> Result<_> {
        let from = position(w, x, y)?;
        let to = position(w, to_x, to_y)?;
        move_to(w, cx, from, None);
        emit(
            w,
            cx,
            MouseDownEvent {
                position: from,
                click_count: 1,
                ..Default::default()
            },
        );
        Ok((from, to))
    })??;
    for step in 1..=8 {
        tick(window).await?;
        let p = from + (to - from) * (step as f32 / 8.);
        window.update(|w, cx| move_to(w, cx, p, Some(MouseButton::Left)))?;
    }
    window.update(|w, cx| {
        emit(
            w,
            cx,
            MouseUpEvent {
                position: to,
                click_count: 1,
                ..Default::default()
            },
        )
    })
}

fn press(w: &mut Window, cx: &mut App, keystroke: Keystroke) -> bool {
    let handled = w.dispatch_keystroke(keystroke.clone(), cx);
    emit(w, cx, KeyUpEvent { keystroke });
    handled
}

pub(super) fn key(w: &mut Window, cx: &mut App, key: &str) -> Result<()> {
    ensure!(!key.trim().is_empty(), "empty key");
    let key = Keystroke::parse_with_os(key, cx.platform_info().os)?;
    press(w, cx, key);
    Ok(())
}

pub(super) fn text(w: &mut Window, cx: &mut App, text: String) -> Result<()> {
    ensure!(!text.is_empty(), "empty text");
    let key = Keystroke {
        key: "text".into(),
        key_char: Some(text),
        ..Default::default()
    };
    ensure!(press(w, cx, key), "no focused text input");
    Ok(())
}
