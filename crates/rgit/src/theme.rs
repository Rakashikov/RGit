//! Design tokens. The rules behind them are in `docs/design.md`.
//!
//! This is the only file that may contain raw colours, font names and pixel sizes.

use std::{borrow::Cow, ops::Range, sync::Arc};

use gpui_kit::{
    Anchor, App, FontFeatures, Hsla, Pixels, SharedString, TextRun, Window, WindowBounds,
    component::{ActiveTheme as _, Theme, ThemeMode},
    font, px, rgb, rgba, size,
};

use crate::syntax::Token;

pub const FONT: &str = "Geist";
pub const REGULAR_FACE: &[u8] = include_bytes!("../assets/fonts/Geist-Regular.ttf");
pub const STRONG_FACE: &[u8] = include_bytes!("../assets/fonts/Geist-SemiBold.ttf");
pub const FONT_MONO: &str = "Geist Mono";

pub const ROW_HEIGHT: Pixels = px(29.);
pub const LANE_WIDTH: Pixels = px(20.);
pub const NODE_RADIUS: Pixels = px(4.);
pub const LINE_WIDTH: Pixels = px(2.);
pub const DASHES: [Pixels; 2] = [px(3.), px(3.)];
pub const LAYER_WIDTH: Pixels = px(160.);
pub const LAYER_HEIGHT: Pixels = px(70.);
/// What the layers try to fill, from the first to the last.
pub const LAYERS_HEIGHT: Pixels = px(210.);
pub const LAYER_STEP: Pixels = px(25.);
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
pub const WIDE_DIALOG_WIDTH: Pixels = px(760.);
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
/// A button with a number keeps its width when the number goes.
pub const COUNTED_WIDTH: Pixels = px(88.);
/// The bar of a file in conflict, and its button that leads on.
pub const MERGE_HEADER: Pixels = px(46.);
pub const RESOLVE_WIDTH: Pixels = px(124.);
/// Where the lines of two versions meet.
pub const MEETING_HEIGHT: Pixels = px(52.);
/// Labels beside the fields of a form.
pub const LABEL_WIDTH: Pixels = px(56.);
pub const HAIRLINE: Pixels = px(1.);
pub const DOT_SIZE: Pixels = px(1.);
/// The light around a line: how wide, and how much of its colour.
pub const GLOW_WIDTH: Pixels = px(8.);
pub const GLOW: f32 = 0.15;
pub const MAP_WIDTH: Pixels = px(44.);
pub const MAP_LINE: Pixels = px(2.);
pub const MAP_LANES: u16 = 7;
/// Lanes past this one are cut off, so a tangled history leaves room for the messages.
pub const MAX_LANES: u16 = 14;

pub const SIDEBAR_WIDTH: Pixels = px(232.);
pub const SIDEBAR_RANGE: Range<Pixels> = px(160.)..px(420.);
pub const SIDEBAR_ROW_HEIGHT: Pixels = px(28.);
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
pub const DESCRIPTION_HEIGHT: Pixels = px(58.);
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
pub const FILE_ROW_HEIGHT: Pixels = px(28.);
pub const CODE_ROW_HEIGHT: Pixels = px(20.);
pub const LINE_NUMBER_WIDTH: Pixels = px(44.);
/// Between the line number and the code: plus, minus or nothing.
pub const SIGN_WIDTH: Pixels = px(20.);
/// Free space behind the longest line.
pub const CODE_END: Pixels = px(16.);
/// The place of the bar that scrolls code to the side.
pub const SIDE_BAR_HEIGHT: Pixels = px(14.);
pub const BLAME_WIDTH: Pixels = px(300.);
pub const STAGE_WIDTH: Pixels = px(316.);
pub const STAGE_RANGE: Range<Pixels> = px(200.)..px(520.);
pub const HISTORY_HEIGHT: Pixels = px(360.);
pub const FILES_WIDTH: Pixels = px(320.);
pub const FILES_RANGE: Range<Pixels> = px(220.)..px(620.);

const BACKGROUND: u32 = 0x07080a;
const RAISED: u32 = 0x14161b;
const FIELD: u32 = 0x0e1014;
const TEXT: u32 = 0xeceff4;
const TEXT_DIM: u32 = 0x939aa8;
const LINE: u32 = 0xdfe8ff17;
const LINE_STRONG: u32 = 0xdfe8ff2b;
const TRANSPARENT: u32 = 0x0000_0000;
const HOVER: u32 = 0xdfe8ff0f;
const SELECTED: u32 = 0xdfe8ff24;
const ACCENT: u32 = 0x6fd6ff;
const ON_ACCENT: u32 = 0x00171f;
const ACCENT_TEXT: u32 = 0x8adeff;
const REMOVED: u32 = 0xff8b7d;
const ADDED: u32 = 0x7ee2a8;
const BRANCHES: [u32; 6] = [ACCENT, 0xf0c274, 0xa897ff, 0xe39be8, 0x7f9dff, 0xc5cbd6];

const CODE_COMMENT: u32 = 0x7d8594;
const CODE_TEXT: u32 = 0xe8c98d;
const CODE_NUMBER: u32 = 0xe6b17e;
const CODE_KEYWORD: u32 = 0x8fc8ff;
const CODE_TYPE: u32 = 0xc3b5ff;
const CODE_CALL: u32 = 0xeceff4;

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

/// Behind an added or removed line. `is_strong` marks the part that really differs.
pub fn changed(is_added: bool, is_strong: bool) -> Hsla {
    let color: Hsla = rgb(if is_added { ADDED } else { REMOVED }).into();
    color.opacity(if is_strong { 0.32 } else { 0.10 })
}

/// Colour of a line in the graph. Line 0 is the current branch, and only it has the accent.
pub fn branch(line: usize) -> Hsla {
    let [head, others @ ..] = BRANCHES;
    let color = match line.checked_sub(1) {
        Some(other) => others[other % others.len()],
        None => head,
    };
    rgb(color).into()
}

/// The grid on the background.
pub fn dot() -> Hsla {
    rgba(LINE).into()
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

pub fn window_bounds(cx: &App) -> WindowBounds {
    WindowBounds::centered(None, size(px(1280.), px(800.)), cx)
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
        theme.mono_font_family = FONT_MONO.into();
        theme.font_size = px(15.);
        theme.mono_font_size = px(12.);
        theme.radius = px(6.);
        theme.radius_lg = px(6.);
        theme.shadow = false;

        let colors = &mut theme.colors;
        colors.background = rgb(BACKGROUND).into();
        colors.foreground = rgb(TEXT).into();
        colors.muted = rgb(FIELD).into();
        colors.muted_foreground = rgb(TEXT_DIM).into();
        colors.popover = rgb(RAISED).into();
        colors.popover_foreground = rgb(TEXT).into();
        colors.title_bar = rgb(BACKGROUND).into();
        colors.title_bar_border = rgba(LINE).into();
        colors.status_bar = rgb(BACKGROUND).into();
        colors.status_bar_border = rgba(LINE).into();
        colors.border = rgba(LINE).into();
        colors.input = rgba(LINE_STRONG).into();
        colors.list_hover = rgba(HOVER).into();
        colors.list_active = rgba(SELECTED).into();
        colors.list_active_border = rgb(TEXT).into();
        colors.primary = rgb(ACCENT).into();
        colors.primary_foreground = rgb(ON_ACCENT).into();
        colors.button_primary = rgb(ACCENT).into();
        colors.button_primary_hover = rgb(ACCENT_TEXT).into();
        colors.button_primary_active = rgb(ACCENT).into();
        colors.button_primary_foreground = rgb(ON_ACCENT).into();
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
        colors.link = rgb(ACCENT_TEXT).into();
        colors.ring = rgb(ACCENT).into();
        colors.danger = rgb(REMOVED).into();
        colors.success = rgb(ADDED).into();
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_current_branch_has_the_accent() {
        let accent: Hsla = rgb(ACCENT).into();
        assert_eq!(branch(0), accent);
        assert!((1..100).all(|line| branch(line) != accent));
    }
}
