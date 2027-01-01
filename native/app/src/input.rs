//! Text fields, of one line or several, behaving as macOS's do.

use std::ops::Range;
use std::time::Duration;

use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, Hsla, KeyBinding,
    LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, PaintQuad, Pixels, Point, SharedString,
    Style, Subscription, Task, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
    actions, div, fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::UnicodeSegmentation as _;

use crate::platform::{self, Smart};
use crate::tabbing::{Tabbed as _, came};
use crate::theme::{BLUE_400, GRAY_500, c, ca, srgb};

actions!(
    text,
    [
        Backspace,
        DeleteForward,
        DeleteWord,
        DeleteWordForward,
        DeleteToStart,
        DeleteToEnd,
        Left,
        Right,
        Up,
        Down,
        WordLeft,
        WordRight,
        Start,
        End,
        Top,
        Bottom,
        SelectLeft,
        SelectRight,
        SelectUp,
        SelectDown,
        SelectWordLeft,
        SelectWordRight,
        SelectStart,
        SelectEnd,
        SelectTop,
        SelectBottom,
        NewLine,
        Enter,
        Undo,
        Redo,
        Cut,
        Copy,
        Paste,
        PastePlain,
        Delete,
        SelectAll,
        SmartQuotes,
        SmartDashes,
        TextReplacement,
        StartSpeaking,
    ]
);

/// How macOS marks a misspelled word.
const MISSPELLED: u32 = 0xc73935;

pub fn bind(cx: &mut App) {
    let here = Some("Text");
    #[cfg(not(windows))]
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, here),
        KeyBinding::new("shift-backspace", Backspace, here),
        KeyBinding::new("ctrl-h", Backspace, here),
        KeyBinding::new("delete", DeleteForward, here),
        KeyBinding::new("ctrl-d", DeleteForward, here),
        KeyBinding::new("alt-backspace", DeleteWord, here),
        KeyBinding::new("alt-delete", DeleteWordForward, here),
        KeyBinding::new("cmd-backspace", DeleteToStart, here),
        KeyBinding::new("ctrl-k", DeleteToEnd, here),
        KeyBinding::new("left", Left, here),
        KeyBinding::new("ctrl-b", Left, here),
        KeyBinding::new("right", Right, here),
        KeyBinding::new("ctrl-f", Right, here),
        KeyBinding::new("up", Up, here),
        KeyBinding::new("ctrl-p", Up, here),
        KeyBinding::new("down", Down, here),
        KeyBinding::new("ctrl-n", Down, here),
        KeyBinding::new("alt-left", WordLeft, here),
        KeyBinding::new("alt-right", WordRight, here),
        KeyBinding::new("cmd-left", Start, here),
        KeyBinding::new("ctrl-a", Start, here),
        KeyBinding::new("cmd-right", End, here),
        KeyBinding::new("ctrl-e", End, here),
        KeyBinding::new("cmd-up", Top, here),
        KeyBinding::new("cmd-down", Bottom, here),
        KeyBinding::new("shift-left", SelectLeft, here),
        KeyBinding::new("shift-right", SelectRight, here),
        KeyBinding::new("shift-up", SelectUp, here),
        KeyBinding::new("shift-down", SelectDown, here),
        KeyBinding::new("alt-shift-left", SelectWordLeft, here),
        KeyBinding::new("alt-shift-right", SelectWordRight, here),
        KeyBinding::new("cmd-shift-left", SelectStart, here),
        KeyBinding::new("cmd-shift-right", SelectEnd, here),
        KeyBinding::new("cmd-shift-up", SelectTop, here),
        KeyBinding::new("cmd-shift-down", SelectBottom, here),
        KeyBinding::new("shift-enter", NewLine, Some("Text && lines")),
        KeyBinding::new("enter", Enter, Some("Text && lines")),
        KeyBinding::new("cmd-z", Undo, here),
        KeyBinding::new("cmd-shift-z", Redo, here),
        KeyBinding::new("cmd-x", Cut, here),
        KeyBinding::new("cmd-c", Copy, here),
        KeyBinding::new("cmd-v", Paste, here),
        KeyBinding::new("cmd-alt-shift-v", PastePlain, here),
        KeyBinding::new("cmd-a", SelectAll, here),
    ]);
    // As Chromium has them there, without what only macOS gives every text field.
    #[cfg(windows)]
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, here),
        KeyBinding::new("shift-backspace", Backspace, here),
        KeyBinding::new("delete", DeleteForward, here),
        KeyBinding::new("ctrl-backspace", DeleteWord, here),
        KeyBinding::new("ctrl-delete", DeleteWordForward, here),
        KeyBinding::new("left", Left, here),
        KeyBinding::new("right", Right, here),
        KeyBinding::new("up", Up, here),
        KeyBinding::new("down", Down, here),
        KeyBinding::new("ctrl-left", WordLeft, here),
        KeyBinding::new("ctrl-right", WordRight, here),
        KeyBinding::new("home", Start, here),
        KeyBinding::new("end", End, here),
        KeyBinding::new("ctrl-home", Top, here),
        KeyBinding::new("ctrl-end", Bottom, here),
        KeyBinding::new("shift-left", SelectLeft, here),
        KeyBinding::new("shift-right", SelectRight, here),
        KeyBinding::new("shift-up", SelectUp, here),
        KeyBinding::new("shift-down", SelectDown, here),
        KeyBinding::new("ctrl-shift-left", SelectWordLeft, here),
        KeyBinding::new("ctrl-shift-right", SelectWordRight, here),
        KeyBinding::new("shift-home", SelectStart, here),
        KeyBinding::new("shift-end", SelectEnd, here),
        KeyBinding::new("ctrl-shift-home", SelectTop, here),
        KeyBinding::new("ctrl-shift-end", SelectBottom, here),
        KeyBinding::new("shift-enter", NewLine, Some("Text && lines")),
        KeyBinding::new("enter", Enter, Some("Text && lines")),
        KeyBinding::new("ctrl-z", Undo, here),
        KeyBinding::new("ctrl-y", Redo, here),
        KeyBinding::new("ctrl-shift-z", Redo, here),
        KeyBinding::new("ctrl-x", Cut, here),
        KeyBinding::new("shift-delete", Cut, here),
        KeyBinding::new("ctrl-c", Copy, here),
        KeyBinding::new("ctrl-insert", Copy, here),
        KeyBinding::new("ctrl-v", Paste, here),
        KeyBinding::new("shift-insert", Paste, here),
        KeyBinding::new("ctrl-shift-v", PastePlain, here),
        KeyBinding::new("ctrl-a", SelectAll, here),
    ]);
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Said {
    Changed,
    Enter,
    Escape,
    Focused,
    Left,
}

#[derive(Clone)]
struct Past {
    text: String,
    selected: Range<usize>,
}

/// Which way it's being changed, as a run of the same is undone together.
#[derive(Clone, Copy, PartialEq)]
enum Change {
    Typing,
    Deleting,
    Other,
}

pub struct Input {
    focus: FocusHandle,
    text: String,
    placeholder: SharedString,
    lines: bool,
    /// Enter is for whoever has the field, though it has lines.
    enters: bool,
    /// As a browser counts them.
    most: usize,
    selected: Range<usize>,
    backwards: bool,
    marked: Option<Range<usize>>,
    laid_out: Vec<WrappedLine>,
    bounds: Bounds<Pixels>,
    line_height: Pixels,
    /// How far the text is moved so the cursor shows.
    scrolled: Point<Pixels>,
    selecting: Option<Range<usize>>,
    /// Where up and down aim for.
    column: Option<Pixels>,
    undo: Vec<Past>,
    redo: Vec<Past>,
    last: Change,
    /// Words to draw dots under, while it has the keyboard.
    misspelled: Vec<Range<usize>>,
    spelling: Task<()>,
    /// Going on takes what's been offered, which is these letters and what for.
    offered: Option<(Range<usize>, String)>,
    cursor_shown: bool,
    blink: Task<()>,
    _watch: Vec<Subscription>,
}

/// Where a word is after a change elsewhere, unless the change was to the word.
fn after_change(word: Range<usize>, range: &Range<usize>, by: usize) -> Option<Range<usize>> {
    if word.end <= range.start {
        return Some(word);
    }
    let moved = |at: usize| at - range.len() + by;
    (word.start >= range.end).then(|| moved(word.start)..moved(word.end))
}

impl EventEmitter<Said> for Input {}

impl Focusable for Input {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Input {
    pub fn new(placeholder: &'static str, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let focus = cx.focus_handle().tab_stop(true);
        let _watch = vec![
            cx.on_focus(&focus, window, |this, _, cx| {
                if came(&this.focus, cx) && !this.lines {
                    this.go(0, cx);
                    this.select_to(this.text.len(), cx);
                }
                this.show_cursor(cx);
                cx.emit(Said::Focused);
            }),
            cx.on_blur(&focus, window, |this, _, cx| {
                this.blink = Task::ready(());
                this.selecting = None;
                this.forget_spelling();
                cx.emit(Said::Left);
                cx.notify();
            }),
        ];
        Self {
            focus,
            text: String::new(),
            placeholder: placeholder.into(),
            lines: false,
            enters: false,
            most: usize::MAX,
            selected: 0..0,
            backwards: false,
            marked: None,
            laid_out: vec![],
            bounds: Bounds::default(),
            line_height: px(20.),
            scrolled: Point::default(),
            selecting: None,
            column: None,
            undo: vec![],
            redo: vec![],
            last: Change::Other,
            misspelled: vec![],
            spelling: Task::ready(()),
            offered: None,
            cursor_shown: true,
            blink: Task::ready(()),
            _watch,
        }
    }

    /// A text area.
    pub fn lines(mut self) -> Self {
        self.lines = true;
        self
    }

    /// A text area where only Shift-Enter starts a new line.
    pub fn enters(mut self) -> Self {
        self.enters = true;
        self
    }

    /// What's typed or pasted past this many letters is left out.
    pub fn at_most(mut self, most: usize) -> Self {
        self.most = most;
        self
    }

    pub fn text(&self) -> &str {
        &self.text
    }

    /// Replaces it without saying so, as when something else is shown.
    pub fn set_text(&mut self, text: &str, cx: &mut Context<Self>) {
        if self.text == text {
            return;
        }
        self.text = text.into();
        self.selected = text.len()..text.len();
        (self.backwards, self.marked, self.column) = (false, None, None);
        self.undo.clear();
        self.redo.clear();
        self.last = Change::Other;
        self.forget_spelling();
        cx.notify();
    }

    /// Where a browser starts in a text area.
    pub fn go_to_start(&mut self, cx: &mut Context<Self>) {
        self.selected = 0..0;
        cx.notify();
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        window.focus(&self.focus, cx);
    }

    pub fn is_focused(&self, window: &Window) -> bool {
        self.focus.is_focused(window)
    }

    fn show_cursor(&mut self, cx: &mut Context<Self>) {
        self.cursor_shown = true;
        self.blink = cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(500))
                    .await;
                let still = this.update(cx, |this, cx| {
                    this.cursor_shown = !this.cursor_shown;
                    cx.notify();
                });
                if still.is_err() {
                    return;
                }
            }
        });
        cx.notify();
    }

    // MARK: - Where things are

    fn cursor(&self) -> usize {
        if self.backwards {
            self.selected.start
        } else {
            self.selected.end
        }
    }

    fn before(&self, at: usize) -> usize {
        self.text[..at]
            .grapheme_indices(true)
            .next_back()
            .map_or(0, |(i, _)| i)
    }

    fn after(&self, at: usize) -> usize {
        self.text[at..]
            .graphemes(true)
            .next()
            .map_or(at, |g| at + g.len())
    }

    fn word_before(&self, at: usize) -> usize {
        let mut words = self.text[..at].unicode_word_indices();
        words.next_back().map_or(0, |(i, _)| i)
    }

    fn word_after(&self, at: usize) -> usize {
        let next = self.text[at..].unicode_word_indices().next();
        next.map_or(self.text.len(), |(i, word)| at + i + word.len())
    }

    /// The word, space or mark at a place, for a double click.
    fn word_at(&self, at: usize) -> Range<usize> {
        let words = self.text.split_word_bound_indices();
        words
            .map(|(i, word)| i..i + word.len())
            .find(|word| word.contains(&at) || (word.end == at && at == self.text.len()))
            .unwrap_or(at..at)
    }

    /// Where each typed line starts, and how far down it is.
    fn rows(&self) -> impl Iterator<Item = (usize, Pixels, &WrappedLine)> {
        let (mut from, mut top) = (0, px(0.));
        self.laid_out.iter().map(move |line| {
            let this = (from, top, line);
            from += line.len() + 1;
            top += line.size(self.line_height).height;
            this
        })
    }

    fn place(&self, at: usize) -> Point<Pixels> {
        let mut last = Point::default();
        for (from, top, line) in self.rows() {
            if at < from {
                break;
            }
            let within = (at - from).min(line.len());
            if let Some(place) = line.position_for_index(within, self.line_height) {
                last = point(place.x, top + place.y);
            }
        }
        last
    }

    fn nearest(&self, place: Point<Pixels>) -> usize {
        if self.text.is_empty() {
            return 0;
        }
        if place.y < px(0.) && self.lines {
            return 0;
        }
        let mut end = 0;
        for (from, top, line) in self.rows() {
            let height = line.size(self.line_height).height;
            if place.y < top + height || !self.lines {
                let within = point(place.x, if self.lines { place.y - top } else { px(0.) });
                let (Ok(at) | Err(at)) = line.closest_index_for_position(within, self.line_height);
                return from + at;
            }
            end = from + line.len();
        }
        end
    }

    fn under(&self, mouse: Point<Pixels>) -> usize {
        self.nearest(mouse - self.bounds.origin + self.scrolled)
    }

    /// The ends of the row on screen that the cursor is in.
    fn row_ends(&self, at: usize) -> Range<usize> {
        let y = self.place(at).y;
        self.nearest(point(px(0.), y))..self.nearest(point(px(100_000.), y))
    }

    /// Under each misspelled word, evenly from one end to the other.
    fn dots(&self, origin: Point<Pixels>, unit: f32) -> Vec<PaintQuad> {
        let (across, apart) = (2. * unit, 4. * unit);
        let mut dots = vec![];
        for word in &self.misspelled {
            let (from, to) = (self.place(word.start), self.place(word.end));
            let Some((_, _, line)) = self.rows().filter(|row| row.0 <= word.start).last() else {
                continue;
            };
            let baseline = (self.line_height + line.ascent() - line.descent()) / 2.;
            let room = f32::from(to.x - from.x) - across;
            // A word is on one row unless it's longer than that.
            if room <= 0. {
                continue;
            }
            let gaps = (room / apart).ceil();
            for n in 0..=gaps as usize {
                let along = px(room / gaps * n as f32);
                let at = origin + from + point(along, baseline + px(unit));
                let dot = Bounds::new(at, size(px(across), px(across)));
                dots.push(fill(dot, srgb(MISSPELLED)).corner_radii(px(across / 2.)));
            }
        }
        dots
    }

    // MARK: - Moving and selecting

    fn go(&mut self, to: usize, cx: &mut Context<Self>) {
        self.selected = to..to;
        self.backwards = false;
        self.moved(cx);
    }

    fn select_to(&mut self, to: usize, cx: &mut Context<Self>) {
        let fixed = if self.backwards {
            self.selected.end
        } else {
            self.selected.start
        };
        self.backwards = to < fixed;
        self.selected = fixed.min(to)..fixed.max(to);
        self.moved(cx);
    }

    fn moved(&mut self, cx: &mut Context<Self>) {
        self.last = Change::Other;
        self.column = None;
        self.show_cursor(cx);
    }

    fn vertically(&mut self, by: f32, select: bool, cx: &mut Context<Self>) {
        let place = self.place(self.cursor());
        let column = self.column.unwrap_or(place.x);
        let y = place.y + self.line_height * by;
        let bottom = self
            .rows()
            .map(|(_, top, line)| top + line.size(self.line_height).height)
            .last();
        let to = if y < px(0.) {
            0
        } else if bottom.is_none_or(|bottom| y >= bottom) {
            self.text.len()
        } else {
            self.nearest(point(column, y))
        };
        if select {
            self.select_to(to, cx)
        } else {
            self.go(to, cx)
        }
        self.column = Some(column);
    }

    // MARK: - Changing

    fn change(&mut self, range: Range<usize>, with: &str, how: Change, cx: &mut Context<Self>) {
        // A run of typing is undone up to the last space.
        let run =
            how == self.last && how != Change::Other && !with.starts_with(char::is_whitespace);
        if !run {
            self.undo.push(Past {
                text: self.text.clone(),
                selected: self.selected.clone(),
            });
        }
        self.redo.clear();
        let with = if self.lines {
            with.replace("\r\n", "\n").replace('\r', "\n")
        } else {
            with.replace(['\r', '\n'], "")
        };
        let long = |text: &str| text.encode_utf16().count();
        let mut room = self
            .most
            .saturating_sub(long(&self.text) - long(&self.text[range.clone()]));
        let with: String = with
            .chars()
            .take_while(|letter| {
                let fits = letter.len_utf16() <= room;
                room = room.saturating_sub(letter.len_utf16());
                fits
            })
            .collect();
        self.text.replace_range(range.clone(), &with);
        let end = range.start + with.len();
        self.misspelled = std::mem::take(&mut self.misspelled)
            .into_iter()
            .filter_map(|word| after_change(word, &range, with.len()))
            .collect();
        // A word is looked at once it's done with.
        if with.ends_with(|letter: char| !letter.is_alphanumeric() && !"'’".contains(letter)) {
            self.spell(cx);
        }
        self.selected = end..end;
        self.backwards = false;
        self.marked = None;
        self.moved(cx);
        self.last = how;
        cx.emit(Said::Changed);
    }

    // MARK: - Spelling, and what macOS changes

    fn forget_spelling(&mut self) {
        self.misspelled.clear();
        self.spelling = Task::ready(());
        self.offered = None;
    }

    fn spell(&mut self, cx: &mut Context<Self>) {
        self.spelling = cx.spawn(async move |this, cx| {
            // Typing may have gone on by the time it's known.
            loop {
                let Ok(text) = this.update(cx, |this, _| this.text.clone()) else {
                    return;
                };
                let Ok(found) = platform::misspelled(&text).await else {
                    return;
                };
                let done = this.update(cx, |this, cx| {
                    if this.text != text {
                        return false;
                    }
                    let typing = this.cursor();
                    let words = found.iter().map(|word| this.range_from(word));
                    this.misspelled = words
                        .filter(|word| !(word.start..=word.end).contains(&typing))
                        .collect();
                    cx.notify();
                    true
                });
                if done.unwrap_or(true) {
                    return;
                }
            }
        });
    }

    /// Curls quotes, joins dashes and offers shortcuts' words, as they're switched on.
    fn substitute(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let at = self.cursor();
        for found in platform::substitutes(&self.text.clone()).into_iter().rev() {
            let range = self.range_from(&found.range);
            if !(range.start..=range.end).contains(&at) {
                continue;
            }
            if !found.offered {
                self.change(range, &found.with, Change::Other, cx);
                return;
            }
            let from = self.place(range.start);
            let to = self.place(range.end);
            let origin = self.bounds.origin - self.scrolled;
            let over =
                Bounds::from_corners(origin + from, origin + to + point(px(0.), self.line_height));
            let meant = (range, self.text.clone());
            self.offered = Some(meant.clone());
            let (this, cx) = (cx.weak_entity(), cx.to_async());
            platform::offer(&found.with, over, window, move |taken| {
                // It may be in the middle of being typed in.
                cx.spawn(async move |cx| {
                    this.update(cx, |this, cx| this.answered(meant, taken, cx))
                        .ok()
                })
                .detach();
            });
            return;
        }
    }

    /// Puts `taken` where it was offered, if nothing before what's been typed since has changed, and
    /// that's gone on to another word.
    fn answered(
        &mut self,
        (range, before): (Range<usize>, String),
        taken: Option<String>,
        cx: &mut Context<Self>,
    ) {
        let Some(taken) = taken else { return };
        let same = self.text.get(..range.end) == before.get(..range.end);
        let next = self
            .text
            .get(range.end..)
            .and_then(|rest| rest.chars().next());
        if !same || next.is_some_and(char::is_alphanumeric) {
            return;
        }
        let cursor = self.cursor();
        let after = cursor.saturating_sub(range.end);
        let end = range.start + taken.len();
        self.change(range, &taken, Change::Other, cx);
        let to = (end + after).min(self.text.len());
        self.go(to, cx);
    }

    fn erase(&mut self, to: usize, cx: &mut Context<Self>) {
        let range = if self.selected.is_empty() {
            self.cursor().min(to)..self.cursor().max(to)
        } else {
            self.selected.clone()
        };
        if !range.is_empty() {
            self.change(range, "", Change::Deleting, cx);
        }
    }

    fn step(&mut self, back: bool, cx: &mut Context<Self>) {
        let (from, to) = if back {
            (&mut self.undo, &mut self.redo)
        } else {
            (&mut self.redo, &mut self.undo)
        };
        let Some(past) = from.pop() else { return };
        to.push(Past {
            text: std::mem::replace(&mut self.text, past.text),
            selected: self.selected.clone(),
        });
        self.selected = past.selected;
        (self.backwards, self.marked) = (false, None);
        self.moved(cx);
        cx.emit(Said::Changed);
    }

    fn copy(&self, cx: &mut Context<Self>) {
        if !self.selected.is_empty() {
            let text = self.text[self.selected.clone()].to_string();
            cx.write_to_clipboard(ClipboardItem::new_string(text));
        }
    }

    fn paste(&mut self, cx: &mut Context<Self>) {
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            self.change(self.selected.clone(), &text, Change::Other, cx);
        }
    }

    // MARK: - The mouse

    fn mouse_down(&mut self, event: &MouseDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        cx.stop_propagation();
        window.focus(&self.focus, cx);
        window.prevent_default();
        let at = self.under(event.position);
        if event.modifiers.shift {
            self.select_to(at, cx);
            self.selecting = Some(self.selected.clone());
            return;
        }
        let range = match event.click_count {
            0 | 1 => at..at,
            2 => self.word_at(at),
            _ => {
                let start = self.text[..at].rfind('\n').map_or(0, |i| i + 1);
                start
                    ..self.text[at..]
                        .find('\n')
                        .map_or(self.text.len(), |i| at + i)
            }
        };
        self.go(range.end, cx);
        self.selected = range.clone();
        self.selecting = Some(range);
    }

    fn mouse_move(&mut self, event: &MouseMoveEvent, _: &mut Window, cx: &mut Context<Self>) {
        let Some(from) = self.selecting.clone() else {
            return;
        };
        if event.pressed_button != Some(MouseButton::Left) {
            self.selecting = None;
            return;
        }
        let at = self.under(event.position);
        // From a double click, a word at a time.
        let to = if from.is_empty() {
            at..at
        } else {
            self.word_at(at)
        };
        self.backwards = to.start < from.start;
        self.selected = from.start.min(to.start)..from.end.max(to.end);
        self.show_cursor(cx);
    }

    // MARK: - For macOS, which counts in UTF-16

    fn index_from_utf16(&self, offset: usize) -> usize {
        let mut seen = 0;
        for (i, letter) in self.text.char_indices() {
            if seen >= offset {
                return i;
            }
            seen += letter.len_utf16();
        }
        self.text.len()
    }

    fn to_utf16(&self, at: usize) -> usize {
        self.text[..at].encode_utf16().count()
    }

    fn range_from(&self, range: &Range<usize>) -> Range<usize> {
        self.index_from_utf16(range.start)..self.index_from_utf16(range.end)
    }

    fn range_to(&self, range: &Range<usize>) -> Range<usize> {
        self.to_utf16(range.start)..self.to_utf16(range.end)
    }

    fn runs(&self, text: &str, style: &gpui::TextStyle, color: Hsla) -> Vec<TextRun> {
        let run = TextRun {
            len: text.len(),
            font: style.font(),
            color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let Some(marked) = &self.marked else {
            return vec![run];
        };
        let underline = Some(UnderlineStyle {
            color: Some(color),
            thickness: px(1.),
            wavy: false,
        });
        [
            TextRun {
                len: marked.start,
                ..run.clone()
            },
            TextRun {
                len: marked.len(),
                underline,
                ..run.clone()
            },
            TextRun {
                len: text.len() - marked.end,
                ..run
            },
        ]
        .into_iter()
        .filter(|run| run.len > 0)
        .collect()
    }
}

impl EntityInputHandler for Input {
    fn text_for_range(
        &mut self,
        range: Range<usize>,
        actual: &mut Option<Range<usize>>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from(&range);
        actual.replace(self.range_to(&range));
        Some(self.text[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _: bool,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to(&self.selected),
            reversed: self.backwards,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range: Range<usize>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected = self.range_from(&range);
        self.backwards = false;
        self.moved(cx);
    }

    fn text_length_utf16(&mut self, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(self.to_utf16(self.text.len()))
    }

    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marked.as_ref().map(|range| self.range_to(range))
    }

    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marked = None;
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        with: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let typed = range.is_none() && self.marked.is_none();
        let range = range
            .map(|range| self.range_from(&range))
            .or(self.marked.clone());
        self.change(
            range.unwrap_or(self.selected.clone()),
            with,
            Change::Typing,
            cx,
        );
        if self.offered.take().is_some() {
            platform::end_offer(window);
        }
        if typed {
            self.substitute(window, cx);
        }
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range: Option<Range<usize>>,
        with: &str,
        selected: Option<Range<usize>>,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range
            .map(|range| self.range_from(&range))
            .or(self.marked.clone());
        let range = range.unwrap_or(self.selected.clone());
        self.change(range.clone(), with, Change::Typing, cx);
        let start = range.start;
        self.marked = (!with.is_empty()).then(|| start..start + with.len());
        if let Some(selected) = selected {
            let base = self.to_utf16(start);
            let within = |n: usize| self.index_from_utf16(base + n).min(start + with.len());
            self.selected = within(selected.start)..within(selected.end);
        }
    }

    fn bounds_for_range(
        &mut self,
        range: Range<usize>,
        bounds: Bounds<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from(&range);
        let (from, to) = (self.place(range.start), self.place(range.end));
        let origin = bounds.origin - self.scrolled;
        let end = if from.y == to.y { to } else { from };
        Some(Bounds::from_corners(
            origin + from,
            origin + end + point(px(0.), self.line_height),
        ))
    }

    fn character_index_for_point(
        &mut self,
        point: Point<Pixels>,
        _: &mut Window,
        _: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.to_utf16(self.under(point)))
    }
}

struct Text(Entity<Input>);

struct Drawn {
    lines: Vec<WrappedLine>,
    selection: Vec<PaintQuad>,
    dots: Vec<PaintQuad>,
    cursor: Option<PaintQuad>,
    origin: Point<Pixels>,
}

impl Element for Text {
    type RequestLayoutState = ();
    type PrepaintState = Drawn;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        style.size.height = if self.0.read(cx).lines {
            relative(1.).into()
        } else {
            window.line_height().into()
        };
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Drawn {
        let style = window.text_style();
        let (font_size, line_height) = (
            style.font_size.to_pixels(window.rem_size()),
            window.line_height(),
        );
        self.0.update(cx, |input, _| {
            let empty = input.text.is_empty();
            let shown = if empty {
                input.placeholder.clone()
            } else {
                SharedString::from(&input.text)
            };
            let color = if empty { c(GRAY_500) } else { style.color };
            let runs = if empty {
                vec![TextRun {
                    len: shown.len(),
                    font: style.font(),
                    color,
                    background_color: None,
                    underline: None,
                    strikethrough: None,
                }]
            } else {
                input.runs(&shown, &style, color)
            };
            let wrap = input.lines.then_some(bounds.size.width);
            let shape = |text, runs: &[TextRun]| {
                let shaped = window
                    .text_system()
                    .shape_text(text, font_size, runs, wrap, None);
                shaped.map(|lines| lines.into_vec()).unwrap_or_default()
            };
            let lines = shape(shown.clone(), &runs);
            input.laid_out = if empty {
                shape(SharedString::default(), &[])
            } else {
                shape(shown, &runs)
            };
            (input.bounds, input.line_height) = (bounds, line_height);

            let cursor = input.place(input.cursor());
            let width = px(1.);
            let scrolled = &mut input.scrolled;
            if input.focus.is_focused(window) {
                let (w, h) = (bounds.size.width, bounds.size.height);
                scrolled.x = if input.lines {
                    px(0.)
                } else {
                    scrolled.x.min(cursor.x).max(cursor.x + width - w)
                };
                scrolled.y = scrolled.y.min(cursor.y).max(cursor.y + line_height - h);
            } else if !input.lines {
                scrolled.x = px(0.);
            }
            // No further than the end of the text.
            let content = input.laid_out.iter().map(|line| line.size(line_height));
            let (wide, tall) = content.fold((px(0.), px(0.)), |(w, h), line| {
                (w.max(line.width), h + line.height)
            });
            scrolled.x = scrolled.x.min(wide + width - bounds.size.width).max(px(0.));
            scrolled.y = scrolled.y.min(tall - bounds.size.height).max(px(0.));
            let origin = bounds.origin - *scrolled;

            let mut selection = vec![];
            if !input.selected.is_empty() && input.focus.is_focused(window) {
                let (from, to) = (
                    input.place(input.selected.start),
                    input.place(input.selected.end),
                );
                let mut y = from.y;
                while y <= to.y {
                    let left = if y == from.y { from.x } else { px(0.) };
                    let right = if y == to.y { to.x } else { bounds.size.width };
                    selection.push(fill(
                        Bounds::new(origin + point(left, y), size(right - left, line_height)),
                        ca(BLUE_400, 0.45),
                    ));
                    y += line_height;
                }
            }
            let dots = if input.focus.is_focused(window) {
                input.dots(origin, f32::from(window.rem_size()) / 16.)
            } else {
                vec![]
            };
            let blinking =
                input.focus.is_focused(window) && window.is_window_active() && input.cursor_shown;
            let cursor = (blinking && input.selected.is_empty()).then(|| {
                let height = font_size * 1.2;
                let at = origin + cursor + point(px(0.), (line_height - height) / 2.);
                fill(Bounds::new(at, size(width, height)), style.color)
            });
            Drawn {
                lines,
                selection,
                dots,
                cursor,
                origin,
            }
        })
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        drawn: &mut Drawn,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(bounds, self.0.clone()), cx);
        let line_height = window.line_height();
        // Letters reach a little outside their line.
        let edge = point(px(1.), px(3.));
        let clip = Bounds::from_corners(bounds.origin - edge, bounds.bottom_right() + edge);
        window.with_content_mask(Some(gpui::ContentMask { bounds: clip }), |window| {
            for quad in drawn.selection.drain(..) {
                window.paint_quad(quad);
            }
            let mut at = drawn.origin;
            for line in &drawn.lines {
                line.paint(at, line_height, gpui::TextAlign::Left, None, window, cx)
                    .ok();
                at.y += line.size(line_height).height;
            }
            for dot in drawn.dots.drain(..) {
                window.paint_quad(dot);
            }
            if let Some(cursor) = drawn.cursor.take() {
                window.paint_quad(cursor);
            }
        });
    }
}

fn toggle(smart: Smart, cx: &mut App) {
    platform::toggle_smart(smart);
    crate::menus::show(cx);
}

impl Render for Input {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        macro_rules! does {
            ($field:expr, $($action:ty => |$this:ident, $cx:ident| $what:expr),* $(,)?) => {
                $field$(.on_action(cx.listener(|$this, _: &$action, _, $cx| $what)))*
            };
        }
        let field = div()
            .key_context(if self.lines { "Text lines" } else { "Text" })
            .track_focus(&self.focus)
            .placed()
            .size_full()
            .cursor(CursorStyle::IBeam)
            .on_mouse_down(MouseButton::Left, cx.listener(Self::mouse_down))
            .on_mouse_move(cx.listener(Self::mouse_move))
            .on_key_down(cx.listener(|this, event: &gpui::KeyDownEvent, _, cx| {
                let plain = event.keystroke.modifiers == gpui::Modifiers::default();
                match event.keystroke.key.as_str() {
                    "enter" if plain && !this.lines && this.marked.is_none() => {
                        cx.emit(Said::Enter)
                    }
                    "escape" if this.marked.is_none() => cx.emit(Said::Escape),
                    _ => {}
                }
            }));
        does!(field,
            Left => |this, cx| { let to = if this.selected.is_empty() { this.before(this.cursor()) } else { this.selected.start }; this.go(to, cx) },
            Right => |this, cx| { let to = if this.selected.is_empty() { this.after(this.cursor()) } else { this.selected.end }; this.go(to, cx) },
            Up => |this, cx| this.vertically(-1., false, cx),
            Down => |this, cx| this.vertically(1., false, cx),
            WordLeft => |this, cx| this.go(this.word_before(this.cursor()), cx),
            WordRight => |this, cx| this.go(this.word_after(this.cursor()), cx),
            Start => |this, cx| this.go(this.row_ends(this.cursor()).start, cx),
            End => |this, cx| this.go(this.row_ends(this.cursor()).end, cx),
            Top => |this, cx| this.go(0, cx),
            Bottom => |this, cx| this.go(this.text.len(), cx),
            SelectLeft => |this, cx| this.select_to(this.before(this.cursor()), cx),
            SelectRight => |this, cx| this.select_to(this.after(this.cursor()), cx),
            SelectUp => |this, cx| this.vertically(-1., true, cx),
            SelectDown => |this, cx| this.vertically(1., true, cx),
            SelectWordLeft => |this, cx| this.select_to(this.word_before(this.cursor()), cx),
            SelectWordRight => |this, cx| this.select_to(this.word_after(this.cursor()), cx),
            SelectStart => |this, cx| this.select_to(this.row_ends(this.cursor()).start, cx),
            SelectEnd => |this, cx| this.select_to(this.row_ends(this.cursor()).end, cx),
            SelectTop => |this, cx| this.select_to(0, cx),
            SelectBottom => |this, cx| this.select_to(this.text.len(), cx),
            Backspace => |this, cx| this.erase(this.before(this.cursor()), cx),
            DeleteForward => |this, cx| this.erase(this.after(this.cursor()), cx),
            DeleteWord => |this, cx| this.erase(this.word_before(this.cursor()), cx),
            DeleteWordForward => |this, cx| this.erase(this.word_after(this.cursor()), cx),
            DeleteToStart => |this, cx| this.erase(this.row_ends(this.cursor()).start, cx),
            DeleteToEnd => |this, cx| this.erase(this.row_ends(this.cursor()).end, cx),
            Delete => |this, cx| if !this.selected.is_empty() { this.erase(0, cx) },
            NewLine => |this, cx| this.change(this.selected.clone(), "\n", Change::Typing, cx),
            Enter => |this, cx| if this.enters {
                cx.emit(Said::Enter)
            } else {
                this.change(this.selected.clone(), "\n", Change::Typing, cx)
            },
            Undo => |this, cx| this.step(true, cx),
            Redo => |this, cx| this.step(false, cx),
            Copy => |this, cx| this.copy(cx),
            Cut => |this, cx| { this.copy(cx); if !this.selected.is_empty() { this.erase(0, cx) } },
            Paste => |this, cx| this.paste(cx),
            PastePlain => |this, cx| this.paste(cx),
            SmartQuotes => |_this, cx| toggle(Smart::Quotes, cx),
            SmartDashes => |_this, cx| toggle(Smart::Dashes, cx),
            TextReplacement => |_this, cx| toggle(Smart::Replacement, cx),
            StartSpeaking => |this, cx| match &this.text[this.selected.clone()] {
                // There's the rest of the window to read.
                "" => cx.propagate(),
                text => platform::read_aloud(text),
            },
            SelectAll => |this, cx| { this.go(0, cx); this.select_to(this.text.len(), cx) },
        )
        .child(Text(cx.entity()))
    }
}
