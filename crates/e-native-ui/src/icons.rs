use yummy_gpui::kit::{SharedString, assets};

#[cfg(feature = "lucide-catalog")]
#[allow(clippy::disallowed_types)]
pub fn lucide_path(name: &str) -> Option<SharedString> {
    use std::{collections::HashMap, sync::LazyLock};
    static PATHS: LazyLock<HashMap<String, SharedString>> = LazyLock::new(|| {
        assets::IconName::ALL
            .iter()
            .map(|icon| {
                let path = icon.path();
                let name = path
                    .trim_start_matches("icons/")
                    .trim_end_matches(".svg")
                    .to_owned();
                (name, path)
            })
            .collect()
    });
    PATHS.get(name).cloned()
}

macro_rules! define_icons {
    ($($name:ident),+ $(,)?; $($custom:ident => $path:literal),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Glyph {
            $($name,)+
            $($custom),+
        }

        impl assets::IconNamed for Glyph {
            #[allow(clippy::disallowed_types)]
            fn path(self) -> SharedString {
                match self {
                    $(Self::$name => assets::IconName::$name.path(),)+
                    $(Self::$custom => $path.into()),+
                }
            }
        }

        assets::icon_assets!(pub(super) NativeIcons, [$($name),+]);

        pub(super) const CUSTOM_ICONS: &[(&str, &[u8])] = &[
            $(($path, include_bytes!(concat!("../assets/", $path)))),+
        ];
    };
}

define_icons!(
    ArrowDown,
    ArrowLeft,
    ArrowUp,
    Asterisk,
    Ban,
    BookOpen,
    Bot,
    ChartNoAxesColumn,
    Check,
    ChevronDown,
    ChevronRight,
    ChevronUp,
    Circle,
    CircleAlert,
    CircleCheck,
    ClipboardPaste,
    Close,
    Code,
    Columns2,
    Copy,
    Cpu,
    Ellipsis,
    Eye,
    EyeOff,
    File,
    FileText,
    Folder,
    FolderOpen,
    GalleryVerticalEnd,
    GitBranch,
    Globe,
    Hourglass,
    Image,
    Info,
    Keyboard,
    Link,
    LoaderCircle,
    Maximize,
    MessageSquare,
    Mic,
    Minimize,
    Minus,
    Monitor,
    MonitorSmartphone,
    MonitorUp,
    MousePointerClick,
    Palette,
    PanelLeft,
    PanelRight,
    PanelTop,
    Pause,
    Pencil,
    Plus,
    Quote,
    Radar,
    Redo2,
    RefreshCw,
    RotateCcw,
    RotateCcwClock,
    Rows2,
    Save,
    Scissors,
    Search,
    Settings,
    Settings2,
    Sigma,
    Square,
    SquareTerminal,
    Table,
    Terminal,
    TextCursor,
    Trash,
    TriangleAlert,
    Undo2,
    Unplug,
    Workflow,
    Zap;
    Todo => "conversation-todo.svg",
    Brain => "brain.svg",
    FilePenLine => "file-pen-line.svg",
    TestTubeDiagonal => "test-tube-diagonal.svg",
    Wrench => "wrench.svg",
);
