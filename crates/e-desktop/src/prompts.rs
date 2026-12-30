use e_runtime::prompt::{Edit, PromptRegistry, Provider, Section, Settings};
use yummy_gpui::kit::{
    component::input::{InputEvent, TextareaState},
    *,
};

pub const IMAGE: &str = "When presenting generated or modified images, use Markdown image syntax like `![description](output/image.png)` \
     with an absolute or workspace-relative local path for inline preview. Wrap paths containing spaces in angle brackets. \
     When showing or explaining online content, you may embed relevant images from trusted sources using direct HTTPS URLs \
     in Markdown image syntax. Automatic loading can expose the user's IP address to the image host. \
     Never use suspicious or unverified links, tracking URLs, or URLs containing private data.\n\
     To deliver a file already written in the local workspace, put a Markdown link with the title \"attachment\" \
     in its own paragraph, for example `[report.md](output/report.md \"attachment\")`. Use a workspace-relative path. \
     Keep ordinary references as links without that title. This references the file; it does not upload or copy it.";
pub const CHART: &str = "When a visual would help the user understand better than text alone, proactively call `e_svg` for guidance and draw it in a fenced `svg graph` block. \
     For simple charts, use a fenced `echart` block with Vega-Lite subset JSON, not Apache ECharts. \
     Use inline data.values and mark bar/line/area with encoding.x.field (unique categories in row order) \
     and y.field (numbers), or arc with color.field and theta.field. Use nonnegative values for area and pie. \
     Provide final single-series data without transforms, aggregation, scales or URLs.";

pub fn publish(settings: &Settings) -> Result<Vec<Section>, &'static str> {
    PromptRegistry::frontend(
        settings,
        &[
            &Provider("desktop.image", |_| true, |_| IMAGE.into()),
            &Provider("desktop.chart", |c| c.config.chart, |_| CHART.into()),
            &Provider(
                "desktop.custom",
                |_| true,
                |c| c.config.desktop.as_str().into(),
            ),
        ],
    )
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Change {
    Text,
    Enabled,
    Delegation,
    Background,
    Chart,
}

pub struct Editor {
    pub fields: [Entity<TextareaState>; 2],
    pub saved: Option<Settings>,
    pub error: Option<String>,
    pub pending: Option<Change>,
    pub discard: bool,
    pub preview: bool,
}

impl Editor {
    pub fn new(w: &mut Window, cx: &mut Context<crate::desktop::Desktop>) -> Self {
        let fields = std::array::from_fn(|_| {
            let field = cx.new(|cx| TextareaState::new(w, cx).auto_grow(3, 7));
            cx.subscribe(&field, |_, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    cx.notify();
                }
            })
            .detach();
            field
        });
        Self {
            fields,
            saved: None,
            error: None,
            pending: None,
            discard: false,
            preview: false,
        }
    }
    pub fn load(&mut self, result: Result<Settings, String>, w: &mut Window, cx: &mut App) {
        let pending = self.pending.take();
        match result {
            Err(e) => self.error = Some(e),
            Ok(saved) => {
                if pending.is_none() {
                    for (field, value) in self.fields.iter().zip([&saved.common, &saved.desktop]) {
                        field.update(cx, |f, cx| f.set_value(value.clone(), w, cx));
                    }
                }
                self.error = None;
                self.saved = Some(saved);
            }
        }
    }
    pub fn dirty(&self, cx: &App) -> bool {
        self.saved.as_ref().is_some_and(|s| {
            self.fields[0].read(cx).value().as_str() != s.common
                || self.fields[1].read(cx).value().as_str() != s.desktop
        })
    }
    pub fn edit(&self, change: Change, cx: &App) -> Result<Edit, &'static str> {
        let before = self.saved.clone().ok_or("Prompt settings not loaded")?;
        let mut after = before.clone();
        match change {
            Change::Text => {
                after.common = self.fields[0].read(cx).value().to_string();
                after.desktop = self.fields[1].read(cx).value().to_string();
            }
            Change::Enabled => after.enabled = !before.enabled,
            Change::Delegation => after.delegation = !before.delegation,
            Change::Background => after.background = !before.background,
            Change::Chart => after.chart = !before.chart,
        }
        after.validate()?;
        let sections = publish(&after)?;
        Ok(Edit {
            before,
            after,
            sections,
        })
    }
}
