//! With Ctrl held a name in the code is a link to its definition, and a definition leads to
//! everything that uses it.

use std::{
    ops::Range,
    time::{Duration, Instant},
};

use gpui_kit::{
    AppContext as _, Context, Div, Entity, Focusable as _, HighlightStyle, InteractiveElement as _,
    IntoElement, Modifiers, MouseButton, MouseDownEvent, MouseMoveEvent, ParentElement as _,
    Pixels, Point, ScrollStrategy, SharedString, Styled as _, StyledText, Subscription, Task,
    TestSupportExt as _, UnderlineStyle, Window, anchored,
    component::{
        ActiveTheme as _, ThemeStyled as _, h_flex,
        menu::{PopupMenu, PopupMenuItem},
        v_flex,
    },
    deferred, div,
    prelude::FluentBuilder as _,
};
use rgit_core::{Comparison, Kind, Line, Look, Meaning, ObjectId, Target, Version};

use super::{Content, DiffEvent, DiffView, FileView, Marked, colored_with};
use crate::{
    choices::{ChoiceEvent, Choices, sign},
    motion,
    syntax::Language,
    theme,
};

/// Looking is only mentioned when it takes longer.
const PATIENCE: Duration = Duration::from_millis(350);
/// The light over the line somebody has come to.
const LANDING: Duration = Duration::from_millis(1_100);
/// The part of it in which the light runs along the line.
const SWEEP: Duration = Duration::from_millis(260);

/// A line of code on the screen.
#[derive(Clone, Debug, PartialEq)]
pub(super) struct Code {
    pub row: usize,
    /// The left one of two columns.
    pub is_left: bool,
    /// Its number, and whether it is one that was removed.
    pub line: u32,
    pub is_removed: bool,
}

/// Where the mouse is.
#[derive(Clone, Debug)]
struct Spot {
    code: Code,
    text: SharedString,
    /// In bytes.
    column: usize,
    at: Point<Pixels>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Wish {
    Light,
    Follow,
    Usages,
}

/// The word under the mouse while Ctrl is held.
struct Lit {
    code: Code,
    word: Range<usize>,
    at: Point<Pixels>,
    /// `None` when it leads nowhere.
    meaning: Option<Meaning>,
    since: Instant,
}

#[derive(Default)]
pub(super) struct Links {
    pointed: Option<Spot>,
    /// Where the right button went down.
    asked: Option<Spot>,
    is_held: bool,
    lit: Option<Lit>,
    looking: Option<Task<()>>,
    /// What to do after that.
    next: Option<(Spot, Wish)>,
    /// When it takes long, and where to say so.
    slow: Option<Task<()>>,
    busy_at: Option<Point<Pixels>>,
    list: Option<(Entity<Choices>, Point<Pixels>, Subscription)>,
    finding: Option<Task<()>>,
    /// Where to go in a file that is still on its way.
    landing: Option<(Comparison, String, u32)>,
    landed: Option<(usize, Instant)>,
}

/// The word around a place in a line.
fn word_at(text: &str, column: usize) -> Option<Range<usize>> {
    let belongs = |c: &char| c.is_alphanumeric() || matches!(c, '_' | '$' | '\\');
    let (before, after) = (text.get(..column)?, text.get(column..)?);
    let is_word = after.chars().next().is_some_and(|c| belongs(&c));
    let length = |chars: &mut dyn Iterator<Item = char>| -> usize {
        chars.take_while(belongs).map(char::len_utf8).sum()
    };
    let start = column - length(&mut before.chars().rev());
    let end = column + length(&mut after.chars());
    is_word.then_some(start..end)
}

impl DiffView {
    /// A line of code in its colours, whose names can be followed.
    pub(super) fn linked(
        &self,
        code: Code,
        text: &str,
        language: Option<Language>,
        marked: Option<(Range<usize>, gpui_kit::Hsla)>,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let lit = self.links.lit.as_ref();
        let lit = lit.filter(|lit| lit.code == code && lit.meaning.is_some());
        let link = lit.map(|lit| {
            let color = cx.theme().link;
            let style = HighlightStyle {
                color: Some(color),
                underline: Some(UnderlineStyle {
                    thickness: theme::UNDERLINE,
                    color: Some(color),
                    wavy: false,
                }),
                ..HighlightStyle::default()
            };
            (lit.word.clone(), style)
        });
        let styled = colored_with(text, language, marked, link);
        let layout = styled.layout().clone();
        let side = if code.is_left { "left" } else { "line" };
        let id = SharedString::from(format!("{side} {}", code.row));
        let text = SharedString::from(text.to_owned());
        // The text has been drawn when the mouse is over it.
        let spot = move |at: Point<Pixels>| {
            Some(Spot {
                code: code.clone(),
                text: text.clone(),
                column: layout.index_for_position(at).ok()?,
                at,
            })
        };
        let (pressed, asked) = (spot.clone(), spot.clone());
        div()
            .id(id)
            .test_support()
            .child(styled)
            .when(lit.is_some(), gpui_kit::Styled::cursor_pointer)
            .on_mouse_move(
                cx.listener(move |this, event: &MouseMoveEvent, window, cx| {
                    this.links.pointed = spot(event.position);
                    this.hold(&event.modifiers, window, cx);
                }),
            )
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, event: &MouseDownEvent, window, cx| {
                    if event.modifiers.secondary(cx)
                        && let Some(spot) = pressed(event.position)
                    {
                        // It is no selection of lines.
                        cx.stop_propagation();
                        this.focus.focus(window, cx);
                        this.look(spot, Wish::Follow, window, cx);
                    }
                }),
            )
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, event: &MouseDownEvent, _, _| {
                    this.links.asked = asked(event.position);
                }),
            )
    }

    /// The mouse is somewhere over the code. A name under it was told before.
    pub(super) fn moved(&mut self, event: &MouseMoveEvent, cx: &mut Context<Self>) {
        let pointed = self.links.pointed.as_ref();
        if pointed.is_some_and(|spot| spot.at != event.position) {
            self.links.pointed = None;
            self.unlight(cx);
        }
    }

    /// Another line is under the mouse now, and nobody knows which one until it moves.
    pub(super) fn scrolled(&mut self, cx: &mut Context<Self>) {
        self.links.pointed = None;
        self.unlight(cx);
    }

    /// Ctrl may have been pressed or let go.
    pub fn hold(&mut self, keys: &Modifiers, window: &mut Window, cx: &mut Context<Self>) {
        self.links.is_held = keys.secondary(cx) && !keys.shift && !keys.alt;
        match self.links.pointed.clone() {
            Some(spot) if self.links.is_held => self.look(spot, Wish::Light, window, cx),
            _ => self.unlight(cx),
        }
    }

    fn unlight(&mut self, cx: &mut Context<Self>) {
        let is_light = |next: &(Spot, Wish)| next.1 == Wish::Light;
        self.links.next.take_if(|next| is_light(next));
        if self.links.lit.take().is_some() || self.links.busy_at.take().is_some() {
            cx.notify();
        }
    }

    /// Other lines are on the screen now.
    pub(super) fn forget_links(&mut self) {
        let landing = self.links.landing.take();
        self.links = Links {
            is_held: self.links.is_held,
            landing,
            ..Links::default()
        };
    }

    fn look(&mut self, spot: Spot, wish: Wish, window: &mut Window, cx: &mut Context<Self>) {
        let is_same = |lit: &&Lit| lit.code == spot.code && lit.word.contains(&spot.column);
        if let Some(lit) = self.links.lit.as_ref().filter(is_same) {
            let meaning = lit.meaning.clone();
            if let Some(meaning) = meaning {
                self.answer(meaning, &spot, wish, window, cx);
            }
            return;
        }
        if self.links.lit.take().is_some() {
            cx.notify();
        }
        let (Some(word), Some(target)) = (word_at(&spot.text, spot.column), &self.shown) else {
            return;
        };
        if self.links.looking.is_some() {
            // One after the other: only the last word counts.
            let is_followed = self.links.next.as_ref().map(|next| next.1);
            if wish != Wish::Light || is_followed.is_none_or(|next| next == Wish::Light) {
                self.links.next = Some((spot, wish));
            }
            return;
        }
        let is_removed = spot.code.is_removed;
        let (version, commit) = match target.comparison {
            Comparison::Working => (Version::Working, None),
            Comparison::Commit(id) if is_removed => (Version::Before(id), Some(id)),
            Comparison::Commit(id) => (Version::Commit(id), Some(id)),
            Comparison::Between(old, id) if is_removed => (Version::Commit(old), Some(id)),
            Comparison::Between(_, id) => (Version::Commit(id), Some(id)),
        };
        let before = target.from.as_ref().filter(|_| is_removed);
        let look = Look {
            path: before.unwrap_or(&target.path).clone(),
            version,
            commit,
            line: spot.code.line,
            column: spot.column,
            text: (*spot.text).into(),
        };
        let meaning = self.repository.read(cx).meaning(look, cx);
        self.links.looking = Some(cx.spawn_in(window, async move |this, cx| {
            let result = meaning.await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.links.looking = None;
                this.links.slow = None;
                if this.links.busy_at.take().is_some() {
                    cx.notify();
                }
                let meaning = result.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not find a definition");
                    None
                });
                this.looked(&spot, word, meaning, wish, window, cx);
            });
        }));
        let at = self.links.pointed.as_ref().map(|spot| spot.at);
        self.links.slow = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(PATIENCE).await;
            let _ = this.update(cx, |this, cx| {
                this.links.busy_at = at;
                cx.notify();
            });
        }));
    }

    fn looked(
        &mut self,
        spot: &Spot,
        word: Range<usize>,
        meaning: Option<Meaning>,
        wish: Wish,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let word = meaning.as_ref().map_or(word, |one| one.word.clone());
        let pointed = self.links.pointed.as_ref();
        let is_there =
            pointed.is_some_and(|other| other.code == spot.code && word.contains(&other.column));
        if is_there && self.links.is_held {
            self.links.lit = Some(Lit {
                code: spot.code.clone(),
                word,
                at: spot.at,
                meaning: meaning.clone(),
                since: Instant::now(),
            });
            cx.notify();
        }
        let next = self.links.next.take();
        if let Some(meaning) = meaning.filter(|_| wish != Wish::Light) {
            return self.answer(meaning, spot, wish, window, cx);
        }
        if let Some((spot, wish)) = next {
            self.look(spot, wish, window, cx);
        }
    }

    fn answer(
        &mut self,
        meaning: Meaning,
        spot: &Spot,
        wish: Wish,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match wish {
            Wish::Light => {}
            Wish::Follow if !meaning.is_definition => match &meaning.targets[..] {
                [target] => self.jump(target, meaning.commit, &spot.code, cx),
                targets => {
                    let title = format!("{} definitions of {}", targets.len(), meaning.name);
                    let list = cx.new(|cx| Choices::new(title.into(), Some(targets.to_vec()), cx));
                    self.open_list(list, meaning.commit, spot, window, cx);
                }
            },
            Wish::Follow | Wish::Usages => self.find_usages(meaning, spot, window, cx),
        }
    }

    fn find_usages(
        &mut self,
        meaning: Meaning,
        spot: &Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let title = format!("Usages of {}", meaning.name);
        let list = cx.new(|cx| Choices::new(title.into(), None, cx));
        let (commit, from, name) = (meaning.commit, spot.code.clone(), meaning.name.clone());
        self.open_list(list.clone(), commit, spot, window, cx);
        let usages = self.repository.read(cx).usages(meaning, cx);
        self.links.finding = Some(cx.spawn_in(window, async move |this, cx| {
            let result = usages.await;
            let _ = this.update_in(cx, |this, window, cx| {
                let found = result.unwrap_or_else(|error| {
                    tracing::warn!(%error, "could not find usages");
                    Vec::new()
                });
                if let [target] = &found[..] {
                    this.close_list(window, cx);
                    return this.jump(target, commit, &from, cx);
                }
                let title = match found.len() {
                    0 => format!("No usages of {name}"),
                    count => format!("{count} usages of {name}"),
                };
                list.update(cx, |list, cx| list.found(title.into(), found, cx));
            });
        }));
    }

    fn open_list(
        &mut self,
        list: Entity<Choices>,
        commit: ObjectId,
        spot: &Spot,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let from = spot.code.clone();
        let subscription = cx.subscribe_in(&list, window, move |this, _, event, window, cx| {
            this.close_list(window, cx);
            if let ChoiceEvent::Pick(target) = event {
                this.jump(target, commit, &from, cx);
            }
        });
        list.focus_handle(cx).focus(window, cx);
        self.links.lit = None;
        self.links.list = Some((list, spot.at, subscription));
        cx.notify();
    }

    fn close_list(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.links.finding = None;
        if let Some((list, ..)) = self.links.list.take() {
            // Somebody may have clicked into another field meanwhile.
            if list.focus_handle(cx).is_focused(window) {
                self.focus.focus(window, cx);
            }
            cx.notify();
        }
    }

    /// The list at the mouse, while there is one.
    pub fn choices(&self) -> Option<&Entity<Choices>> {
        self.links.list.as_ref().map(|(list, ..)| list)
    }

    /// The name that is a link right now, and where it leads.
    pub fn link(&self) -> Option<&Meaning> {
        self.links.lit.as_ref()?.meaning.as_ref()
    }

    fn jump(&mut self, target: &Target, commit: ObjectId, from: &Code, cx: &mut Context<Self>) {
        self.links.lit = None;
        // A variable of the lines on the screen: there is no need to leave them.
        let is_near = target.kind == Kind::Local && !self.is_browsing;
        if is_near && let Some(ix) = self.row_of(target.line, from.is_removed) {
            return self.land_on(ix, cx);
        }
        cx.emit(DiffEvent::Go {
            commit,
            path: target.path.to_string(),
            line: target.line,
            from: from.line,
        });
    }

    /// The row with a line of the file.
    fn row_of(&self, line: u32, is_old: bool) -> Option<usize> {
        let ix = (line as usize).checked_sub(1)?;
        match &self.content {
            Content::Text(text) => (ix < text.lines.len()).then_some(ix),
            Content::Blame(lines) => (ix < lines.len()).then_some(ix),
            Content::Diff(prepared) => (0..prepared.rows.len()).find(|ix| {
                let mut cells = prepared.cells(*ix);
                cells.any(|cell| {
                    let number = |one: &Line| if is_old { one.old } else { one.new };
                    prepared.line(cell).and_then(number) == Some(line)
                })
            }),
            _ => None,
        }
    }

    /// The line somebody is at: the marked one, or the first on the screen.
    pub fn line(&self) -> u32 {
        let marked = self.marked.map(|marked| marked.from.min(marked.to));
        let top = || crate::graph::first_visible(&self.scroll, theme::code_row_height());
        u32::try_from(marked.unwrap_or_else(top) + 1).unwrap_or(1)
    }

    /// Goes to a line of a file as soon as that file is on the screen.
    pub fn land(&mut self, commit: ObjectId, path: String, line: u32, cx: &mut Context<Self>) {
        self.show_view(FileView::Content, cx);
        self.links.landing = Some((Comparison::Commit(commit), path, line));
    }

    /// The same for a line that is not committed yet.
    pub fn land_in_changes(&mut self, path: String, line: u32, cx: &mut Context<Self>) {
        self.land_in(Comparison::Working, path, line, cx);
    }

    /// Goes to a line of what is compared on the screen now.
    pub fn land_in(
        &mut self,
        comparison: Comparison,
        path: String,
        line: u32,
        cx: &mut Context<Self>,
    ) {
        let is_there = matches!(self.content, Content::Diff(_));
        self.show_view(FileView::Diff, cx);
        self.links.landing = Some((comparison, path, line));
        // Nothing comes when the file is already on the screen.
        if is_there {
            self.arrive(cx);
        }
    }

    /// The file has come. Is it the one to land in?
    pub(super) fn arrive(&mut self, cx: &mut Context<Self>) {
        let Some((comparison, path, line)) = &self.links.landing else {
            return;
        };
        let is_it = self
            .shown
            .as_ref()
            .is_some_and(|shown| shown.comparison == *comparison && shown.path == *path);
        if is_it {
            let ix = self.row_of(*line, false);
            self.links.landing = None;
            if let Some(ix) = ix {
                self.land_on(ix, cx);
            }
        }
    }

    fn land_on(&mut self, ix: usize, cx: &mut Context<Self>) {
        self.scroll
            .scroll_to_item_strict(ix, ScrollStrategy::Center);
        self.marked = Some(Marked {
            from: ix,
            to: ix,
            stage: None,
            is_held: false,
        });
        self.links.landed = motion::is_on(cx).then(|| (ix, Instant::now()));
        cx.notify();
    }

    /// Asks for the next picture while a light is on its way.
    pub(super) fn move_links(&mut self, window: &Window, cx: &Context<Self>) {
        let is_fresh =
            |since: Instant, length: Duration| motion::is_on(cx) && since.elapsed() < length;
        self.links
            .landed
            .take_if(|(_, since)| !is_fresh(*since, LANDING));
        let lit = self.links.lit.as_ref();
        if self.links.landed.is_some()
            || lit.is_some_and(|lit| is_fresh(lit.since, motion::LINE_ENTRY))
        {
            window.request_animation_frame();
        }
    }

    /// The light that runs along the line somebody has come to, and goes out.
    pub(super) fn landing_light(&self, ix: usize, cx: &Context<Self>) -> Option<Div> {
        let (_, since) = self.links.landed.filter(|(row, _)| *row == ix)?;
        let passed = since.elapsed();
        let run = motion::settle(motion::part(passed, SWEEP));
        let left = 1. - motion::part(passed, LANDING);
        let color = cx.theme().primary;
        Some(
            div()
                .absolute()
                .top_0()
                .left_0()
                .h_full()
                .w(gpui_kit::relative(run))
                .border_r_2()
                .border_color(color.opacity(1. - run))
                .bg(color.opacity(0.34 * left)),
        )
    }

    /// An empty line has no text that could say there is no name.
    pub(super) fn forget_asked(&mut self) {
        self.links.asked = None;
    }

    /// The entries for a name, at the right mouse button.
    pub(super) fn with_links(
        view: &Entity<Self>,
        menu: PopupMenu,
        cx: &gpui_kit::App,
    ) -> PopupMenu {
        let asked = view.read(cx).links.asked.clone();
        let asked = asked.filter(|spot| word_at(&spot.text, spot.column).is_some());
        let Some(spot) = asked else {
            return menu;
        };
        let item = |label: &'static str, wish: Wish| {
            let (view, spot) = (view.clone(), spot.clone());
            PopupMenuItem::new(label).on_click(move |_, window, cx| {
                view.update(cx, |this, cx| this.look(spot.clone(), wish, window, cx));
            })
        };
        menu.item(item("Go to Definition", Wish::Follow))
            .item(item("Find Usages", Wish::Usages))
            .separator()
    }

    /// The same for the word under the mouse, by a key.
    pub(super) fn follow_pointed(
        &mut self,
        usages: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let wish = if usages { Wish::Usages } else { Wish::Follow };
        if let Some(spot) = self.links.pointed.clone() {
            self.look(spot, wish, window, cx);
        }
    }

    /// What floats over the code: the list, or a word about the link.
    pub(super) fn render_links(&self, cx: &Context<Self>) -> Option<impl IntoElement + use<>> {
        let below = gpui_kit::point(Pixels::ZERO, theme::code_row_height());
        let float = |at: Point<Pixels>, child: gpui_kit::AnyElement| {
            let place = anchored()
                .position(at + below)
                .snap_to_window_with_margin(theme::ENTRY);
            deferred(place.child(child)).with_priority(1)
        };
        if let Some((list, at, _)) = &self.links.list {
            return Some(float(*at, list.clone().into_any_element()));
        }
        if let Some(at) = self.links.busy_at {
            let note = hint(cx).child("Reading the code…");
            return Some(float(at, note.into_any_element()));
        }
        let lit = self.links.lit.as_ref()?;
        let meaning = lit.meaning.as_ref()?;
        let light = if motion::is_on(cx) {
            motion::settle(motion::part(lit.since.elapsed(), motion::LINE_ENTRY))
        } else {
            1.
        };
        let colors = cx.theme();
        let note = hint(cx).opacity(light);
        let note = match &meaning.targets[..] {
            _ if meaning.is_definition => note.child("Show usages"),
            [target] => note.child(sign(target.kind, cx)).child(
                v_flex()
                    .min_w_0()
                    .child(
                        div()
                            .truncate()
                            .font_family(colors.mono_font_family.clone())
                            .text_size(colors.mono_font_size)
                            .child(code_of(target)),
                    )
                    .child(
                        div()
                            .truncate()
                            .text_color(colors.muted_foreground)
                            .child(format!("{}:{}", target.path, target.line)),
                    ),
            ),
            targets => note.child(format!("{} definitions", targets.len())),
        };
        Some(float(lit.at, note.into_any_element()))
    }
}

fn code_of(target: &Target) -> StyledText {
    colored_with(&target.text, Language::of(&target.path), None, None)
}

fn hint(cx: &gpui_kit::App) -> Div {
    h_flex()
        .popover_style(cx)
        .max_w(theme::CHOICES_WIDTH)
        .px_2()
        .py_1()
        .gap_2()
        .text_size(theme::SMALL_TEXT)
}

#[cfg(test)]
mod tests {
    use super::word_at;

    #[test]
    fn a_word_is_found_from_any_of_its_letters() {
        let text = "  $user->rename('ü');";
        assert_eq!(word_at(text, 2), Some(2..7));
        assert_eq!(word_at(text, 6), Some(2..7));
        assert_eq!(word_at(text, 0), None);
        assert_eq!(word_at(text, text.len()), None);
    }
}
