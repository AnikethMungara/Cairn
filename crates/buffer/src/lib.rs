//! Rope-backed text buffer with cursor, selection, edits and undo/redo.

use std::ops::Range;

use ropey::Rope;

#[derive(Debug, Clone)]
struct Edit {
    at: usize,        // char offset
    removed: String,  // text removed at `at`
    inserted: String, // text inserted at `at`
    cursor_before: usize,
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
    }

    pub fn select_all(&mut self) {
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
        self.anchor = Some(s);
        self.cursor = e;
    }

    pub fn select_line_at(&mut self, offset: usize) {
        let (line, _) = self.offset_to_line_col(offset);
        let start = self.rope.line_to_char(line);
        let end = start + self.line_len(line);
        self.anchor = Some(start);
        self.cursor = end;
    }

    /// Place the cursor; when `extend`, keep/start a selection, else clear it.
    pub fn move_to(&mut self, offset: usize, extend: bool) {
        if extend {
            self.anchor.get_or_insert(self.cursor);
        } else {
            self.anchor = None;
        }
        self.cursor = offset.min(self.len_chars());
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
    pub fn insert(&mut self, text: &str) {
        let range = self.selection().unwrap_or(self.cursor..self.cursor);
        self.replace(range, text);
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
            let mid = format!(
                "
{indent}{unit}"
            );
            self.insert(&format!(
                "{mid}
{indent}"
            ));
            let back = 1 + indent.chars().count();
            self.move_to(self.cursor - back, false);
        } else if deeper {
            self.insert(&format!(
                "
{indent}{unit}"
            ));
        } else {
            self.insert(&format!(
                "
{indent}"
            ));
        }
    }

    /// Replace the whole text as a single undoable edit (cursor is clamped).
    pub fn replace_all_text(&mut self, new: &str) {
        let range = 0..self.len_chars();
        let cursor = self.cursor.min(new.chars().count());
        self.replace(range, new);
        self.cursor = cursor;
    }

    /// Delete the selection, or the char before the cursor.
    pub fn backspace(&mut self) {
        if let Some(r) = self.selection() {
            self.replace(r, "");
        } else if self.cursor > 0 {
            self.replace(self.cursor - 1..self.cursor, "");
        }
    }

    /// Delete the selection, or the char after the cursor.
    pub fn delete(&mut self) {
        if let Some(r) = self.selection() {
            self.replace(r, "");
        } else if self.cursor < self.len_chars() {
            self.replace(self.cursor..self.cursor + 1, "");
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
        self.move_to(self.cursor.saturating_sub(1), extend);
    }

    pub fn move_right(&mut self, extend: bool) {
        if !extend {
            if let Some(r) = self.selection() {
                return self.move_to(r.end, false);
            }
        }
        self.move_to((self.cursor + 1).min(self.len_chars()), extend);
    }

    pub fn move_up(&mut self, extend: bool) {
        let (line, col) = self.cursor_line_col();
        let target = if line == 0 {
            0
        } else {
            self.line_col_to_offset(line - 1, col)
        };
        self.move_to(target, extend);
    }

    pub fn move_down(&mut self, extend: bool) {
        let (line, col) = self.cursor_line_col();
        let target = if line + 1 >= self.line_count() {
            self.len_chars()
        } else {
            self.line_col_to_offset(line + 1, col)
        };
        self.move_to(target, extend);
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
        assert_eq!(b.cursor_line_col(), (2, 2));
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
