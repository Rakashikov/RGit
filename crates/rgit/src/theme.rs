//! Design tokens. The rules behind them are in `docs/design.md`.
//!
//! This is the only file that may contain raw colours, font names and pixel sizes.

use std::{borrow::Cow, cell::RefCell, ops::Range, sync::Arc};

use gpui_kit::{
    Anchor, App, Background, Bounds, DisplayId, FontFeatures, Hsla, Pixels, SharedString, Size,
    TextRun, Window, WindowBounds,
    component::{ActiveTheme as _, Theme, ThemeMode},
    font, hsla, pattern_slash, point, px, rgb, rgba, size,
};

use serde::{Deserialize, Serialize};

use crate::{ansi::Ink, state::WindowPlace, syntax::Token};

pub const FONT: &str = "Geist";
pub const REGULAR_FACE: &[u8] = include_bytes!("../assets/fonts/Geist-Regular.ttf");
pub const STRONG_FACE: &[u8] = include_bytes!("../assets/fonts/Geist-SemiBold.ttf");
pub const FONT_MONO: &str = "Geist Mono";

pub const LANE_WIDTH: Pixels = px(20.);
pub const NODE_RADIUS: Pixels = px(4.);
/// Where words will stand as soon as they were read.
pub const LOADING_BAR: Pixels = px(8.);
pub const LOADING_WIDTH: Pixels = px(520.);
pub const LINE_WIDTH: Pixels = px(2.);
pub const DASHES: [Pixels; 2] = [px(3.), px(3.)];
pub const LAYER_WIDTH: Pixels = px(160.);
pub const LAYER_HEIGHT: Pixels = px(70.);
/// What the layers try to fill, from the first to the last.
pub const LAYERS_HEIGHT: Pixels = px(210.);
pub const LAYER_STEP: Pixels = px(25.);
/// A branch of a stack: its row, and in it the plate with what is free above and beside it.
pub const FLOOR_HEIGHT: Pixels = px(104.);
pub const FLOOR_TEXT: Pixels = px(276.);
pub const FLOOR_TEXT_TOP: Pixels = px(20.);
/// The page of a stack needs so much. With less than `PLATES_FROM` the plates are smaller.
pub const STACK_WIDTH: Range<Pixels> = px(320.)..px(4000.);
pub const PLATES_FROM: Pixels = px(560.);
pub const SMALL_PLATE: f32 = 0.42;
pub const PLATE_LEFT: Pixels = px(28.);
pub const PLATE_TOP: Pixels = px(10.);
pub const PLATE_WIDTH: Pixels = px(200.);
pub const PLATE_HEIGHT: Pixels = px(84.);
pub const PLATE_LINE: Pixels = px(1.5);
/// How far a branch sticks out that stands on an old version.
pub const PLATE_SHIFT: Pixels = px(34.);
/// Two lines about the state of the stack.
pub const STACK_NOTE_HEIGHT: Pixels = px(42.);
/// Beside the stack: what the chosen branch adds.
pub const ADDED_WIDTH: Pixels = px(430.);
pub const ADDED_RANGE: Range<Pixels> = px(260.)..px(900.);
/// The files there, with the code below them.
pub const ADDED_FILES_HEIGHT: Pixels = px(380.);
/// The dots of the branches in the list of stacks.
pub const STACK_DOT: Pixels = px(4.);
pub const LAYER_NAME_HEIGHT: Pixels = px(20.);
pub const LAYER_LEAD: Pixels = px(16.);
pub const PANORAMA_STEP: Pixels = px(11.6);
pub const PANORAMA_MIN: Pixels = px(1.5);
pub const PANORAMA_MAX: Pixels = px(90.);
/// The height of an arc over the one below it.
pub const PANORAMA_LANE: Pixels = px(74.);
pub const PANORAMA_TEXT: Pixels = px(13.);
/// What stays free above the highest arc, for the card.
pub const PANORAMA_MARGIN: Pixels = px(110.);
/// Where the line of the current branch runs, as a part of the height.
pub const PANORAMA_BASE: f32 = 0.645;
pub const PREVIEW_BASE: f32 = 0.86;
pub const VEIL: f32 = 0.09;
/// Marks on the line of commits that wait for a push, and the space between them.
pub const WAITING: [Pixels; 2] = [px(3.), px(11.)];
pub const MONTH_GAP: Pixels = px(90.);
pub const STRIP_HEIGHT: Pixels = px(54.);
pub const CHIP_HEIGHT: Pixels = px(20.);
pub const CARD_WIDTH: Pixels = px(680.);
/// The hint beside the card needs a window at least this wide.
pub const HINT_FROM: Pixels = px(1120.);
pub const DIALOG_WIDTH: Pixels = px(520.);
/// The settings: sections on the left, one of them on the right. Their size does not change with
/// what is in them.
pub const SETTINGS_HEIGHT: Pixels = px(470.);
pub const SETTINGS_NAV_WIDTH: Pixels = px(148.);
/// What is free on both sides of a name in it.
pub const NAV_PADDING: Pixels = px(20.);
pub const SETTING_HEIGHT: Pixels = px(52.);
/// The dialog to connect an account. All its steps have one height.
pub const CONNECT_HEIGHT: Pixels = px(352.);
pub const SERVICE_HEIGHT: Pixels = px(54.);
pub const SERVICE_ICON: Pixels = px(20.);
pub const SMALL_SIGN: Pixels = px(14.);
pub const PREVIEW_HEIGHT: Pixels = px(116.);
pub const LOGO_SIZE: Pixels = px(18.);
/// The sign while the window opens, the light of the wave, and the tip of a branch.
pub const INTRO_LOGO: Pixels = px(150.);
pub const INTRO_LIGHT: Pixels = px(130.);
pub const INTRO_TIP: Pixels = px(2.5);
pub const BIG_LOGO_SIZE: Pixels = px(104.);
pub const ABOUT_STAGE: Pixels = px(168.);
pub const ABOUT_WIDTH: Pixels = px(440.);
pub const REPORT_HEIGHT: Pixels = px(340.);
pub const CODE_SIZE_WIDTH: Pixels = px(48.);
pub const AUTHOR_CHIP_WIDTH: Pixels = px(180.);
pub const WIDE_DIALOG_WIDTH: Pixels = px(760.);
pub const HISTORY_DIALOG_WIDTH: Pixels = px(860.);
pub const HISTORY_DIALOG_HEIGHT: Pixels = px(560.);
/// Splitting changes into commits: a commit, the way to the next one, and the line above them.
pub const SPLIT_WIDTH: Pixels = px(290.);
pub const SPLIT_NEW_WIDTH: Pixels = px(130.);
pub const SPLIT_GAP: Pixels = px(12.);
pub const SPLIT_NODE_HEIGHT: Pixels = px(30.);
pub const SPLIT_NODE_LEFT: Pixels = px(18.);
pub const SPLIT_PREVIEW_HEIGHT: Pixels = px(230.);
/// Lost commits: two lines of text in a row, beside what the chosen one has changed.
pub const LOST_ROW_HEIGHT: Pixels = px(46.);
/// The search above the log of a job.
pub const LOG_SEARCH_WIDTH: Pixels = px(210.);
/// The map of a pipeline: the commit it starts from, then a column for jobs side by side, each with the
/// gap where their lines fork.
pub const MAP_START: Pixels = px(24.);
pub const MAP_COLUMN_WIDTH: Pixels = px(168.);
pub const MAP_COLUMN_MAX: Pixels = px(290.);
pub const MAP_GAP: Pixels = px(40.);
pub const MAP_ROW_HEIGHT: Pixels = px(34.);
pub const MAP_PILL_HEIGHT: Pixels = px(26.);
pub const MAP_LIGHT: Pixels = px(12.);
pub const MAP_SWEEP: Pixels = px(80.);
/// The last runs as bars above their list.
pub const PULSE_HEIGHT: Pixels = px(44.);
pub const PULSE_BAR_WIDTH: Pixels = px(12.);
pub const LOG_FOLD_WIDTH: Pixels = px(18.);
/// Beside the letters of a log: where it folds, and the scroll bar.
pub const LOG_EDGE: Pixels = px(48.);
/// Something broke behind a tab of the bar.
pub const ALERT_SIZE: Pixels = px(7.);
pub const LOST_LIST_WIDTH: Pixels = px(330.);
pub const COMMAND_DETAILS_HEIGHT: Pixels = px(168.);
/// The terminal: what stands left and right of its text, and the line to type in.
pub const TERMINAL_INDENT: Pixels = px(14.);
pub const TERMINAL_EDGE: Pixels = px(16.);
pub const TERMINAL_LINE_HEIGHT: Pixels = px(42.);
pub const TERMINAL_HEIGHT: Pixels = px(290.);
pub const TERMINAL_RANGE: Range<Pixels> = px(140.)..px(1200.);
pub const LIST_HEIGHT: Pixels = px(420.);
pub const START_WIDTH: Pixels = px(440.);
pub const RECENT_HEIGHT: Pixels = px(54.);
pub const TAB_WIDTH: Pixels = px(164.);
/// The white edge of a selected row.
pub const MARK_WIDTH: Pixels = px(2.);
/// The grid fades out beside the graph.
pub const FIELD_EDGE: Pixels = px(70.);
/// How far new content comes in from the side.
pub const ENTRY: Pixels = px(12.);
/// Over this distance the grid gets fainter.
pub const FIELD_FADE: Pixels = px(90.);
/// How far the ring around a new commit goes.
pub const WAVE_RADIUS: Pixels = px(70.);
/// The lights of the lively animations.
pub const SPARK_RADIUS: Pixels = px(2.1);
pub const SWEEP_WIDTH: Pixels = px(420.);
pub const EDGE_DEPTH: Pixels = px(90.);
pub const AURORA_RADIUS: Pixels = px(210.);
/// How far one light on a branch is behind the other, and how long it is.
pub const COMET_GAP: Pixels = px(230.);
pub const COMET_LENGTH: Pixels = px(54.);
/// The head of commits on their way to the server.
pub const CHARGE_RADIUS: Pixels = px(2.5);
/// From these distances between commits the overview has names, days and, below, bars.
pub const NAMES_FROM: Pixels = px(7.);
pub const DAYS_FROM: Pixels = px(26.);
pub const BARS_UNTIL: Pixels = px(7.5);
pub const BARS_FADE: Pixels = px(2.5);
/// How far below the horizon the nearest commit of the flight is.
pub const FLIGHT_DEPTH: Pixels = px(225.);
/// From these widths the list has room for the hash and for the author.
pub const HASH_FROM: Pixels = px(620.);
pub const AUTHOR_FROM: Pixels = px(500.);
/// From this width of the window there is room for the layers.
pub const LAYERS_FROM: Pixels = px(1000.);
/// In a narrow window the search button shrinks to this.
pub const SEARCH_MIN_WIDTH: Pixels = px(88.);
/// The bar of a file in conflict, and its button that leads on.
pub const MERGE_HEADER: Pixels = px(46.);
pub const RESOLVE_WIDTH: Pixels = px(124.);
/// How much of that page both versions take. The rest is the result.
pub const VERSIONS_PART: f32 = 0.54;
/// Beside them: the whole file at a glance.
pub const STRIP_WIDTH: Pixels = px(12.);
/// Labels beside the fields of a form.
pub const LABEL_WIDTH: Pixels = px(56.);
pub const HAIRLINE: Pixels = px(1.);
/// Charts: the room for numbers on the left and for dates below.
pub const AXIS_WIDTH: Pixels = px(40.);
pub const AXIS_HEIGHT: Pixels = px(22.);
pub const DATE_WIDTH: Pixels = px(76.);
pub const DAY_NAME_WIDTH: Pixels = px(34.);
pub const CHART_HEIGHT: Pixels = px(200.);
pub const SMALL_CHART_HEIGHT: Pixels = px(168.);
/// A day in the calendar, with the space to the next one.
pub const CELL_MOST: Pixels = px(18.);
pub const BAR_MOST: Pixels = px(24.);
pub const BAR_HEIGHT: Pixels = px(6.);
pub const TREND_WIDTH: Pixels = px(120.);
pub const PERSON_LINES_WIDTH: Pixels = px(130.);
pub const RANK_WIDTH: Pixels = px(48.);
pub const TILE_WIDTH: Pixels = px(120.);
/// The number a tile is about.
pub const FIGURE: Pixels = px(26.);
/// Two of them stand side by side in one tile.
pub const LINES_TILE_WIDTH: Pixels = px(190.);
/// From these widths the page of the summary has two charts side by side, and all columns about
/// people.
pub const TWO_CHARTS_FROM: Pixels = px(720.);
pub const ALL_COLUMNS_FROM: Pixels = px(940.);
pub const DOT_SIZE: Pixels = px(1.);
/// The light around a line: how wide, and how much of its colour.
pub const GLOW_WIDTH: Pixels = px(8.);
pub const GLOW: f32 = 0.15;
pub const MAP_WIDTH: Pixels = px(44.);
pub const MAP_LINE: Pixels = px(2.);
pub const MAP_LANES: u16 = 7;
/// The graph below the files: its lanes, the space below the first one, and its dots.
pub const TIMELINE_LANES: u16 = 5;
pub const TIMELINE_LANE: Pixels = px(7.);
pub const TIMELINE_BASE: Pixels = px(15.);
pub const TIMELINE_DOT: Pixels = px(2.5);
pub const TIMELINE_MARK: Pixels = px(8.);
pub const TIMELINE_LABEL: Pixels = px(92.);
/// Lanes past this one are cut off, so a tangled history leaves room for the messages.
pub const MAX_LANES: u16 = 14;

/// The list of steps beside Undo.
pub const STEPS_WIDTH: Pixels = px(260.);
pub const STEPS_HEIGHT: Pixels = px(420.);

/// The bar with the screens. Its items are squares.
pub const RAIL_WIDTH: Pixels = px(48.);
pub const BADGE_HEIGHT: Pixels = px(15.);
pub const BADGE_TEXT: Pixels = px(10.);
pub const BADGE_EDGE: Pixels = px(6.);
pub const SIDEBAR_WIDTH: Pixels = px(232.);
pub const SIDEBAR_RANGE: Range<Pixels> = px(160.)..px(420.);
pub const CHIP_RADIUS: Pixels = px(4.);
/// Fits the menus of `actions::init`. The menu bar scrolls, so it has no width of its own.
pub const MENU_BAR_WIDTH: Pixels = px(424.);
pub const TOOLBAR_HEIGHT: Pixels = px(46.);
pub const HEADER_HEIGHT: Pixels = px(36.);
/// Buttons and fields of a form.
pub const CONTROL_HEIGHT: Pixels = px(32.);
/// Fields inside a header.
pub const FILTER_HEIGHT: Pixels = px(26.);
pub const ICON_BUTTON: Pixels = px(28.);
pub const SEGMENT_HEIGHT: Pixels = px(22.);
/// Several lines of text in a dialog.
pub const WORDS_HEIGHT: Pixels = px(116.);
pub const DESCRIPTION_HEIGHT: Pixels = px(58.);
/// Fits "Commit all 999 files": the button beside it stays where it is.
pub const COMMIT_WIDTH: Pixels = px(172.);
pub const SEARCH_WIDTH: Pixels = px(308.);
pub const TITLE_BAR_HEIGHT: Pixels = px(38.);
/// The longest text in the status bar besides the command.
pub const STATUS_NOTE_WIDTH: Pixels = px(420.);
pub const STATUS_BAR_HEIGHT: Pixels = px(26.);
/// Notes beside the text. The text itself is `text_sm`.
pub const SMALL_TEXT: Pixels = px(12.);
pub const AUTHOR_WIDTH: Pixels = px(110.);
pub const HASH_WIDTH: Pixels = px(58.);
pub const AGE_WIDTH: Pixels = px(76.);
pub const LINE_NUMBER_WIDTH: Pixels = px(44.);
/// Between the line number and the code: plus, minus or nothing.
pub const SIGN_WIDTH: Pixels = px(20.);
/// A remark between the lines.
pub const TALK_WIDTH: Pixels = px(660.);
/// The line between two versions of a picture, and what it is moved by.
pub const CURTAIN_WIDTH: Pixels = px(2.);
pub const CURTAIN_GRIP: Size<Pixels> = Size {
    width: px(8.),
    height: px(36.),
};
/// Smaller pictures grow to about this many pixels.
pub const SMALL_PICTURE: f32 = 256.;
/// What transparent places of a picture show.
pub const PICTURE_SQUARE: f32 = 8.;
/// Free space behind the longest line.
pub const CODE_END: Pixels = px(16.);
/// The place of the bar that scrolls code to the side.
pub const SIDE_BAR_HEIGHT: Pixels = px(14.);
/// The list of definitions or usages.
pub const CHOICES_WIDTH: Pixels = px(560.);
/// Below a name that leads somewhere.
pub const UNDERLINE: Pixels = px(1.);
pub const BLAME_WIDTH: Pixels = px(300.);
pub const STAGE_WIDTH: Pixels = px(316.);
pub const STAGE_RANGE: Range<Pixels> = px(200.)..px(520.);
pub const HISTORY_HEIGHT: Pixels = px(360.);
/// The room it has that height in.
pub const HISTORY_ROOM: Pixels = px(690.);
/// What a panel without a size of its own keeps in a small window, and the least of any panel.
pub const PANEL_REST: Pixels = px(180.);
pub const PANEL_LEAST: Pixels = px(100.);
/// The list of staged files on the page with the uncommitted changes.
pub const STAGED_HEIGHT: Pixels = px(250.);
pub const STAGED_RANGE: Range<Pixels> = px(100.)..px(700.);
/// One level deeper in a tree of files, and the line that leads down there.
pub const TREE_INDENT: Pixels = px(16.);
pub const TREE_GUIDE: Pixels = px(7.);
pub const SIZE_WIDTH: Pixels = px(60.);
pub const FILES_WIDTH: Pixels = px(320.);
pub const FILES_RANGE: Range<Pixels> = px(220.)..px(620.);

const TEXT: u32 = 0xeceff4;
const TEXT_DIM: u32 = 0x939aa8;
const PICTURE_BACK: u32 = 0x5b616d;
const PICTURE_SQUARES: u32 = 0x696f7c;
const LINE: u32 = 0xdfe8ff17;
const LINE_STRONG: u32 = 0xdfe8ff2b;
const TRANSPARENT: u32 = 0x0000_0000;
const HOVER: u32 = 0xdfe8ff0f;
const SELECTED: u32 = 0xdfe8ff24;
const REMOVED: u32 = 0xff8b7d;
const ADDED: u32 = 0x7ee2a8;
/// The accent is one of them, the branches share the rest: no two meanings have one colour.
const BRANCHES: [u32; 6] = [0x6fd6ff, 0xf0c274, 0xa897ff, 0xe39be8, 0x7f9dff, 0xc5cbd6];

/// Like a text marker. Nothing else has this colour.
const AUTHOR: u32 = 0xfff07a;

const CODE_COMMENT: u32 = 0x7d8594;
const CODE_TEXT: u32 = 0xe8c98d;
const CODE_NUMBER: u32 = 0xe6b17e;
const CODE_KEYWORD: u32 = 0x8fc8ff;
const CODE_TYPE: u32 = 0xc3b5ff;
const CODE_CALL: u32 = 0xeceff4;

/// What people choose about the look, in the settings.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    pub accent: Accent,
    pub tone: Tone,
    pub text: TextSize,
    /// Lower rows: more commits and files on the screen.
    pub is_compact: bool,
    /// The grid behind the graph.
    pub has_grid: bool,
    pub shows_sidebar: bool,
    pub shows_layers: bool,
    /// The narrow strip with the whole history.
    pub shows_map: bool,
    /// `None` is the font that comes with RGit.
    pub code_font: Option<String>,
    /// In pixels.
    pub code_size: u8,
}

impl Default for Look {
    fn default() -> Self {
        Self {
            accent: Accent::Ice,
            tone: Tone::Black,
            text: TextSize::Normal,
            is_compact: false,
            has_grid: true,
            shows_sidebar: true,
            shows_layers: true,
            shows_map: true,
            code_font: None,
            code_size: 12,
        }
    }
}

/// The colour of the current branch, the main action, checkboxes and links.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Accent {
    Ice,
    Amber,
    Violet,
    Rose,
    Blue,
    Silver,
}

impl Accent {
    /// In the order of `BRANCHES`.
    pub const ALL: [Self; 6] = [
        Self::Ice,
        Self::Amber,
        Self::Violet,
        Self::Rose,
        Self::Blue,
        Self::Silver,
    ];

    pub fn color(self) -> Hsla {
        rgb(BRANCHES[self as usize]).into()
    }
}

/// How dark the background is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Tone {
    Black,
    Graphite,
    Midnight,
}

impl Tone {
    pub const ALL: [Self; 3] = [Self::Black, Self::Graphite, Self::Midnight];

    /// The background, what lies on it, and fields.
    fn colors(self) -> [u32; 3] {
        match self {
            Self::Black => [0x07080a, 0x14161b, 0x0e1014],
            Self::Graphite => [0x131417, 0x212328, 0x1b1c20],
            Self::Midnight => [0x080d18, 0x151d2e, 0x0f1624],
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum TextSize {
    Small,
    Normal,
    Large,
}

impl TextSize {
    pub const ALL: [Self; 3] = [Self::Small, Self::Normal, Self::Large];
}

/// The sizes code can have.
pub const CODE_SIZES: std::ops::RangeInclusive<u8> = 10..=18;

thread_local! {
    /// The look that is on the screen. Everything is drawn on one thread, and painting asks for
    /// a colour or a height many times a frame.
    static LOOK: RefCell<Look> = RefCell::default();
}

fn look<T>(read: impl FnOnce(&Look) -> T) -> T {
    LOOK.with_borrow(read)
}

fn row(comfortable: f32, compact: f32) -> Pixels {
    px(if look(|look| look.is_compact) {
        compact
    } else {
        comfortable
    })
}

/// A commit in the history.
pub fn row_height() -> Pixels {
    row(29., 24.)
}

pub fn sidebar_row_height() -> Pixels {
    row(28., 24.)
}

pub fn file_row_height() -> Pixels {
    row(28., 24.)
}

/// A line of code and the place it is in.
pub fn choice_height() -> Pixels {
    code_row_height() * 2. + px(4.)
}

/// A line of code, in proportion to its letters.
pub fn code_row_height() -> Pixels {
    px((f32::from(look(|look| look.code_size)) * 5. / 3.).round())
}

/// A line of the terminal, a little airier than code.
pub fn terminal_row_height() -> Pixels {
    px((f32::from(look(|look| look.code_size)) * 11. / 6.).round())
}

pub fn has_grid() -> bool {
    look(|look| look.has_grid)
}

/// A bigger commit is a bigger dot.
pub fn node_radius(files: u16) -> Pixels {
    px(3.2 + (f32::from(files) * 0.33).min(2.6))
}

/// The height of a commit in the overview from far away.
pub fn bar_height(files: u16) -> Pixels {
    px(8. + (f32::from(files) * 15.).min(130.))
}

/// `--` and `->` stay what was typed: joined letters swallow the space beside them.
pub fn plain_letters() -> FontFeatures {
    FontFeatures(Arc::new(vec![("calt".into(), 0), ("liga".into(), 0)]))
}

pub fn code(token: Token) -> Hsla {
    rgb(match token {
        Token::Comment => CODE_COMMENT,
        Token::Text => CODE_TEXT,
        Token::Number => CODE_NUMBER,
        Token::Keyword => CODE_KEYWORD,
        Token::Type => CODE_TYPE,
        Token::Call => CODE_CALL,
    })
    .into()
}

/// The commits of the author who stands out.
pub fn author() -> Hsla {
    rgb(AUTHOR).into()
}

/// Something will be lost, and nothing is yet.
pub fn warning() -> Hsla {
    rgb(BRANCHES[1]).into()
}

/// The colours of a terminal, in the shades of the design: black, red, green, yellow, blue,
/// magenta, cyan and white, and the same once more, brighter.
const INKS: [u32; 16] = [
    0x6b7280, REMOVED, ADDED, 0xf0c274, 0x7f9dff, 0xe39be8, 0x6fd6ff, 0xc5cbd6, 0x8a93a3, 0xffaba0,
    0xa4f0c4, 0xffdca0, 0xa3b9ff, 0xf0bcf4, 0xa3e6ff, TEXT,
];

pub fn ink(ink: Ink) -> Hsla {
    let color = match ink {
        Ink::Rgb(red, green, blue) => {
            u32::from(red) << 16 | u32::from(green) << 8 | u32::from(blue)
        }
        Ink::Palette(ix @ 0..=15) => INKS[usize::from(ix)],
        // A cube of six shades each.
        Ink::Palette(ix @ 16..=231) => {
            let ix = u32::from(ix) - 16;
            let shade = |part: u32| if part == 0 { 0 } else { 55 + part * 40 };
            shade(ix / 36) << 16 | shade(ix / 6 % 6) << 8 | shade(ix % 6)
        }
        Ink::Palette(ix) => (8 + (u32::from(ix) - 232) * 10) * 0x01_01_01,
    };
    let color: Hsla = rgb(color).into();
    // Dark letters would drown in the dark background.
    Hsla {
        l: color.l.max(0.42),
        ..color
    }
}

/// Where a text has nothing and the one beside it has a line.
pub fn hatching(color: Hsla) -> Background {
    pattern_slash(color, 1.5, 5.)
}

/// Behind an added or removed line. `is_strong` marks the part that really differs.
pub fn changed(is_added: bool, is_strong: bool) -> Hsla {
    let color: Hsla = rgb(if is_added { ADDED } else { REMOVED }).into();
    color.opacity(if is_strong { 0.32 } else { 0.10 })
}

/// Colour of a line in the graph. Line 0 is the current branch, and only it has the accent.
pub fn branch(line: usize) -> Hsla {
    let accent = look(|look| look.accent) as usize;
    let color = match line.checked_sub(1) {
        Some(other) => {
            let other = other % (BRANCHES.len() - 1);
            BRANCHES[if other < accent { other } else { other + 1 }]
        }
        None => BRANCHES[accent],
    };
    rgb(color).into()
}

/// The accent and the shades beside it, up to nearly white: for the light of the animations. It goes
/// in a circle, 0 and 1 are the same.
pub fn light(part: f32) -> Hsla {
    let accent = look(|look| look.accent).color();
    let (sin, cos) = (part * std::f32::consts::TAU).sin_cos();
    let hue = (accent.h + 0.045 * sin).rem_euclid(1.);
    hsla(
        hue,
        accent.s,
        accent.l + 0.14 * cos.max(0.) - 0.08 * (-cos).max(0.),
        1.,
    )
}

/// The grid on the background.
pub fn dot() -> Hsla {
    rgba(LINE).into()
}

/// Behind a picture. Neither black nor white ones may vanish on it.
pub fn picture_back() -> Hsla {
    rgb(PICTURE_BACK).into()
}

pub fn picture_square() -> Hsla {
    rgb(PICTURE_SQUARES).into()
}

/// Around the selected commit, and everything else that says "here".
pub fn ring() -> Hsla {
    rgb(TEXT).into()
}

/// The visible part on the map of the history.
pub fn map_view() -> Hsla {
    rgba(LINE_STRONG).into()
}

/// How long a line of code is on the screen.
pub fn code_width(text: &str, window: &Window, cx: &App) -> Pixels {
    let theme = cx.theme();
    let run = TextRun {
        len: text.len(),
        font: font(theme.mono_font_family.clone()),
        color: theme.foreground,
        background_color: None,
        underline: None,
        strikethrough: None,
    };
    let text = SharedString::from(text.to_owned());
    let line = window
        .text_system()
        .shape_line(text, theme.mono_font_size, &[run], None);
    line.width
}

/// Where the window opens: where it was, if that screen is still there.
pub fn window_bounds(place: Option<WindowPlace>, cx: &App) -> (WindowBounds, Option<DisplayId>) {
    let known = place.and_then(|place| {
        let bounds = Bounds {
            origin: point(px(place.x), px(place.y)),
            size: size(px(place.width.max(480.)), px(place.height.max(320.))),
        };
        let mut displays = cx.displays().into_iter();
        let display = displays.find(|display| display.bounds().contains(&bounds.center()))?;
        let bounds = if place.is_maximized {
            WindowBounds::Maximized(bounds)
        } else {
            WindowBounds::Windowed(bounds)
        };
        Some((bounds, Some(display.id())))
    });
    known.unwrap_or_else(|| {
        let size = size(px(1280.), px(800.));
        (WindowBounds::centered(None, size, cx), None)
    })
}

/// Loads the fonts and turns the component theme into RGit's.
pub fn init(cx: &mut App) {
    let fonts: [&'static [u8]; 6] = [
        REGULAR_FACE,
        include_bytes!("../assets/fonts/Geist-Medium.ttf"),
        STRONG_FACE,
        include_bytes!("../assets/fonts/GeistMono-Regular.ttf"),
        include_bytes!("../assets/fonts/GeistMono-Medium.ttf"),
        include_bytes!("../assets/fonts/GeistMono-SemiBold.ttf"),
    ];
    if let Err(error) = cx
        .text_system()
        .add_fonts(fonts.into_iter().map(Cow::Borrowed).collect())
    {
        tracing::warn!(%error, "could not load the bundled fonts");
    }

    Theme::change(ThemeMode::Dark, None, cx);
    Theme::update(cx, |theme| {
        theme.font_family = FONT.into();
        // Above the status bar, where it covers neither the graph nor the buttons.
        theme.notification.placement = Anchor::BottomRight;
        theme.notification.margins.bottom = STATUS_BAR_HEIGHT + px(16.);
        theme.notification.margins.right = px(20.);
        theme.notification.width = px(340.);
        theme.radius = px(6.);
        theme.radius_lg = px(6.);
        theme.shadow = false;
    });
    draw(&Look::default(), cx);
}

/// Changes the look of all windows, if it is another one.
pub fn apply(new: &Look, cx: &mut App) {
    if look(|old| old != new) {
        draw(new, cx);
    }
}

fn draw(look: &Look, cx: &mut App) {
    LOOK.set(look.clone());
    let [background, raised, field] = look.tone.colors().map(|color| rgb(color).into());
    let accent = look.accent.color();
    // A little lighter, so that thin letters are as bright as the areas.
    let accent_text = Hsla {
        l: accent.l + (1. - accent.l) * 0.18,
        ..accent
    };
    let on_accent = Hsla {
        s: accent.s.min(0.6),
        l: 0.06,
        ..accent
    };
    Theme::update(cx, |theme| {
        theme.font_size = px(match look.text {
            TextSize::Small => 14.,
            TextSize::Normal => 15.,
            TextSize::Large => 16.5,
        });
        theme.mono_font_size = px(look.code_size.into());
        theme.mono_font_family = match &look.code_font {
            Some(font) => font.clone().into(),
            None => FONT_MONO.into(),
        };

        let colors = &mut theme.colors;
        colors.background = background;
        colors.foreground = rgb(TEXT).into();
        colors.muted = field;
        colors.muted_foreground = rgb(TEXT_DIM).into();
        colors.popover = raised;
        colors.popover_foreground = rgb(TEXT).into();
        colors.title_bar = background;
        colors.title_bar_border = rgba(LINE).into();
        colors.status_bar = background;
        colors.status_bar_border = rgba(LINE).into();
        colors.border = rgba(LINE).into();
        colors.input = rgba(LINE_STRONG).into();
        colors.list_hover = rgba(HOVER).into();
        colors.list_active = rgba(SELECTED).into();
        colors.list_active_border = rgb(TEXT).into();
        colors.primary = accent;
        colors.primary_foreground = on_accent;
        colors.button_primary = accent;
        colors.button_primary_hover = accent_text;
        colors.button_primary_active = accent;
        colors.button_primary_foreground = on_accent;
        colors.secondary = rgba(HOVER).into();
        colors.secondary_hover = rgba(SELECTED).into();
        colors.secondary_active = rgba(SELECTED).into();
        colors.secondary_foreground = rgb(TEXT).into();
        colors.button_secondary = rgba(HOVER).into();
        colors.button_secondary_hover = rgba(SELECTED).into();
        colors.button_secondary_active = rgba(SELECTED).into();
        colors.button_secondary_foreground = rgb(TEXT).into();
        colors.accent = rgba(SELECTED).into();
        colors.accent_foreground = rgb(TEXT).into();
        colors.scrollbar = rgba(TRANSPARENT).into();
        colors.scrollbar_thumb = rgba(LINE_STRONG).into();
        colors.scrollbar_thumb_hover = rgb(TEXT_DIM).into();
        colors.link = accent_text;
        colors.ring = accent;
        // The edge of a panel while it is pulled.
        colors.drag_border = accent;
        colors.danger = rgb(REMOVED).into();
        colors.success = rgb(ADDED).into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_branch_has_the_accent() {
        for accent in Accent::ALL {
            LOOK.set(Look {
                accent,
                ..Look::default()
            });
            assert_eq!(branch(0), accent.color());
            assert!((1..100).all(|line| branch(line) != accent.color()));
            // The five others all take part.
            let others: Vec<_> = (1..6).map(branch).collect();
            assert!((1..5).all(|ix| !others[..ix].contains(&others[ix])));
        }
    }
}
