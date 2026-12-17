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

        assets::icon_assets!(pub(super) DesktopIcons, [$($name),+]);
    };
}

define_icons!(
    ArrowDown,
    ArrowUp,
    Asterisk,
    Ban,
    BookOpen,
    Bot,
    Check,
    ChevronDown,
    ChevronRight,
    CircleAlert,
    CircleCheck,
    Close,
    Copy,
    Cpu,
    Ellipsis,
    EyeOff,
    File,
    FileText,
    Folder,
    FolderOpen,
    GalleryVerticalEnd,
    GitBranch,
    Globe,
    Hourglass,
    Info,
    Keyboard,
    LoaderCircle,
    Maximize,
    Mic,
    Minimize,
    Minus,
    Palette,
    PanelLeft,
    PanelRight,
    Pencil,
    Plus,
    RefreshCw,
    RotateCcw,
    Search,
    Settings,
    Settings2,
    Square,
    SquareTerminal,
    Terminal,
    TextCursor,
    Trash,
    TriangleAlert,
);
