//! Keyboard text editing shared by the editor and single-line inputs.

use buffer::Buffer;
use gpui::Keystroke;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Edit {
    /// Key not consumed.
    Ignored,
    /// Cursor/selection moved, text unchanged.
    Moved,
    /// Text changed.
    Edited,
}

/// Apply a plain (non-command) key to `buf`. `multiline` enables Enter, Tab
/// and vertical movement.
pub fn edit_key(buf: &mut Buffer, k: &Keystroke, multiline: bool, tab_text: &str) -> Edit {
    let ctrl = k.modifiers.control || k.modifiers.platform;
    let shift = k.modifiers.shift;
    use Edit::*;
    match (ctrl, k.key.as_str()) {
        (true, "left") => buf.move_word_left(shift),
        (true, "right") => buf.move_word_right(shift),
        (true, "home") => buf.move_doc_start(shift),
        (true, "end") => buf.move_doc_end(shift),
        (true, "backspace") => {
            buf.move_word_left(true);
            buf.backspace();
            return Edited;
        }
        (true, "delete") => {
            buf.move_word_right(true);
            buf.delete();
            return Edited;
        }
        (true, _) => return Ignored,
        (false, "left") => buf.move_left(shift),
        (false, "right") => buf.move_right(shift),
        (false, "home") => buf.move_line_start(shift),
        (false, "end") => buf.move_line_end(shift),
        (false, "up") if multiline => buf.move_up(shift),
        (false, "down") if multiline => buf.move_down(shift),
        (false, "pageup") if multiline => (0..30).for_each(|_| buf.move_up(shift)),
        (false, "pagedown") if multiline => (0..30).for_each(|_| buf.move_down(shift)),
        (false, "backspace") => {
            buf.backspace();
            return Edited;
        }
        (false, "delete") => {
            buf.delete();
            return Edited;
        }
        (false, "enter") if multiline => {
            buf.insert("\n");
            return Edited;
        }
        (false, "tab") if multiline => {
            buf.insert(tab_text);
            return Edited;
        }
        (false, "escape") => buf.clear_selection(),
        (false, _) => match &k.key_char {
            Some(c) if !c.is_empty() && !k.modifiers.alt => {
                buf.insert(c);
                return Edited;
            }
            _ => return Ignored,
        },
    }
    Moved
}
