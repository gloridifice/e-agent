use yummy_gpui::kit::{SharedString, assets};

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
    AppWindow,
    ArrowDown,
    ArrowLeft,
    ArrowUp,
    ArrowUpRight,
    Asterisk,
    AudioLines,
    Ban,
    BookOpen,
    Bot,
    ChartColumn,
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
    Cloud,
    Code,
    Columns2,
    Copy,
    Cpu,
    Download,
    Ellipsis,
    Eye,
    EyeOff,
    File,
    FileText,
    Folder,
    FolderOpen,
    GalleryVerticalEnd,
    Gauge,
    GitBranch,
    Globe,
    Hourglass,
    Image,
    Info,
    Keyboard,
    Layers,
    Link,
    List,
    ListCollapse,
    ListTree,
    LoaderCircle,
    Lock,
    Maximize,
    MessageSquare,
    MessagesSquare,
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
    Paperclip,
    Pause,
    Pencil,
    Plus,
    Quote,
    Radar,
    Redo2,
    RefreshCw,
    RotateCcw,
    RotateCcwClock,
    RotateCw,
    Rows2,
    Save,
    Scissors,
    Search,
    Settings,
    Settings2,
    ShieldCheck,
    Sigma,
    SlidersHorizontal,
    Sparkles,
    Square,
    SquareTerminal,
    Table,
    Terminal,
    TextAlignStart,
    TextCursor,
    Trash,
    TriangleAlert,
    Type,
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
