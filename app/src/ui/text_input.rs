use std::ops::Range;

use crate::theme::Theme;
use gpui::{
    App, Bounds, ClipboardItem, Context, CursorStyle, ElementId, ElementInputHandler, Entity,
    EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId, KeyBinding, LayoutId,
    MouseButton, MouseDownEvent, MouseMoveEvent, MouseUpEvent, PaintQuad, Pixels, Point,
    ShapedLine, SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, actions, div,
    fill, point, prelude::*, px, relative, size,
};
use unicode_segmentation::*;

actions!(
    text_input,
    [
        Backspace,
        Delete,
        Left,
        Right,
        SelectLeft,
        SelectRight,
        SelectAll,
        Home,
        End,
        ShowCharacterPalette,
        Paste,
        Cut,
        Copy,
        Submit,
        InsertBreak,
        WordLeft,
        WordRight,
        SelectWordLeft,
        SelectWordRight,
        SelectHome,
        SelectEnd,
        DeleteWordLeft,
        DeleteToStart,
    ]
);

pub struct TextInput {
    focus_handle: FocusHandle,
    content: SharedString,
    placeholder: SharedString,
    translate: bool,
    selected_range: Range<usize>,
    selection_reversed: bool,
    marked_range: Option<Range<usize>>,
    last_layout: Vec<(usize, ShapedLine)>,
    multiline: bool,
    last_bounds: Option<Bounds<Pixels>>,
    is_selecting: bool,
    masked: bool,
    submits_empty: bool,
    scroll_x: Pixels,
    colored: Option<fn(&str) -> Vec<Range<usize>>>,
    caret_since: std::time::Instant,
    caret_at: (usize, usize),
    caret_tick: Option<gpui::Task<()>>,
}

/// The caret shows for this long, then hides for as long.
const BLINK: std::time::Duration = std::time::Duration::from_millis(530);

fn caret_shown(since: std::time::Duration) -> bool {
    (since.as_millis() / BLINK.as_millis()).is_multiple_of(2)
}

pub enum InputEvent {
    Submit(String),
    Changed,
    PastedImage(std::path::PathBuf),
}

impl EventEmitter<InputEvent> for TextInput {}

// A field's own bindings run before any key listener around it. A list that is
// steered from a field sits in a "Picker" context and handles these instead;
// `cx.propagate()` hands the key back to the field.
actions!(picker, [PickUp, PickDown, PickEnter]);

pub fn bind_keys(cx: &mut App) {
    cx.bind_keys([
        KeyBinding::new("backspace", Backspace, Some("TextInput")),
        KeyBinding::new("delete", Delete, Some("TextInput")),
        KeyBinding::new("left", Left, Some("TextInput")),
        KeyBinding::new("right", Right, Some("TextInput")),
        KeyBinding::new("shift-left", SelectLeft, Some("TextInput")),
        KeyBinding::new("shift-right", SelectRight, Some("TextInput")),
        KeyBinding::new(key!("a"), SelectAll, Some("TextInput")),
        KeyBinding::new(key!("v"), Paste, Some("TextInput")),
        KeyBinding::new(key!("c"), Copy, Some("TextInput")),
        KeyBinding::new(key!("x"), Cut, Some("TextInput")),
        KeyBinding::new("home", Home, Some("TextInput")),
        KeyBinding::new("end", End, Some("TextInput")),
        KeyBinding::new("shift-enter", InsertBreak, Some("TextInput")),
        KeyBinding::new("enter", Submit, Some("TextInput")),
        KeyBinding::new("alt-left", WordLeft, Some("TextInput")),
        KeyBinding::new("alt-right", WordRight, Some("TextInput")),
        KeyBinding::new("ctrl-left", WordLeft, Some("TextInput")),
        KeyBinding::new("ctrl-right", WordRight, Some("TextInput")),
        KeyBinding::new("shift-alt-left", SelectWordLeft, Some("TextInput")),
        KeyBinding::new("shift-alt-right", SelectWordRight, Some("TextInput")),
        KeyBinding::new("shift-ctrl-left", SelectWordLeft, Some("TextInput")),
        KeyBinding::new("shift-ctrl-right", SelectWordRight, Some("TextInput")),
        KeyBinding::new("cmd-left", Home, Some("TextInput")),
        KeyBinding::new("cmd-right", End, Some("TextInput")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-a", Home, Some("TextInput")),
        #[cfg(target_os = "macos")]
        KeyBinding::new("ctrl-e", End, Some("TextInput")),
        KeyBinding::new("up", Home, Some("TextInput")),
        KeyBinding::new("down", End, Some("TextInput")),
        KeyBinding::new("shift-home", SelectHome, Some("TextInput")),
        KeyBinding::new("shift-end", SelectEnd, Some("TextInput")),
        KeyBinding::new("shift-cmd-left", SelectHome, Some("TextInput")),
        KeyBinding::new("shift-cmd-right", SelectEnd, Some("TextInput")),
        KeyBinding::new("alt-backspace", DeleteWordLeft, Some("TextInput")),
        KeyBinding::new("ctrl-backspace", DeleteWordLeft, Some("TextInput")),
        KeyBinding::new("cmd-backspace", DeleteToStart, Some("TextInput")),
        KeyBinding::new("ctrl-cmd-space", ShowCharacterPalette, Some("TextInput")),
        KeyBinding::new("up", PickUp, Some("Picker > TextInput")),
        KeyBinding::new("down", PickDown, Some("Picker > TextInput")),
        KeyBinding::new("enter", PickEnter, Some("Picker > TextInput")),
    ]);
}

impl TextInput {
    pub fn new(placeholder: impl Into<SharedString>, cx: &mut Context<Self>) -> Self {
        Self {
            focus_handle: cx.focus_handle(),
            content: "".into(),
            placeholder: placeholder.into(),
            translate: false,
            selected_range: 0..0,
            selection_reversed: false,
            marked_range: None,
            last_layout: vec![],
            multiline: false,
            last_bounds: None,
            is_selecting: false,
            masked: false,
            submits_empty: false,
            scroll_x: px(0.),
            colored: None,
            caret_since: std::time::Instant::now(),
            caret_at: (0, 0),
            caret_tick: None,
        }
    }

    /// Shows the parts of the text that `find` returns in the link color.
    pub fn colored(mut self, find: fn(&str) -> Vec<Range<usize>>) -> Self {
        self.colored = Some(find);
        self
    }

    pub fn multiline(mut self) -> Self {
        self.multiline = true;
        self
    }

    fn insert_break(&mut self, _: &InsertBreak, window: &mut Window, cx: &mut Context<Self>) {
        if self.multiline { self.replace_text_in_range(None, "\n", window, cx); }
    }

    pub fn translated(mut self) -> Self {
        self.translate = true;
        self
    }

    pub fn masked(mut self) -> Self {
        self.masked = true;
        self
    }

    pub fn submits_empty(mut self) -> Self {
        self.submits_empty = true;
        self
    }

    pub fn tab_stop(mut self) -> Self {
        self.focus_handle = self.focus_handle.clone().tab_stop(true);
        self
    }

    pub fn set_placeholder(&mut self, placeholder: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.placeholder = placeholder.into();
        cx.notify();
    }

    pub fn selection(&self) -> std::ops::Range<usize> {
        self.selected_range.clone()
    }

    pub fn set_dictated(&mut self, text: String, selection: std::ops::Range<usize>, cx: &mut Context<Self>) {
        self.set_text(text, cx);
        self.selected_range = selection;
    }

    pub fn set_text(&mut self, text: impl Into<SharedString>, cx: &mut Context<Self>) {
        self.content = text.into();
        let end = self.content.len();
        self.selected_range = end..end;
        self.marked_range = None;
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn shown(&self) -> SharedString {
        if self.masked { SharedString::from("*".repeat(self.content.len())) } else { self.content.clone() }
    }

    pub fn fits_compact_row(&self) -> bool {
        let mut cells = 0;
        for c in self.content.chars() {
            if c == '\n' { return false; }
            cells += if c.is_ascii() { 1 } else { 2 };
            if cells > 32 { return false; }
        }
        true
    }

    pub fn text(&self) -> &str {
        &self.content
    }

    pub fn is_empty(&self) -> bool {
        self.content.is_empty()
    }

    pub fn clear(&mut self, cx: &mut Context<Self>) {
        self.content = "".into();
        self.selected_range = 0..0;
        self.marked_range = None;
        cx.notify();
    }

    fn submit(&mut self, _: &Submit, _: &mut Window, cx: &mut Context<Self>) {
        let text = self.content.trim().to_string();
        if !text.is_empty() || self.submits_empty {
            cx.emit(InputEvent::Submit(text));
        }
    }

    fn left(&mut self, _: &Left, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.previous_boundary(self.cursor_offset()), window, cx);
        } else {
            self.move_to(self.selected_range.start, window, cx)
        }
    }

    fn right(&mut self, _: &Right, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.move_to(self.next_boundary(self.selected_range.end), window, cx);
        } else {
            self.move_to(self.selected_range.end, window, cx)
        }
    }

    fn select_left(&mut self, _: &SelectLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.previous_boundary(self.cursor_offset()), window, cx);
    }

    fn select_right(&mut self, _: &SelectRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.next_boundary(self.cursor_offset()), window, cx);
    }

    fn select_all(&mut self, _: &SelectAll, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
        self.select_to(self.content.len(), window, cx)
    }

    fn word_start(&self, offset: usize) -> usize {
        let mut idx = 0;
        let mut found = 0;
        for (i, w) in self.content.split_word_bound_indices() {
            if i >= offset { break; }
            if w.chars().any(|c| c.is_alphanumeric()) { found = i; }
            idx = i;
        }
        let _ = idx;
        found
    }

    fn word_end(&self, offset: usize) -> usize {
        for (i, w) in self.content.split_word_bound_indices() {
            let e = i + w.len();
            if e > offset && w.chars().any(|c| c.is_alphanumeric()) { return e; }
        }
        self.content.len()
    }

    fn word_left(&mut self, _: &WordLeft, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.word_start(self.selected_range.start.min(self.cursor_offset()));
        self.move_to(t, window, cx);
    }

    fn word_right(&mut self, _: &WordRight, window: &mut Window, cx: &mut Context<Self>) {
        let t = self.word_end(self.selected_range.end.max(self.cursor_offset()));
        self.move_to(t, window, cx);
    }

    fn select_word_left(&mut self, _: &SelectWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_start(self.cursor_offset()), window, cx);
    }

    fn select_word_right(&mut self, _: &SelectWordRight, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.word_end(self.cursor_offset()), window, cx);
    }

    fn select_home(&mut self, _: &SelectHome, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(0, window, cx);
    }

    fn select_end(&mut self, _: &SelectEnd, window: &mut Window, cx: &mut Context<Self>) {
        self.select_to(self.content.len(), window, cx);
    }

    fn delete_word_left(&mut self, _: &DeleteWordLeft, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(self.word_start(self.cursor_offset()), window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete_to_start(&mut self, _: &DeleteToStart, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            self.select_to(0, window, cx);
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn home(&mut self, _: &Home, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(0, window, cx);
    }

    fn end(&mut self, _: &End, window: &mut Window, cx: &mut Context<Self>) {
        self.move_to(self.content.len(), window, cx);
    }

    fn backspace(&mut self, _: &Backspace, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let prev = self.previous_boundary(self.cursor_offset());
            if self.cursor_offset() == prev {
                window.play_system_bell();
                return;
            }
            self.select_to(prev, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn delete(&mut self, _: &Delete, window: &mut Window, cx: &mut Context<Self>) {
        if self.selected_range.is_empty() {
            let next = self.next_boundary(self.cursor_offset());
            if self.cursor_offset() == next {
                window.play_system_bell();
                return;
            }
            self.select_to(next, window, cx)
        }
        self.replace_text_in_range(None, "", window, cx)
    }

    fn on_mouse_down(
        &mut self,
        event: &MouseDownEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        window.focus(&self.focus_handle, cx);
        self.is_selecting = true;
        window.request_virtual_keyboard();

        let at = self.index_for_mouse_position(event.position);
        if event.click_count >= 3 {
            self.move_to(0, window, cx);
            self.select_to(self.content.len(), window, cx);
        } else if event.click_count == 2 {
            let a = self.word_start(at + 1).min(at);
            let a = if a > at { at } else { a };
            let b = self.word_end(at.saturating_sub(0)).max(at);
            self.move_to(a, window, cx);
            self.select_to(b, window, cx);
        } else if event.modifiers.shift {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        } else {
            self.move_to(self.index_for_mouse_position(event.position), window, cx)
        }
    }

    fn on_mouse_up(&mut self, _: &MouseUpEvent, _window: &mut Window, _: &mut Context<Self>) {
        self.is_selecting = false;
    }

    fn on_mouse_move(
        &mut self,
        event: &MouseMoveEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if self.is_selecting {
            self.select_to(self.index_for_mouse_position(event.position), window, cx);
        }
    }

    fn show_character_palette(
        &mut self,
        _: &ShowCharacterPalette,
        window: &mut Window,
        _: &mut Context<Self>,
    ) {
        window.show_character_palette();
    }

    fn paste(&mut self, _: &Paste, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(item) = cx.read_from_clipboard() {
            for entry in item.entries() {
                if let gpui::ClipboardEntry::Image(image) = entry {
                    let ext = image.format.mime_type().rsplit('/').next().unwrap_or("png").replace("svg+xml", "svg");
                    let dir = dirs::home_dir().unwrap_or_default().join(".vouy").join("attachments");
                    let _ = std::fs::create_dir_all(&dir);
                    let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis()).unwrap_or(0);
                    let path = dir.join(format!("pasted-{stamp}.{ext}"));
                    if std::fs::write(&path, &image.bytes).is_ok() {
                        cx.emit(InputEvent::PastedImage(path));
                    }
                    return;
                }
            }
        }
        if let Some(text) = cx.read_from_clipboard().and_then(|item| item.text()) {
            let text = text.replace("\r\n", "\n").replace('\r', "\n");
            let pasted = if self.multiline { text } else { text.replace('\n', " ") };
            self.replace_text_in_range(None, &pasted, window, cx);
        }
    }

    fn copy(&mut self, _: &Copy, _: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
        }
    }
    fn cut(&mut self, _: &Cut, window: &mut Window, cx: &mut Context<Self>) {
        if !self.selected_range.is_empty() && !self.masked {
            cx.write_to_clipboard(ClipboardItem::new_string(
                self.content[self.selected_range.clone()].to_string(),
            ));
            self.replace_text_in_range(None, "", window, cx)
        }
    }

    fn move_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        self.selected_range = offset..offset;
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    /// Whether the caret is in its visible half. Typing or moving starts it over,
    /// and it only ticks in the field that has the keyboard.
    fn blink(&mut self, active: bool, cx: &mut Context<Self>) -> bool {
        if !active {
            self.caret_tick = None;
            self.caret_at = (usize::MAX, 0);
            return false;
        }
        let at = (self.cursor_offset(), self.content.len());
        if at != self.caret_at {
            self.caret_at = at;
            self.caret_since = std::time::Instant::now();
            self.caret_tick = None;
        }
        let since = self.caret_since.elapsed();
        if self.caret_tick.is_none() {
            let left = BLINK.as_millis() - since.as_millis() % BLINK.as_millis();
            self.caret_tick = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(left as u64 + 5)).await;
                let _ = this.update(cx, |input, cx| {
                    input.caret_tick = None;
                    cx.notify();
                });
            }));
        }
        caret_shown(since)
    }

    fn cursor_offset(&self) -> usize {
        if self.selection_reversed {
            self.selected_range.start
        } else {
            self.selected_range.end
        }
    }

    fn index_for_mouse_position(&self, position: Point<Pixels>) -> usize {
        if self.content.is_empty() {
            return 0;
        }

        let Some(bounds) = self.last_bounds else { return 0 };
        let row = ((position.y - bounds.top()) / px(22.)) as usize;
        let Some((start, line)) = self.last_layout.get(row).or_else(|| self.last_layout.last()) else { return 0 };
        let at = (*start + line.closest_index_for_x(position.x - bounds.left() + self.scroll_x)).min(self.content.len());
        (0..=at).rev().find(|at| self.content.is_char_boundary(*at)).unwrap_or(0)
    }

    fn select_to(&mut self, offset: usize, window: &Window, cx: &mut Context<Self>) {
        if self.selection_reversed {
            self.selected_range.start = offset
        } else {
            self.selected_range.end = offset
        };
        if self.selected_range.end < self.selected_range.start {
            self.selection_reversed = !self.selection_reversed;
            self.selected_range = self.selected_range.end..self.selected_range.start;
        }
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify()
    }

    fn offset_from_utf16(&self, offset: usize) -> usize {
        let mut utf8_offset = 0;
        let mut utf16_count = 0;

        for ch in self.content.chars() {
            if utf16_count >= offset {
                break;
            }
            utf16_count += ch.len_utf16();
            utf8_offset += ch.len_utf8();
        }

        utf8_offset
    }

    fn offset_to_utf16(&self, offset: usize) -> usize {
        let mut utf16_offset = 0;
        let mut utf8_count = 0;

        for ch in self.content.chars() {
            if utf8_count >= offset {
                break;
            }
            utf8_count += ch.len_utf8();
            utf16_offset += ch.len_utf16();
        }

        utf16_offset
    }

    fn range_to_utf16(&self, range: &Range<usize>) -> Range<usize> {
        self.offset_to_utf16(range.start)..self.offset_to_utf16(range.end)
    }

    fn range_from_utf16(&self, range_utf16: &Range<usize>) -> Range<usize> {
        self.offset_from_utf16(range_utf16.start)..self.offset_from_utf16(range_utf16.end)
    }

    fn previous_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .rev()
            .find_map(|(idx, _)| (idx < offset).then_some(idx))
            .unwrap_or(0)
    }

    fn next_boundary(&self, offset: usize) -> usize {
        self.content
            .grapheme_indices(true)
            .find_map(|(idx, _)| (idx > offset).then_some(idx))
            .unwrap_or(self.content.len())
    }

}

impl EntityInputHandler for TextInput {
    fn text_for_range(
        &mut self,
        range_utf16: Range<usize>,
        actual_range: &mut Option<Range<usize>>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<String> {
        let range = self.range_from_utf16(&range_utf16);
        actual_range.replace(self.range_to_utf16(&range));
        Some(self.content[range].to_string())
    }

    fn selected_text_range(
        &mut self,
        _ignore_disabled_input: bool,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<UTF16Selection> {
        Some(UTF16Selection {
            range: self.range_to_utf16(&self.selected_range),
            reversed: self.selection_reversed,
        })
    }

    fn set_selected_text_range(
        &mut self,
        range_utf16: Range<usize>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.selected_range = self.range_from_utf16(&range_utf16);
        self.selection_reversed = false;
        window.notify_text_selection_changed(&self.focus_handle);
        cx.notify();
    }

    fn text_length_utf16(
        &mut self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        Some(self.content.encode_utf16().count())
    }

    fn marked_text_range(
        &self,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Range<usize>> {
        self.marked_range
            .as_ref()
            .map(|range| self.range_to_utf16(range))
    }

    fn unmark_text(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.marked_range = None;
        window.notify_text_input_changed(&self.focus_handle);
        cx.notify();
    }

    fn replace_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        self.selected_range = range.start + new_text.len()..range.start + new_text.len();
        self.selection_reversed = false;
        self.marked_range.take();
        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn replace_and_mark_text_in_range(
        &mut self,
        range_utf16: Option<Range<usize>>,
        new_text: &str,
        new_selected_range_utf16: Option<Range<usize>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let range = range_utf16
            .as_ref()
            .map(|range_utf16| self.range_from_utf16(range_utf16))
            .or(self.marked_range.clone())
            .unwrap_or(self.selected_range.clone());

        self.content =
            (self.content[0..range.start].to_owned() + new_text + &self.content[range.end..])
                .into();
        if !new_text.is_empty() {
            self.marked_range = Some(range.start..range.start + new_text.len());
        } else {
            self.marked_range = None;
        }
        let insertion_start_utf16 = self.offset_to_utf16(range.start);
        let inserted_length_utf16 = new_text.encode_utf16().count();
        self.selected_range = new_selected_range_utf16
            .map(|selected| {
                self.range_from_utf16(
                    &(insertion_start_utf16 + selected.start.min(inserted_length_utf16)
                        ..insertion_start_utf16 + selected.end.min(inserted_length_utf16)),
                )
            })
            .unwrap_or_else(|| range.start + new_text.len()..range.start + new_text.len());
        self.selection_reversed = false;

        window.notify_text_input_changed(&self.focus_handle);
        cx.emit(InputEvent::Changed);
        cx.notify();
    }

    fn bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let range = self.range_from_utf16(&range_utf16);
        let (row, (start, line)) = self.last_layout.iter().enumerate().rev().find(|(_, (start, _))| *start <= range.start)?;
        let x = |index: usize| bounds.left() - self.scroll_x + line.x_for_index((index - start).min(line.text.len()));
        let y = bounds.top() + px(row as f32 * 22.);
        Some(Bounds::from_corners(point(x(range.start), y), point(x(range.end), y + px(22.))))
    }

    fn selection_bounds_for_range(
        &mut self,
        range_utf16: Range<usize>,
        bounds: Bounds<Pixels>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Vec<Bounds<Pixels>> {
        self.bounds_for_range(range_utf16, bounds, window, cx)
            .into_iter()
            .collect()
    }

    fn character_index_for_point(
        &mut self,
        point: gpui::Point<Pixels>,
        _window: &mut Window,
        _cx: &mut Context<Self>,
    ) -> Option<usize> {
        self.last_bounds?.localize(&point)?;
        Some(self.offset_to_utf16(self.index_for_mouse_position(point)))
    }
}

const MAX_ROWS: usize = 7;

// Soft breaks share an offset with the next row; only hard breaks consume a byte.
fn row_ranges(text: &str, mut breaks: Vec<usize>) -> Vec<Range<usize>> {
    breaks.sort_unstable();
    let mut breaks = breaks.into_iter().peekable();
    let mut rows = Vec::new();
    let mut start = 0;
    for part in text.split('\n') {
        let end = start + part.len();
        while let Some(index) = breaks.next_if(|&index| index <= end) {
            if start < index && index < end {
                rows.push(start..index);
                start = index;
            }
        }
        rows.push(start..end);
        start = end + 1;
    }
    rows
}

fn visual_rows(
    text: &SharedString,
    width: Pixels,
    font_size: Pixels,
    run: &TextRun,
    window: &Window,
) -> Vec<Range<usize>> {
    let mut breaks = Vec::new();
    let width = (width - px(3.)).max(px(1.)); // Leave room for the caret.
    if let Ok(lines) = window.text_system().shape_text(
        text.clone(), font_size, std::slice::from_ref(run), Some(width), None,
    ) {
        let mut offset = 0;
        for line in lines {
            for boundary in line.wrap_boundaries() {
                let run = &line.unwrapped_layout.runs[boundary.run_ix];
                breaks.push(offset + run.glyphs[boundary.glyph_ix].index);
            }
            offset += line.text.len() + 1;
        }
    }
    row_ranges(text, breaks)
}

fn cursor_row(rows: &[Range<usize>], cursor: usize) -> usize {
    rows.partition_point(|row| row.start <= cursor).saturating_sub(1)
}

/// Cuts a row where a color or an underline starts or ends: the length of each
/// piece, and whether it is colored and underlined.
fn pieces(row: Range<usize>, colored: &[Range<usize>], marked: &[Range<usize>]) -> Vec<(usize, bool, bool)> {
    let mut cuts: Vec<usize> = colored.iter().chain(marked).flat_map(|r| [r.start, r.end]).filter(|i| row.start < *i && *i < row.end).collect();
    cuts.extend([row.start, row.end]);
    cuts.sort_unstable();
    cuts.dedup();
    let on = |list: &[Range<usize>], at: usize| list.iter().any(|r| r.contains(&at));
    cuts.windows(2).map(|w| (w[1] - w[0], on(colored, w[0]), on(marked, w[0]))).collect()
}

struct TextElement {
    input: Entity<TextInput>,
}

struct PrepaintState {
    lines: Vec<(usize, ShapedLine)>,
    cursor: Option<PaintQuad>,
    selection: Vec<PaintQuad>,
    scroll_x: Pixels,
}

impl Element for TextElement {
    type RequestLayoutState = ();
    type PrepaintState = PrepaintState;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, Self::RequestLayoutState) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let input = self.input.read(cx);
        if !input.multiline || input.is_empty() {
            style.size.height = px(22.).into();
            return (window.request_layout(style, [], cx), ());
        }
        let text = input.shown();
        let text_style = window.text_style();
        let font_size = text_style.font_size.to_pixels(window.rem_size());
        let run = text_style.to_run(text.len());
        let layout = window.request_measured_layout(style, move |known, available, window, _| {
            let width = known.width.unwrap_or_else(|| match available.width {
                gpui::AvailableSpace::Definite(width) => width,
                _ => px(0.),
            });
            let count = if width > px(0.) {
                visual_rows(&text, width, font_size, &run, window).len()
            } else {
                text.split('\n').take(MAX_ROWS).count()
            };
            size(width, px(22. * count.min(MAX_ROWS) as f32))
        });
        (layout, ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let input = self.input.read(cx);
        let content = input.shown();
        let selected_range = input.selected_range.clone();
        let cursor = input.cursor_offset();
        let style = window.text_style();

        let (display_text, text_color) = if content.is_empty() {
            (if input.translate { crate::i18n::tr(&input.placeholder).into() } else { input.placeholder.clone() }, cx.global::<Theme>().muted)
        } else {
            (content, style.color)
        };

        let run = TextRun {
            len: display_text.len(),
            font: style.font(),
            color: text_color,
            background_color: None,
            underline: None,
            strikethrough: None,
        };
        let font_size = style.font_size.to_pixels(window.rem_size());
        let rows = if input.multiline && !input.is_empty() {
            visual_rows(&display_text, bounds.size.width, font_size, &run, window)
        } else {
            vec![0..display_text.find('\n').unwrap_or(display_text.len())]
        };
        let blue = crate::markdown::link_color(cx.global::<Theme>());
        let colored = input.colored.filter(|_| !input.masked && !input.is_empty()).map(|find| find(&display_text)).unwrap_or_default();
        let cursor_row = cursor_row(&rows, cursor);
        let visible_rows = ((f32::from(bounds.size.height) / 22.).round() as usize).clamp(1, MAX_ROWS);
        let first = (cursor_row + 1).saturating_sub(visible_rows);
        let mut lines = Vec::new();
        for range in rows.into_iter().skip(first).take(visible_rows) {
            let offset = range.start;
            let part = &display_text[range];
            let marks = input.marked_range.clone().into_iter().collect::<Vec<_>>();
            let runs: Vec<TextRun> = pieces(offset..offset + part.len(), &colored, &marks)
                .into_iter()
                .map(|(len, tinted, marked)| TextRun {
                    len,
                    color: if tinted { blue } else { run.color },
                    underline: marked.then_some(UnderlineStyle { color: Some(run.color), thickness: px(1.), wavy: false }),
                    ..run.clone()
                })
                .collect();
            let line = window.text_system().shape_line(part.to_owned().into(), font_size, &runs, None);
            lines.push((offset, line));
        }
        let mut scroll_x = input.scroll_x;
        let mut caret = None;
        if let Some((start, line)) = lines.get(cursor_row - first) {
            let x = line.x_for_index(cursor.saturating_sub(*start));
            scroll_x = scroll_x.max(x - bounds.size.width + px(3.)).min(x).max(px(0.));
            if input.multiline || line.width <= bounds.size.width { scroll_x = px(0.); }
            if selected_range.is_empty() {
                let y = bounds.top() + px((cursor_row - first) as f32 * 22.);
                caret = Some(fill(Bounds::new(point(bounds.left() + x - scroll_x, y + px(2.)), size(px(1.5), px(18.))), cx.global::<Theme>().text));
            }
        }
        // Keeps the caret off the first letter of the placeholder.
        if input.is_empty() { scroll_x = px(-4.); }
        let mut selection = vec![];
        for (row, (start, line)) in lines.iter().enumerate() {
            let a = selected_range.start.saturating_sub(*start).min(line.text.len());
            let b = selected_range.end.saturating_sub(*start).min(line.text.len());
            if b > a {
                let left = bounds.left() - scroll_x;
                let y = bounds.top() + px(row as f32 * 22.);
                selection.push(fill(Bounds::from_corners(point(left + line.x_for_index(a), y),
                    point(left + line.x_for_index(b), y + px(22.))), cx.global::<Theme>().selection));
            }
        }
        PrepaintState { lines, cursor: caret, selection, scroll_x }
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&gpui::InspectorElementId>,
        bounds: Bounds<Pixels>,
        _request_layout: &mut Self::RequestLayoutState,
        prepaint: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        let focus_handle = self.input.read(cx).focus_handle.clone();
        window.handle_input(
            &focus_handle,
            ElementInputHandler::new(bounds, self.input.clone()),
            cx,
        );
        for selection in prepaint.selection.drain(..) {
            window.paint_quad(selection)
        }
        let lines = std::mem::take(&mut prepaint.lines);
        let scroll_x = prepaint.scroll_x;
        let origin = point(bounds.left() - scroll_x, bounds.top());
        let input_entity = self.input.clone();
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase == gpui::DispatchPhase::Capture {
                input_entity.update(cx, |i, cx| {
                    if i.is_selecting {
                        let at = i.index_for_mouse_position(e.position);
                        i.select_to(at, window, cx);
                    }
                });
            }
        });
        let input_entity = self.input.clone();
        window.on_mouse_event(move |_: &MouseUpEvent, phase, _w, cx| {
            if phase == gpui::DispatchPhase::Capture {
                input_entity.update(cx, |i, _| i.is_selecting = false);
            }
        });
        for (row, (_, line)) in lines.iter().enumerate() {
            let pos = point(origin.x, origin.y + px(row as f32 * 22.));
            let _ = line.paint(pos, window.line_height(), gpui::TextAlign::Left, None, window, cx);
        }

        let blinks = focus_handle.is_focused(window) && window.is_window_active();
        let shown = self.input.update(cx, |input, cx| input.blink(blinks, cx));
        if shown && let Some(cursor) = prepaint.cursor.take() {
            window.paint_quad(cursor);
        }

        self.input.update(cx, |input, _cx| {
            input.last_layout = lines;
            input.last_bounds = Some(bounds);
            input.scroll_x = scroll_x;
        });
    }
}

impl Render for TextInput {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .flex()
            .key_context("TextInput")
            .track_focus(&self.focus_handle(cx))
            .cursor(CursorStyle::IBeam)
            .on_action(cx.listener(Self::backspace))
            .on_action(cx.listener(Self::delete))
            .on_action(cx.listener(Self::left))
            .on_action(cx.listener(Self::right))
            .on_action(cx.listener(Self::select_left))
            .on_action(cx.listener(Self::select_right))
            .on_action(cx.listener(Self::select_all))
            .on_action(cx.listener(Self::word_left))
            .on_action(cx.listener(Self::word_right))
            .on_action(cx.listener(Self::select_word_left))
            .on_action(cx.listener(Self::select_word_right))
            .on_action(cx.listener(Self::select_home))
            .on_action(cx.listener(Self::select_end))
            .on_action(cx.listener(Self::delete_word_left))
            .on_action(cx.listener(Self::delete_to_start))
            .on_action(cx.listener(Self::home))
            .on_action(cx.listener(Self::end))
            .on_action(cx.listener(Self::show_character_palette))
            .on_action(cx.listener(Self::paste))
            .on_action(cx.listener(Self::cut))
            .on_action(cx.listener(Self::copy))
            .on_mouse_down(MouseButton::Left, cx.listener(Self::on_mouse_down))
            .on_mouse_up(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_up_out(MouseButton::Left, cx.listener(Self::on_mouse_up))
            .on_mouse_move(cx.listener(Self::on_mouse_move))
            .on_action(cx.listener(Self::submit))
            .on_action(cx.listener(Self::insert_break))
            .w_full()
            .overflow_hidden()
            .line_height(px(22.))
            .text_size(px(14.))
            .font_weight(gpui::FontWeight::NORMAL)
            .child(TextElement { input: cx.entity() })
    }
}

#[cfg(test)]
mod tests {
    use super::{BLINK, caret_shown, cursor_row, pieces, row_ranges};

    #[test]
    fn the_caret_blinks() {
        assert!(caret_shown(std::time::Duration::ZERO));
        assert!(!caret_shown(BLINK));
        assert!(caret_shown(BLINK * 2));
    }

    #[test]
    fn a_row_is_cut_at_colors_and_underlines() {
        assert_eq!(pieces(0..9, &[0..5], &[]), [(5, true, false), (4, false, false)]);
        assert_eq!(pieces(3..9, &[0..5], &[4..6]), [(1, true, false), (1, true, true), (1, false, true), (3, false, false)]);
        assert_eq!(pieces(4..4, &[0..9], &[]), []);
        assert_eq!(pieces(10..14, &[0..5], &[]), [(4, false, false)]);
        let sum: usize = pieces(2..40, &[1..7, 9..12], &[5..10]).iter().map(|p| p.0).sum();
        assert_eq!(sum, 38, "every byte of the row gets a run");
    }

    #[test]
    fn soft_breaks_preserve_utf8_offsets_and_whitespace() {
        let text = "hi 👋abc";
        let rows = row_ranges(text, vec![3, 7]);
        assert_eq!(rows, [0..3, 3..7, 7..10]);
        assert_eq!(cursor_row(&rows, 3), 1);
        assert_eq!(cursor_row(&rows, text.len()), 2);
        assert_eq!(rows.into_iter().map(|r| &text[r]).collect::<String>(), text);
    }

    #[test]
    fn hard_breaks_keep_blank_and_trailing_rows() {
        let rows = row_ranges("abcd\n\nxy\n", vec![2, 7]);
        assert_eq!(rows, [0..2, 2..4, 5..5, 6..7, 7..8, 9..9]);
        assert_eq!(cursor_row(&rows, 4), 1);
        assert_eq!(cursor_row(&rows, 5), 2);
        assert_eq!(cursor_row(&rows, 9), 5);
    }
}

impl Focusable for TextInput {
    fn focus_handle(&self, _: &App) -> FocusHandle {
        self.focus_handle.clone()
    }
}

