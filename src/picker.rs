//! Small, frozen choice lists for the two searchable popups.
use crate::columns::{ALL, Column};
use crossterm::event::KeyCode;

#[derive(Debug, PartialEq, Clone)]
pub enum Item {
    Cluster(Option<String>),
    Column(Column),
}

impl Item {
    pub fn label(&self) -> String {
        match self {
            Self::Cluster(name) => name.as_deref().unwrap_or("All clusters").to_owned(),
            Self::Column(c) => format!("{:<12} {}", c.key(), c.title()),
        }
    }
}

#[derive(Debug, PartialEq)]
pub struct Picker {
    pub items: Vec<Item>,
    pub hits: Vec<Hit>,
    pub cursor: usize,
    pub query: String,
    pub typing: bool,
}

#[derive(Debug, PartialEq)]
pub struct Hit {
    pub index: usize,
    pub positions: Vec<usize>,
}

// Prefer whole names, then contiguous matches at word boundaries, then
// compact subsequences. Preserve the original order when scores tie.
fn score(label: &str, query: &str) -> Option<(i32, Vec<usize>)> {
    if query.is_empty() {
        return Some((0, vec![]));
    }
    let mut chars = label.chars().enumerate();
    let mut positions = vec![];
    let mut points = 0;
    let mut boundary = true;
    for needle in query.chars() {
        let (i, _) = chars.find(|&(_, c)| {
            if c.eq_ignore_ascii_case(&needle) {
                return true;
            }
            boundary = !c.is_alphanumeric();
            false
        })?;
        if boundary {
            points += 8;
        }
        if positions.last().is_some_and(|&prev| prev + 1 == i) {
            points += 12;
        }
        positions.push(i);
        boundary = false;
    }
    if label
        .split_whitespace()
        .any(|word| word.eq_ignore_ascii_case(query))
    {
        points += 100;
    }
    Some((points - *positions.last()? as i32, positions))
}

impl Picker {
    pub fn new(items: Vec<Item>, cursor: usize) -> Self {
        let hits = (0..items.len())
            .map(|index| Hit {
                index,
                positions: vec![],
            })
            .collect();
        Self {
            items,
            hits,
            query: String::new(),
            cursor,
            typing: true,
        }
    }

    pub fn columns() -> Self {
        Self::new(ALL.iter().copied().map(Item::Column).collect(), 0)
    }

    pub fn is_columns(&self) -> bool {
        matches!(self.items.first(), Some(Item::Column(_)))
    }

    pub fn selected(&self) -> Option<&Item> {
        self.hits.get(self.cursor).map(|hit| &self.items[hit.index])
    }

    pub fn search(&mut self) {
        let mut results: Vec<_> = self
            .items
            .iter()
            .enumerate()
            .filter_map(|(index, item)| {
                let (rank, positions) = score(&item.label(), &self.query)?;
                Some((rank, Hit { index, positions }))
            })
            .collect();
        results.sort_by_key(|(rank, _)| std::cmp::Reverse(*rank));
        self.hits = results.into_iter().map(|(_, hit)| hit).collect();
        self.cursor = 0;
    }

    pub fn edit(&mut self, key: KeyCode) -> bool {
        use KeyCode::*;
        match key {
            Tab => {
                self.typing = !self.typing;
                return true;
            }
            Char('/') if !self.typing || self.query.is_empty() => {
                self.typing = true;
                return true;
            }
            Char(' ') if self.is_columns() => return false,
            Char(c) if self.typing => self.query.push(c),
            Backspace => {
                self.query.pop();
            }
            Delete => self.query.clear(),
            _ => return false,
        }
        self.search();
        true
    }
}
