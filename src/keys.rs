//! The input handler and all navigation hints use the same preferred keys.
//! Physical arrows, Home, End and F1 remain available in both modes.
use crossterm::event::KeyCode::{self, *};

#[derive(Clone, Copy)]
pub struct Navigation {
    pub vertical: &'static str,
    pub horizontal: &'static str,
    pub ends: &'static str,
    pub help: char,
    pub toggle: &'static str,
    aliases: &'static [(char, KeyCode)],
}

impl Navigation {
    pub fn new(vim: bool) -> Self {
        if vim {
            Self {
                vertical: "j/k",
                horizontal: "h/l",
                ends: "g/G",
                help: 'H',
                toggle: "v Vim off",
                aliases: &[
                    ('j', Down),
                    ('k', Up),
                    ('h', Left),
                    ('l', Right),
                    ('g', Home),
                    ('G', End),
                ],
            }
        } else {
            Self {
                vertical: "↑/↓",
                horizontal: "←/→",
                ends: "Home/End",
                help: 'h',
                toggle: "v Vim on",
                aliases: &[],
            }
        }
    }

    pub fn translate(self, key: KeyCode) -> KeyCode {
        if key == Char(self.help) {
            return F(1);
        }
        self.aliases
            .iter()
            .find_map(|&(c, k)| (key == Char(c)).then_some(k))
            .unwrap_or(key)
    }
}
