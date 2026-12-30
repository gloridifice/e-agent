//! Install `Labels` and `components::copy::CopyText` on the GPUI app.
//! Keep copy sources separate from display text.
pub mod activity;
pub mod code;
pub mod rich;

mod chart;
mod fence;
mod graphics;
mod svg;

use crate::typography::{mono, mono_font, text as type_size};
use crate::{Glyph, components::copy as controls};
use std::sync::Arc;
use yummy_gpui::kit::{
    component::{h_flex, v_flex},
    prelude::FluentBuilder,
    *,
};

/// Function pointers resolve labels at render time, including on retained controls.
pub struct Labels {
    pub code: fn() -> &'static str,
    pub copy_code: fn() -> &'static str,
    pub copy_table: fn() -> &'static str,
    pub copy_formula: fn() -> &'static str,
    pub copy_chart: fn() -> &'static str,
    pub copy_mermaid: fn() -> &'static str,
    pub copy_svg: fn() -> &'static str,
    pub show_source: fn() -> &'static str,
    pub show_graph: fn() -> &'static str,
    pub truncated: fn() -> &'static str,
    pub image_unavailable: fn() -> &'static str,
}

impl Global for Labels {}
