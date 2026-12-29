//! Rope-backed text buffer with cursor, selection, edits and undo/redo.

use std::ops::Range;

use ropey::Rope;
use unicode_segmentation::UnicodeSegmentation;

#[derive(Debug, Clone)]
struct Edit {
    at: usize,        // char offset
    removed: String,  // text removed at `at`
    inserted: String, // text inserted at `at`
    cursor_before: usize,
}

/// What the last edit was, so a run of the same kind can share one undo step.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
enum Group {
    #[default]
    None,
    Typing,
    Backspacing,
    Deleting,
}

#[derive(Debug, Default)]
pub struct Buffer {
    rope: Rope,
    /// Cursor as a char offset.
    cursor: usize,
    /// Selection anchor; the selection is anchor..cursor (either order).
    anchor: Option<usize>,
    undo: Vec<Edit>,
    redo: Vec<Edit>,
    /// Undo-stack depth at the last `mark_saved`, if that state is still reachable.
    saved_at: Option<usize>,
    readonly: bool,
    /// Bumped by every change to the text (edit, undo, redo).
    revision: u64,
    /// Column to return to when moving up/down through shorter lines.
    goal_col: Option<usize>,
    group: Group,
}

fn is_word(c: char) -> bool {
    c.is_alphanumeric() || c == '_'
}

impl Buffer {
    pub fn new() -> Self {
        Self::from_text("")
    }

    pub fn from_text(text: &str) -> Self {
        Self {
            rope: Rope::from_str(text),
            saved_at: Some(0),
            ..Self::default()
        }
    }

    /// Changes whenever the text changes; use it to cache work derived from the text.
    pub fn revision(&self) -> u64 {
        self.revision
    }

    pub fn text(&self) -> String {
        self.rope.to_string()
    }

    pub fn len_chars(&self) -> usize {
        self.rope.len_chars()
    }

    pub fn line_count(&self) -> usize {
        self.rope.len_lines()
    }

    /// Line text without the trailing newline.
    pub fn line(&self, idx: usize) -> String {
        let s = self.rope.line(idx).to_string();
        s.trim_end_matches(['\n', '\r']).to_string()
    }

    pub fn line_len(&self, idx: usize) -> usize {
        self.line(idx).chars().count()
    }

    pub fn cursor(&self) -> usize {
        self.cursor
    }

    pub fn cursor_line_col(&self) -> (usize, usize) {
        self.offset_to_line_col(self.cursor)
    }

    pub fn offset_to_line_col(&self, offset: usize) -> (usize, usize) {
        let offset = offset.min(self.len_chars());
        let line = self.rope.char_to_line(offset);
        (line, offset - self.rope.line_to_char(line))
    }

    /// Char offset for (line, col), clamping both to valid values.
    pub fn line_col_to_offset(&self, line: usize, col: usize) -> usize {
        let line = line.min(self.line_count().saturating_sub(1));
        self.rope.line_to_char(line) + col.min(self.line_len(line))
    }

    // ---- selection -------------------------------------------------------

    /// Selected char range, if any (non-empty).
    pub fn selection(&self) -> Option<Range<usize>> {
        let a = self.anchor?;
        if a == self.cursor {
            return None;
        }
        Some(a.min(self.cursor)..a.max(self.cursor))
    }

    pub fn selected_text(&self) -> Option<String> {
        self.selection().map(|r| self.rope.slice(r).to_string())
    }

    pub fn clear_selection(&mut self) {
        self.anchor = None;
        self.break_group();
    }

    pub fn select_all(&mut self) {
        self.break_group();
        self.anchor = Some(0);
        self.cursor = self.len_chars();
    }

    pub fn select_word_at(&mut self, offset: usize) {
        let n = self.len_chars();
        let offset = offset.min(n);
        let mut s = offset;
        let mut e = offset;
        while s > 0 && is_word(self.rope.char(s - 1)) {
            s -= 1;
        }
        while e < n && is_word(self.rope.char(e)) {
            e += 1;
        }
        if s == e && e < n {
            e += 1; // punctuation / whitespace: select that one char
        }
        self.break_group();
        self.anchor = Some(s);
        self.cursor = e;
    }

    pub fn select_line_at(&mut self, offset: usize) {
        let (line, _) = self.offset_to_line_col(offset);
        let start = self.rope.line_to_char(line);
        let end = start + self.line_len(line);
        self.break_group();
        self.anchor = Some(start);
        self.cursor = end;
    }

    /// Start a new undo step with the next edit (the cursor moved, or the text was saved).
    fn break_group(&mut self) {
        self.group = Group::None;
    }

    /// Place the cursor; when `extend`, keep/start a selection, else clear it.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        self.goal_col = None;
        self.move_keep_goal(offset, extend);
    }

    fn move_keep_goal(&mut self, offset: usize, extend: bool) {
        self.break_group();
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = offset.min(self.len_chars());
    }

    // ---- grapheme clusters -----------------------------------------------
    // The cursor moves and deletes by what a person sees as one character: a
    // flag, an emoji with a skin tone or joiners, a letter with accents, or \r\n.

    /// Offset of the grapheme boundary before `off`.
    fn prev_boundary(&self, off: usize) -> usize {
        if off == 0 {
            return 0;
        }
        let off = off.min(self.len_chars());
        let line = self.rope.char_to_line(off);
        let start = self.rope.line_to_char(line);
        if off == start {
            // At a line start: step over the previous line's terminator ("\r\n" counts as one).
            let crlf = start >= 2
                && self.rope.char(start - 1) == '\n'
                && self.rope.char(start - 2) == '\r';
            return start - if crlf { 2 } else { 1 };
        }
        let text = self.line(line);
        let mut best = start;
        let mut pos = 0usize;
        for g in text.graphemes(true) {
            if start + pos >= off {
                break;
            }
            best = start + pos;
            pos += g.chars().count();
        }
        best
    }

    /// Offset of the grapheme boundary after `off`.
    fn next_boundary(&self, off: usize) -> usize {
        let n = self.len_chars();
        if off >= n {
            return n;
        }
        let line = self.rope.char_to_line(off);
        let start = self.rope.line_to_char(line);
        let text = self.line(line);
        let line_end = start + text.chars().count();
        if off >= line_end {
            // At the end of a line: step over its terminator.
            let crlf =
                self.rope.char(off) == '\r' && off + 1 < n && self.rope.char(off + 1) == '\n';
            return (off + if crlf { 2 } else { 1 }).min(n);
        }
        let mut pos = 0usize;
        for g in text.graphemes(true) {
            pos += g.chars().count();
            if start + pos > off {
                return start + pos;
            }
        }
        line_end
    }

    pub fn set_cursor(&mut self, offset: usize) {
        self.move_to(offset, false);
    }

    // ---- editing ---------------------------------------------------------

    fn apply(&mut self, e: &Edit) {
        self.revision += 1;
        let end = e.at + e.removed.chars().count();
        if end > e.at {
            self.rope.remove(e.at..end);
        }
        if !e.inserted.is_empty() {
            self.rope.insert(e.at, &e.inserted);
        }
    }

    fn record(&mut self, e: Edit) {
        self.apply(&e);
        // A new edit after undoing past the saved point makes that state unreachable.
        if self.saved_at.is_some_and(|s| s > self.undo.len()) {
            self.saved_at = None;
        }
        self.undo.push(e);
        self.redo.clear();
    }

    /// Read-only buffers ignore every edit (used for diff views).
    pub fn set_readonly(&mut self, readonly: bool) {
        self.readonly = readonly;
    }

    pub fn is_readonly(&self) -> bool {
        self.readonly
    }

    /// Record the current state as the on-disk state.
    pub fn mark_saved(&mut self) {
        self.saved_at = Some(self.undo.len());
        self.break_group(); // later typing must not merge into the saved step
    }

    /// True if the text differs from the last saved (or initially loaded) state.
    pub fn is_modified(&self) -> bool {
        self.saved_at != Some(self.undo.len())
    }

    /// Replace `range` with `text`, leaving the cursor after the inserted text.
    fn replace(&mut self, range: Range<usize>, text: &str) {
        if self.readonly {
            return;
        }
        self.break_group();
        self.goal_col = None;
        let removed = self.rope.slice(range.clone()).to_string();
        let cursor_before = self.cursor;
        self.record(Edit {
            at: range.start,
            removed,
            inserted: text.to_string(),
            cursor_before,
        });
        self.cursor = range.start + text.chars().count();
        self.anchor = None;
    }

    /// Insert at the cursor, replacing the selection if there is one.
    /// Consecutive typed characters share one undo step (a new step starts after a space
    /// or newline, or when the cursor moves).
    pub fn insert(&mut self, text: &str) {
        if self.readonly {
            return;
        }
        let mut chars = text.chars();
        let single = match (chars.next(), chars.next()) {
            (Some(c), None) if c != '\n' && c != '\r' => Some(c),
            _ => None,
        };
        if let (Some(c), None) = (single, self.selection()) {
            if self.group == Group::Typing {
                if let Some(last) = self.undo.last() {
                    let continues = !last.inserted.is_empty()
                        && last.at + last.inserted.chars().count() == self.cursor
                        && !(last
                            .inserted
                            .chars()
                            .last()
                            .is_some_and(char::is_whitespace)
                            && !c.is_whitespace());
                    if continues {
                        let at = self.cursor;
                        self.apply(&Edit {
                            at,
                            removed: String::new(),
                            inserted: text.to_string(),
                            cursor_before: at,
                        });
                        if let Some(last) = self.undo.last_mut() {
                            last.inserted.push(c);
                        }
                        self.redo.clear();
                        self.cursor = at + 1;
                        self.anchor = None;
                        self.goal_col = None;
                        return;
                    }
                }
            }
            self.replace(self.cursor..self.cursor, text);
            self.group = Group::Typing;
            return;
        }
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        let typed_over_selection = single.is_some() && !range.is_empty();
        self.replace(range, text);
        if typed_over_selection {
            self.group = Group::Typing; // the rest of the word joins this step
        }
    }

    /// Remove `range` as part of a run of backspaces or deletes (one undo step per run).
    fn delete_grouped(&mut self, range: Range<usize>, kind: Group) {
        if self.readonly || range.is_empty() {
            return;
        }
        let removed = self.rope.slice(range.clone()).to_string();
        if self.group == kind {
            if let Some(last) = self.undo.last() {
                let pure_delete = last.inserted.is_empty();
                let joins = match kind {
                    // Backspace: this range ends where the last one began.
                    Group::Backspacing => pure_delete && last.at == range.end,
                    // Delete: this range starts where the last one did.
                    _ => pure_delete && last.at == range.start,
                };
                if joins {
                    let cursor_before = last.cursor_before;
                    let (at, text) = if kind == Group::Backspacing {
                        (range.start, format!("{removed}{}", last.removed))
                    } else {
                        (range.start, format!("{}{removed}", last.removed))
                    };
                    self.apply(&Edit {
                        at: range.start,
                        removed: removed.clone(),
                        inserted: String::new(),
                        cursor_before,
                    });
                    if let Some(last) = self.undo.last_mut() {
                        last.at = at;
                        last.removed = text;
                    }
                    self.redo.clear();
                    self.cursor = range.start;
                    self.anchor = None;
                    self.goal_col = None;
                    return;
                }
            }
        }
        self.replace(range, "");
        self.group = kind;
    }

    /// Insert a newline that keeps the current line's indentation. After an
    /// opening bracket or `:` it indents one `unit` deeper, and between a
    /// bracket pair it opens an indented blank line.
    pub fn insert_newline_indent(&mut self, unit: &str) {
        let start = self.selection().map_or(self.cursor, |r| r.start);
        let (line, col) = self.offset_to_line_col(start);
        let text = self.line(line);
        let before: String = text.chars().take(col).collect();
        let indent: String = text
            .chars()
            .take_while(|c| *c == ' ' || *c == '\t')
            .collect();
        let indent: String = indent.chars().take(col).collect();
        let opener = before.trim_end().chars().last();
        let deeper = matches!(opener, Some('{' | '(' | '[' | ':'));
        let end = self.selection().map_or(self.cursor, |r| r.end);
        let next = (end < self.len_chars()).then(|| self.rope.char(end));
        let closes = matches!(
            (opener, next),
            (Some('{'), Some('}')) | (Some('('), Some(')')) | (Some('['), Some(']'))
        );
        if deeper && closes {
            let mid = format!("\n{indent}{unit}");
            self.insert(&format!("{mid}\n{indent}"));
            let back = 1 + indent.chars().count();
            self.move_to(self.cursor - back, false);
        } else if deeper {
            self.insert(&format!("\n{indent}{unit}"));
        } else {
            self.insert(&format!("\n{indent}"));
        }
    }

    /// Replace the whole text as a single undoable edit (cursor is clamped).
    pub fn replace_all_text(&mut self, new: &str) {
        let range = 0..self.len_chars();
        let cursor = self.cursor.min(new.chars().count());
        self.replace(range, new);
        self.cursor = cursor;
    }

    /// Delete the selection, or the character (grapheme cluster) before the cursor.
    pub fn backspace(&mut self) {
        if let Some(r) = self.selection() {
            self.replace(r, "");
        } else if self.cursor > 0 {
            let start = self.prev_boundary(self.cursor);
            self.delete_grouped(start..self.cursor, Group::Backspacing);
        }
    }

    /// Delete the selection, or the character (grapheme cluster) after the cursor.
    pub fn delete(&mut self) {
        if let Some(r) = self.selection() {
            self.replace(r, "");
        } else if self.cursor < self.len_chars() {
            let end = self.next_boundary(self.cursor);
            self.delete_grouped(self.cursor..end, Group::Deleting);
        }
    }

    /// Cut: returns the removed text.
    pub fn cut(&mut self) -> Option<String> {
        let t = self.selected_text()?;
        self.backspace();
        Some(t)
    }

    pub fn undo(&mut self) -> bool {
        let Some(e) = self.undo.pop() else {
            return false;
        };
        let inv = Edit {
            at: e.at,
            removed: e.inserted.clone(),
            inserted: e.removed.clone(),
            cursor_before: 0,
        };
        self.apply(&inv);
        self.cursor = e.cursor_before.min(self.len_chars());
        self.anchor = None;
        self.break_group();
        self.goal_col = None;
        self.redo.push(e);
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(e) = self.redo.pop() else {
            return false;
        };
        self.apply(&e);
        self.cursor = e.at + e.inserted.chars().count();
        self.anchor = None;
        self.break_group();
        self.goal_col = None;
        self.undo.push(e);
        true
    }

    // ---- movement (all take `extend` for shift-selection) -----------------

    pub fn move_left(&mut self, extend: bool) {
        if !extend {
            if let Some(r) = self.selection() {
                return self.move_to(r.start, false);
            }
        }
        self.move_to(self.prev_boundary(self.cursor), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some(r) = self.selection() {
                return self.move_to(r.end, false);
            }
        }
        self.move_to(self.next_boundary(self.cursor), extend);
    }

    /// Move up a line, remembering the column you started in so a short line in
    /// between doesn't pull you to its end for good.
    pub fn move_up(&mut self, extend: bool) {
        let (line, col) = self.cursor_line_col();
        let goal = *self.goal_col.get_or_insert(col);
        let target = if line == 0 {
            0
        } else {
            self.line_col_to_offset(line - 1, goal)
        };
        self.move_keep_goal(target, extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        let (line, col) = self.cursor_line_col();
        let goal = *self.goal_col.get_or_insert(col);
        let target = if line + 1 >= self.line_count() {
            self.len_chars()
        } else {
            self.line_col_to_offset(line + 1, goal)
        };
        self.move_keep_goal(target, extend);
    }

    pub fn move_line_start(&mut self, extend: bool) {
        let (line, _) = self.cursor_line_col();
        self.move_to(self.rope.line_to_char(line), extend);
    }

    pub fn move_line_end(&mut self, extend: bool) {
        let (line, _) = self.cursor_line_col();
        self.move_to(self.line_col_to_offset(line, usize::MAX), extend);
    }

    pub fn move_word_left(&mut self, extend: bool) {
        let mut i = self.cursor;
        while i > 0 && !is_word(self.rope.char(i - 1)) {
            i -= 1;
        }
        while i > 0 && is_word(self.rope.char(i - 1)) {
            i -= 1;
        }
        self.move_to(i, extend);
    }

    pub fn move_word_right(&mut self, extend: bool) {
        let n = self.len_chars();
        let mut i = self.cursor;
        while i < n && !is_word(self.rope.char(i)) {
            i += 1;
        }
        while i < n && is_word(self.rope.char(i)) {
            i += 1;
        }
        self.move_to(i, extend);
    }

    pub fn move_doc_start(&mut self, extend: bool) {
        self.move_to(0, extend);
    }

    pub fn move_doc_end(&mut self, extend: bool) {
        self.move_to(self.len_chars(), extend);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn modified_tracks_saved_state() {
        let mut b = Buffer::from_text("abc");
        assert!(!b.is_modified());
        b.set_cursor(3);
        b.insert("d");
        assert!(b.is_modified());
        b.undo();
        assert!(!b.is_modified()); // back at the loaded state
        b.redo();
        b.mark_saved();
        assert!(!b.is_modified());
        b.insert("e");
        assert!(b.is_modified());
        b.undo();
        assert!(!b.is_modified());
        // Diverge after undoing past the saved point: saved state unreachable.
        b.undo();
        b.insert("X");
        assert!(b.is_modified());
        b.undo();
        assert!(b.is_modified());
        assert!(!Buffer::new().is_modified());
    }

    fn type_str(b: &mut Buffer, text: &str) {
        for c in text.chars() {
            b.insert(&c.to_string());
        }
    }

    #[test]
    fn typing_is_one_undo_step() {
        let mut b = Buffer::new();
        type_str(&mut b, "hello");
        assert_eq!(b.text(), "hello");
        assert!(b.undo());
        assert_eq!(b.text(), "");
        assert_eq!(b.cursor(), 0);
        assert!(!b.undo());
        assert!(b.redo());
        assert_eq!(b.text(), "hello");
        assert_eq!(b.cursor(), 5);
    }

    #[test]
    fn typing_steps_split_at_words_newlines_and_cursor_moves() {
        let mut b = Buffer::new();
        type_str(&mut b, "hello world");
        b.undo();
        assert_eq!(b.text(), "hello "); // the word "world" was its own step
        b.undo();
        assert_eq!(b.text(), "");

        // A newline ends the step, so each line undoes separately.
        let mut b = Buffer::new();
        type_str(&mut b, "ab");
        b.insert("\n");
        type_str(&mut b, "cd");
        b.undo();
        assert_eq!(b.text(), "ab\n");
        b.undo();
        assert_eq!(b.text(), "ab");

        // Moving the cursor away and back starts a new step.
        let mut b = Buffer::new();
        type_str(&mut b, "ab");
        b.move_left(false);
        b.move_right(false);
        type_str(&mut b, "cd");
        b.undo();
        assert_eq!(b.text(), "ab");
    }

    #[test]
    fn typing_over_a_selection_replaces_it_in_one_step() {
        let mut b = Buffer::from_text("hello world");
        b.select_word_at(7);
        type_str(&mut b, "there");
        assert_eq!(b.text(), "hello there");
        b.undo();
        assert_eq!(b.text(), "hello world"); // one step: selection and typing together
        assert!(!b.undo());
    }

    #[test]
    fn repeated_backspace_and_delete_group() {
        let mut b = Buffer::from_text("abcdef");
        b.set_cursor(6);
        b.backspace();
        b.backspace();
        b.backspace();
        assert_eq!(b.text(), "abc");
        b.undo();
        assert_eq!(b.text(), "abcdef");
        assert_eq!(b.cursor(), 6);
        b.redo();
        assert_eq!(b.text(), "abc");

        let mut b = Buffer::from_text("abcdef");
        b.set_cursor(1);
        b.delete();
        b.delete();
        assert_eq!(b.text(), "adef");
        b.undo();
        assert_eq!(b.text(), "abcdef");
        assert_eq!(b.cursor(), 1);
    }

    #[test]
    fn typing_after_save_is_not_merged_into_the_saved_step() {
        let mut b = Buffer::new();
        type_str(&mut b, "ab");
        b.mark_saved();
        assert!(!b.is_modified());
        type_str(&mut b, "c");
        assert!(b.is_modified());
        b.undo();
        assert_eq!(b.text(), "ab");
        assert!(!b.is_modified()); // back at the saved text, not undone past it
    }

    #[test]
    fn goal_column_survives_short_lines() {
        let mut b = Buffer::from_text("0123456789abcdef\nx\n0123456789abcdef");
        b.set_cursor(12);
        b.move_down(false);
        assert_eq!(b.cursor_line_col(), (1, 1)); // clamped on the short line
        b.move_down(false);
        assert_eq!(b.cursor_line_col(), (2, 12)); // ...but the goal column comes back
        b.move_up(false);
        b.move_up(false);
        assert_eq!(b.cursor_line_col(), (0, 12));
        // Any horizontal move or edit resets the goal.
        b.move_down(false); // (1, 1)
        b.move_left(false); // (1, 0)
        b.move_down(false);
        assert_eq!(b.cursor_line_col(), (2, 0));
        b.set_cursor(12);
        b.move_down(false);
        b.insert("z");
        b.move_down(false);
        assert_ne!(b.cursor_line_col().1, 12);
    }

    #[test]
    fn goal_column_with_selection() {
        let mut b = Buffer::from_text("0123456789\nx\n0123456789");
        b.set_cursor(8);
        b.move_down(true);
        b.move_down(true);
        assert_eq!(b.cursor_line_col(), (2, 8));
        assert_eq!(b.selection().map(|r| r.start), Some(8));
    }

    const WOMAN_TECH: &str = "\u{1F469}\u{200D}\u{1F4BB}"; // woman technologist (one grapheme, 3 chars)

    #[test]
    fn backspace_deletes_a_whole_emoji() {
        let mut b = Buffer::from_text(&format!("a{WOMAN_TECH}b"));
        b.set_cursor(1 + 3); // after the emoji
        b.backspace();
        assert_eq!(b.text(), "ab");
        assert_eq!(b.cursor(), 1);
        b.undo();
        assert_eq!(b.text(), format!("a{WOMAN_TECH}b")); // restored intact
    }

    #[test]
    fn delete_removes_the_whole_cluster_ahead() {
        let mut b = Buffer::from_text(&format!("a{WOMAN_TECH}b"));
        b.set_cursor(1);
        b.delete();
        assert_eq!(b.text(), "ab");
        // Flag (two regional indicators) and a letter with a combining accent.
        let mut b = Buffer::from_text("\u{1F1EE}\u{1F1F3}e\u{0301}x");
        b.set_cursor(0);
        b.delete();
        assert_eq!(b.text(), "e\u{0301}x");
        b.delete();
        assert_eq!(b.text(), "x");
    }

    #[test]
    fn arrows_move_over_whole_clusters() {
        let text = format!("a{WOMAN_TECH}e\u{0301}b");
        let mut b = Buffer::from_text(&text);
        b.set_cursor(0);
        let mut stops = vec![b.cursor()];
        while b.cursor() < b.len_chars() {
            b.move_right(false);
            stops.push(b.cursor());
        }
        assert_eq!(stops, vec![0, 1, 4, 6, 7]);
        let mut back = vec![b.cursor()];
        while b.cursor() > 0 {
            b.move_left(false);
            back.push(b.cursor());
        }
        assert_eq!(back, vec![7, 6, 4, 1, 0]);
    }

    #[test]
    fn crlf_is_one_step_and_lines_are_crossed() {
        let mut b = Buffer::from_text("ab\r\ncd");
        b.set_cursor(2);
        b.move_right(false);
        assert_eq!(b.cursor(), 4); // over the whole \r\n
        b.move_left(false);
        assert_eq!(b.cursor(), 2);
        b.set_cursor(4);
        b.backspace();
        assert_eq!(b.text(), "abcd");
        let mut b = Buffer::from_text("ab\ncd");
        b.set_cursor(2);
        b.delete();
        assert_eq!(b.text(), "abcd");
    }

    #[test]
    fn grapheme_edges_at_document_ends() {
        let mut b = Buffer::from_text(WOMAN_TECH);
        b.set_cursor(0);
        b.backspace(); // nothing before
        b.move_left(false);
        assert_eq!(b.cursor(), 0);
        b.set_cursor(3);
        b.delete(); // nothing after
        b.move_right(false);
        assert_eq!(b.cursor(), 3);
        assert_eq!(b.text(), WOMAN_TECH);
    }

    #[test]
    fn revision_changes_with_text_only() {
        let mut b = Buffer::from_text("abc");
        let r0 = b.revision();
        b.set_cursor(3);
        b.move_left(false);
        assert_eq!(b.revision(), r0); // moving the cursor is not a text change
        b.insert("d");
        let r1 = b.revision();
        assert!(r1 > r0);
        b.undo();
        let r2 = b.revision();
        assert!(r2 > r1);
        b.redo();
        assert!(b.revision() > r2);
    }

    #[test]
    fn readonly_buffer_ignores_edits() {
        let mut b = Buffer::from_text("abc");
        b.set_readonly(true);
        b.set_cursor(3);
        b.insert("x");
        b.backspace();
        b.replace_all_text("zzz");
        assert_eq!(b.text(), "abc");
        assert!(!b.is_modified());
        b.move_left(false);
        assert_eq!(b.cursor(), 2); // movement still works
        b.set_readonly(false);
        b.insert("x");
        assert_eq!(b.text(), "abxc");
    }

    #[test]
    fn auto_indent() {
        let mut b = Buffer::from_text("    foo");
        b.set_cursor(7);
        b.insert_newline_indent("    ");
        assert_eq!(
            b.text(),
            "    foo
    "
        );
        assert_eq!(b.cursor_line_col(), (1, 4));

        let mut b = Buffer::from_text("def f():");
        b.set_cursor(8);
        b.insert_newline_indent("    ");
        assert_eq!(
            b.text(),
            "def f():
    "
        );

        // Between a bracket pair: open an indented blank line, caret in the middle.
        let mut b = Buffer::from_text("  fn x() {}");
        b.set_cursor(10);
        b.insert_newline_indent("    ");
        assert_eq!(
            b.text(),
            "  fn x() {
      
  }"
        );
        assert_eq!(b.cursor_line_col(), (1, 6));
        b.undo();
        assert_eq!(b.text(), "  fn x() {}");

        // Mid-line: only whitespace before the cursor is copied.
        let mut b = Buffer::from_text("    ab");
        b.set_cursor(5);
        b.insert_newline_indent("    ");
        assert_eq!(
            b.text(),
            "    a
    b"
        );
    }

    #[test]
    fn replace_all_text_is_one_undo_step() {
        let mut b = Buffer::from_text("one two");
        b.set_cursor(7);
        b.replace_all_text("x");
        assert_eq!(b.text(), "x");
        assert_eq!(b.cursor(), 1);
        assert!(b.is_modified());
        assert!(b.undo());
        assert_eq!(b.text(), "one two");
        assert!(!b.undo());
    }

    #[test]
    fn insert_and_cursor() {
        let mut b = Buffer::new();
        b.insert("hello");
        b.insert("\nworld");
        assert_eq!(b.text(), "hello\nworld");
        assert_eq!(b.cursor_line_col(), (1, 5));
        assert_eq!(b.line(0), "hello");
    }

    #[test]
    fn backspace_and_delete() {
        let mut b = Buffer::from_text("abc");
        b.set_cursor(3);
        b.backspace();
        assert_eq!(b.text(), "ab");
        b.set_cursor(0);
        b.delete();
        assert_eq!(b.text(), "b");
        b.set_cursor(0);
        b.backspace();
        assert_eq!(b.text(), "b");
    }

    #[test]
    fn undo_redo_roundtrip() {
        let mut b = Buffer::new();
        b.insert("foo");
        b.insert("bar");
        b.backspace();
        assert_eq!(b.text(), "fooba");
        assert!(b.undo());
        assert_eq!(b.text(), "foobar");
        assert!(b.undo());
        assert_eq!(b.text(), "foo");
        assert!(b.redo());
        assert_eq!(b.text(), "foobar");
        b.insert("!");
        assert!(!b.redo());
        assert_eq!(b.text(), "foobar!");
    }

    #[test]
    fn vertical_movement_clamps() {
        let mut b = Buffer::from_text("long line\nhi\nanother one");
        b.set_cursor(8);
        b.move_down(false);
        assert_eq!(b.cursor_line_col(), (1, 2));
        b.move_down(false);
        assert_eq!(b.cursor_line_col(), (2, 8)); // the goal column comes back after the short line
        b.move_up(false);
        b.move_up(false);
        assert_eq!(b.cursor_line_col().0, 0);
    }

    #[test]
    fn line_start_end_and_unicode() {
        let mut b = Buffer::from_text("héllo\nwörld");
        b.set_cursor(7);
        b.move_line_start(false);
        assert_eq!(b.cursor_line_col(), (1, 0));
        b.move_line_end(false);
        assert_eq!(b.cursor_line_col(), (1, 5));
    }

    #[test]
    fn selection_replace_and_undo() {
        let mut b = Buffer::from_text("hello world");
        b.set_cursor(0);
        b.move_word_right(true);
        assert_eq!(b.selected_text().as_deref(), Some("hello"));
        b.insert("bye");
        assert_eq!(b.text(), "bye world");
        assert!(b.selection().is_none());
        b.undo();
        assert_eq!(b.text(), "hello world");
        assert_eq!(b.cursor(), 5); // cursor restored to where it was before the edit
        b.redo();
        assert_eq!(b.text(), "bye world");
    }

    #[test]
    fn shift_extend_and_collapse() {
        let mut b = Buffer::from_text("abcdef");
        b.set_cursor(2);
        b.move_right(true);
        b.move_right(true);
        assert_eq!(b.selection(), Some(2..4));
        b.move_left(false); // collapses to start
        assert_eq!(b.cursor(), 2);
        assert!(b.selection().is_none());
        b.select_all();
        assert_eq!(b.selected_text().as_deref(), Some("abcdef"));
    }

    #[test]
    fn cut_removes_selection() {
        let mut b = Buffer::from_text("one two");
        b.select_word_at(5);
        assert_eq!(b.cut().as_deref(), Some("two"));
        assert_eq!(b.text(), "one ");
        assert!(b.cut().is_none());
    }

    #[test]
    fn word_and_line_selection() {
        let mut b = Buffer::from_text("foo_bar baz\nsecond");
        b.select_word_at(2);
        assert_eq!(b.selected_text().as_deref(), Some("foo_bar"));
        b.select_line_at(14);
        assert_eq!(b.selected_text().as_deref(), Some("second"));
    }

    #[test]
    fn word_movement_and_backspace_selection() {
        let mut b = Buffer::from_text("let x = 1;");
        b.set_cursor(b.len_chars());
        b.move_word_left(false);
        assert_eq!(b.cursor(), 8);
        b.move_word_left(false);
        assert_eq!(b.cursor(), 4);
        b.select_all();
        b.backspace();
        assert_eq!(b.text(), "");
    }
}
