use yummy_gpui::kit::{SharedString, assets};

macro_rules! define_icons {
    ($($name:ident),+ $(,)?) => {
        #[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
        pub enum Glyph {
            $($name),+
        }

        impl assets::IconNamed for Glyph {
            #[allow(clippy::disallowed_types)]
            fn path(self) -> SharedString {
                match self {
                    $(Self::$name => assets::IconName::$name.path()),+
                }
            }
        }

        assets::icon_assets!(pub(super) NativeIcons, [$($name),+]);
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
    Zap,
);
