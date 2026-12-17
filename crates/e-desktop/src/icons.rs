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
    Ban,
    Check,
    ChevronDown,
    ChevronRight,
    CircleAlert,
    CircleCheck,
    Close,
    Copy,
    Ellipsis,
    EyeOff,
    File,
    Folder,
    FolderOpen,
    GitBranch,
    Globe,
    Hourglass,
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
    Square,
    Terminal,
    TextCursor,
    Trash,
    TriangleAlert,
);
