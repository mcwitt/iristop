//! Single-line editing for the live job filter. Only text changes recompile
//! the filter, so cursor motion preserves the selection and any parse error.
use crossterm::event::{Event, KeyCode::*, KeyEvent, KeyModifiers};
use tui_input::{Input, InputRequest::*, backend::crossterm::to_input_request};

#[derive(Debug, PartialEq)]
pub enum Edit {
    Changed,
    Unchanged,
    Apply,
    Cancel,
}

#[derive(Debug)]
pub struct Editor {
    pub line: Input,
    pub normal: bool,
}

impl Editor {
    pub fn new(value: &str) -> Self {
        Self {
            line: value.into(),
            normal: false,
        }
    }

    pub fn edit(&mut self, key: KeyEvent, vim: bool) -> Edit {
        let ctrl = key.modifiers.contains(KeyModifiers::CONTROL);
        let plain = !key
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT | KeyModifiers::SUPER);
        let request = match key.code {
            Enter | Down => return Edit::Apply,
            Char('g') if ctrl => return Edit::Cancel,
            Esc if vim && !self.normal => {
                self.normal = true;
                GoToPrevChar
            }
            Esc => return Edit::Cancel,
            Char('d') if ctrl => DeleteNextChar,
            Backspace if self.normal => GoToPrevChar,
            Char('b') if key.modifiers == KeyModifiers::ALT => GoToPrevWord,
            Char('f') if key.modifiers == KeyModifiers::ALT => GoToNextWord,
            Char(c) if self.normal && plain => match c {
                'h' => GoToPrevChar,
                'l' => GoToNextChar,
                'b' => GoToPrevWord,
                'w' => GoToNextWord,
                '0' => GoToStart,
                '$' => GoToEnd,
                'x' => DeleteNextChar,
                'D' => DeleteTillEnd,
                'i' | 'a' | 'I' | 'A' | 's' | 'C' => {
                    self.normal = false;
                    match c {
                        'a' => GoToNextChar,
                        'I' => GoToStart,
                        'A' => GoToEnd,
                        's' => DeleteNextChar,
                        'C' => DeleteTillEnd,
                        _ => return Edit::Unchanged,
                    }
                }
                _ => return Edit::Unchanged,
            },
            Char(c) if c.is_control() => return Edit::Unchanged,
            _ => match to_input_request(&Event::Key(key)) {
                Some(request) => request,
                None => return Edit::Unchanged,
            },
        };
        // tui-input 0.13 reports a change for Ctrl-K even at end of line.
        if request == DeleteTillEnd && self.line.cursor() == self.line.value().chars().count() {
            return Edit::Unchanged;
        }
        let changed = self.line.handle(request).is_some_and(|r| r.value);
        // Normal mode points at a character, Insert mode at a boundary.
        if self.normal && self.line.cursor() == self.line.value().chars().count() {
            self.line.handle(GoToPrevChar);
        }
        if changed {
            Edit::Changed
        } else {
            Edit::Unchanged
        }
    }
}
