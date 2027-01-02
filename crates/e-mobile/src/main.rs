#[cfg(target_os = "ios")]
mod app;
#[cfg(target_os = "ios")]
mod client;
#[cfg(target_os = "ios")]
mod picker;

#[cfg(not(target_os = "ios"))]
fn main() {
    eprintln!("Build e-mobile with tools/mobile/ios.py for iOS");
}

#[cfg(target_os = "ios")]
fn main() {
    use e_native_ui::{NativeAssets, theme, typography};
    use yummy_gpui::kit::*;
    Application::with_platform(gpui_ios::current_platform(false))
        .with_assets(NativeAssets)
        .run(|cx| {
            yummy_gpui::kit::init(cx);
            typography::register_fonts(cx).expect("load bundled fonts");
            cx.text_system()
                .add_fonts(vec![std::borrow::Cow::Borrowed(include_bytes!(
                    "../assets/RobotoCondensed.ttf"
                ))])
                .expect("load Roboto Condensed");
            let mut fonts = cx.text_system().all_font_names();
            fonts.extend(["Inter".into(), "JetBrains Mono".into()]);
            typography::Typography::default().install(&fonts, cx);
            theme::Themes::default().install(theme::Preset::Ferra, cx);
            cx.set_global(e_native_ui::components::copy::CopyText::clipboard());
            cx.set_global(e_native_ui::content::Labels {
                code: || "Code",
                copy_code: || "Copy code",
                copy_table: || "Copy table",
                copy_formula: || "Copy formula",
                copy_chart: || "Copy chart",
                copy_mermaid: || "Copy diagram",
                copy_svg: || "Copy SVG source",
                show_source: || "Show source",
                show_graph: || "Show graph",
                truncated: || "Truncated",
                image_unavailable: || "Image unavailable",
            });
            gpui_ios::ios::set_status_bar_style(gpui_ios::StatusBarContentStyle::Light);
            yummy_gpui::kit::open_window(WindowOptions::default(), cx, |window, cx| {
                cx.new(|cx| app::Mobile::new(window, cx))
            })
            .expect("open e Mobile");
            cx.activate(true);
        });
}
