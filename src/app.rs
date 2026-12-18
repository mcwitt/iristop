use crate::{
    columns::{self, ALL, Column},
    data::{Job, Key},
};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(PartialEq, Debug)]
pub enum Mode {
    List,
    Filter(String),
    Columns(usize),
    Clusters {
        choices: Vec<Option<String>>,
        index: usize,
    },
    Help,
    Detail(usize),
}

pub struct App {
    pub jobs: Vec<Job>,
    pub rows: Vec<(usize, usize)>,
    pub columns: Vec<Column>,
    pub widths: HashMap<Column, u16>,
    pub sort: Column,
    pub descending: bool,
    pub filter: String,
    pub selected: usize,
    pub mode: Mode,
    pub vim_keys: bool,
    pub cpu: bool,
    pub sm: bool,
    pub hbm: bool,
    pub mem: bool,
    pub net: bool,
    pub table: bool,
    pub capacity: bool,
    pub queue: bool,
    pub recent: bool,
    pub scope: Option<String>,
    pub views: crate::overview::Views,
    pub pending: VecDeque<HashMap<Option<String>, usize>>,
    pub scoped_count: usize,
    pub overview_page: usize,
    pub overview_pages: usize,
    pub focus: bool,
    pub overview_mode: crate::config::OverviewMode,
    pub detail_page: usize,
    pub detail_pages: usize,
    pub tree: bool,
    pub folded: HashSet<Key>,
    pub history: VecDeque<crate::resources::Frame>,
    pub page: usize,
    pub status: String,
    pub update_ms: u64,
    pub demo: bool,
}

impl App {
    pub fn new(columns: Vec<Column>, filter: String) -> Self {
        let sort = if columns.contains(&Column::Gpus) {
            Column::Gpus
        } else {
            columns[0]
        };
        Self {
            jobs: vec![],
            rows: vec![],
            columns,
            widths: HashMap::new(),
            sort,
            descending: true,
            filter,
            selected: 0,
            mode: Mode::List,
            vim_keys: true,
            cpu: true,
            sm: true,
            hbm: true,
            mem: true,
            net: true,
            table: true,
            capacity: true,
            queue: true,
            recent: false,
            scope: None,
            views: Default::default(),
            scoped_count: 0,
            pending: VecDeque::new(),
            overview_page: 0,
            overview_pages: 1,
            focus: false,
            overview_mode: Default::default(),
            detail_page: 0,
            detail_pages: 1,
            tree: false,
            folded: HashSet::new(),
            history: VecDeque::new(),
            page: 10,
            update_ms: 15_000,
            demo: false,
            status: "Connecting to Iris…".into(),
        }
    }

    fn adjust_interval(&mut self, longer: bool) {
        // Use the nearest step in the requested direction even if the
        // configured interval falls between two steps.
        const STEPS: &[u64] = &[1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600];
        let mut steps = STEPS
            .iter()
            .filter(|&&s| self.demo || s >= 10)
            .map(|s| s * 1000);
        let next = if longer {
            steps.find(|&ms| ms > self.update_ms)
        } else {
            steps.rfind(|&ms| ms < self.update_ms)
        };
        if let Some(ms) = next {
            self.update_ms = ms;
        }
    }

    pub fn width(&self, col: Column) -> u16 {
        self.widths
            .get(&col)
            .copied()
            .unwrap_or_else(|| col.width())
    }

    pub fn cluster_graphs(&self) -> bool {
        !self.focus && self.overview_mode == crate::config::OverviewMode::Clusters
    }

    pub fn graph_clusters(&self) -> impl Iterator<Item = &str> {
        self.scope.as_deref().into_iter().chain(
            self.history
                .back()
                .filter(|_| self.scope.is_none())
                .into_iter()
                .flat_map(|frame| frame.clusters.keys().map(String::as_str)),
        )
    }

    pub fn current(&self) -> Option<&Job> {
        self.rows.get(self.selected).map(|r| &self.jobs[r.0])
    }

    pub fn overview(&self) -> &crate::overview::Overview {
        // A configured cluster can disappear or be absent from the first poll.
        // Keep the scope with unavailable metrics until it reports again.
        static EMPTY: std::sync::LazyLock<crate::overview::Overview> =
            std::sync::LazyLock::new(Default::default);
        self.views.get(&self.scope).unwrap_or(&EMPTY)
    }

    fn set_views(&mut self, views: crate::overview::Views) {
        let fetched = views.get(&None).and_then(|v| v.fetched);
        if fetched.is_none() || self.views.get(&None).and_then(|v| v.fetched) != fetched {
            if self.pending.len() >= crate::trace::SAMPLES {
                self.pending.pop_front();
            }
            self.pending.push_back(
                views
                    .iter()
                    .filter_map(|(scope, view)| Some((scope.clone(), view.pending_jobs()?)))
                    .collect(),
            );
        }
        self.views = views;
    }

    fn open_clusters(&mut self) {
        // Freeze the names while navigating so a refresh can't move Enter
        // onto a different cluster. None sorts first and means all clusters.
        let mut choices: std::collections::BTreeSet<_> = self.views.keys().cloned().collect();
        choices.insert(None);
        choices.insert(self.scope.clone());
        if let Some(frame) = self.history.back() {
            choices.extend(frame.clusters.keys().cloned().map(Some));
        }
        let index = choices.iter().position(|c| c == &self.scope).unwrap_or(0);
        self.mode = Mode::Clusters {
            choices: choices.into_iter().collect(),
            index,
        };
    }

    pub fn update(&mut self, update: crate::data::Update) {
        let crate::data::Update {
            mut jobs,
            mut resources,
            views,
        } = update;
        resources.add_views(&views);
        self.set_views(views);
        crate::trace::advance(&mut self.jobs, &mut jobs);
        let key = self.current().map(Job::key);
        if self.history.len() >= crate::trace::SAMPLES {
            self.history.pop_front();
        }
        self.history.push_back(resources);
        self.jobs = jobs;
        // A picker opened during startup should fill in on the first poll.
        if self.history.len() == 1 && matches!(self.mode, Mode::Clusters { .. }) {
            self.open_clusters();
        }
        self.refresh(key);
    }

    fn refresh(&mut self, key: Option<Key>) {
        let jobs = &self.jobs;
        let mut indices: Vec<_> = (0..jobs.len())
            .filter(|&i| self.scope.as_ref().is_none_or(|c| c == &jobs[i].cluster))
            .collect();
        self.scoped_count = indices.len();
        indices.retain(|&i| columns::matches(&jobs[i], &self.filter));
        indices.sort_by(|&a, &b| {
            self.sort
                .compare(&jobs[a], &jobs[b], self.descending)
                .then_with(|| jobs[a].id.cmp(&jobs[b].id))
                .then_with(|| jobs[a].cluster.cmp(&jobs[b].cluster))
        });
        self.rows.clear();
        if self.tree {
            let mut children: HashMap<_, Vec<_>> = HashMap::new();
            let names: HashSet<_> = indices
                .iter()
                .map(|&i| (&jobs[i].cluster, &jobs[i].id))
                .collect();
            let mut roots = vec![];
            for i in indices {
                let p = (&jobs[i].cluster, &jobs[i].parent);
                if names.contains(&p) {
                    children.entry(p).or_default().push(i)
                } else {
                    roots.push((i, 0))
                }
            }
            self.folded
                .retain(|id| jobs.iter().any(|j| j.cluster == id.0 && j.parent == id.1));
            roots.reverse();
            while let Some((i, depth)) = roots.pop() {
                self.rows.push((i, depth));
                if !self.folded.contains(&jobs[i].key())
                    && let Some(ids) = children.get(&(&jobs[i].cluster, &jobs[i].id))
                {
                    roots.extend(ids.iter().rev().map(|&j| (j, depth + 1)));
                }
            }
        } else {
            self.rows.extend(indices.into_iter().map(|i| (i, 0)))
        }
        self.selected = key
            .and_then(|id| self.rows.iter().position(|r| jobs[r.0].key() == id))
            .unwrap_or(self.selected.min(self.rows.len().saturating_sub(1)));
    }

    // Translate only in navigation contexts. Filter text must remain literal.
    fn navigation_key(&self, event: KeyEvent) -> K {
        use K::*;
        if !self.vim_keys
            || !matches!(
                self.mode,
                Mode::List | Mode::Columns(_) | Mode::Detail(_) | Mode::Clusters { .. }
            )
        {
            return event.code;
        }
        match event.code {
            Char('h') => Left,
            Char('l') => Right,
            Char('j') => Down,
            Char('k') => Up,
            Char('g') => Home,
            Char('G') => End,
            Char('H') => F(1),
            other => other,
        }
    }

    pub fn input(&mut self, event: KeyEvent) -> bool {
        use K::*;
        if event.modifiers.contains(KeyModifiers::CONTROL) && event.code == Char('c') {
            return true;
        }
        if event
            .modifiers
            .intersects(KeyModifiers::CONTROL | KeyModifiers::ALT)
        {
            return false;
        }
        let code = self.navigation_key(event);
        let key = self.current().map(Job::key);
        match &mut self.mode {
            Mode::Filter(previous) => {
                match code {
                    Esc => {
                        self.filter = previous.clone();
                        self.mode = Mode::List
                    }
                    Enter | Down => self.mode = Mode::List,
                    Backspace => {
                        self.filter.pop();
                    }
                    Char(c) => self.filter.push(c),
                    Delete => self.filter.clear(),
                    _ => {}
                }
                self.selected = 0;
                self.refresh(None);
                return false;
            }
            Mode::Clusters { choices, index } => {
                let last = choices.len() - 1;
                match code {
                    Up => *index = index.saturating_sub(1),
                    Down => *index = (*index + 1).min(last),
                    Home => *index = 0,
                    End => *index = last,
                    PageUp => *index = index.saturating_sub(10),
                    PageDown => *index = (*index + 10).min(last),
                    Enter => {
                        if self.scope != choices[*index] {
                            self.scope = choices[*index].clone();
                            self.overview_page = 0;
                            self.detail_page = 0;
                            self.selected = 0;
                        }
                        self.mode = Mode::List;
                    }
                    Esc | Char('q' | 'c') => self.mode = Mode::List,
                    _ => {}
                }
                if code != Enter {
                    return false;
                }
            }
            Mode::Columns(i) => match code {
                Char('v') => self.vim_keys = !self.vim_keys,
                Up => *i = i.saturating_sub(1),
                Down => *i = (*i + 1).min(ALL.len() - 1),
                Home => *i = 0,
                End => *i = ALL.len() - 1,
                Left | Right => {
                    let col = ALL[*i];
                    let width = self.widths.entry(col).or_insert_with(|| col.width());
                    let new = if code == Left { *width - 1 } else { *width + 1 };
                    if col.width_range().contains(&new) {
                        *width = new;
                    }
                }
                Char(' ') => {
                    let col = ALL[*i];
                    if !self.columns.contains(&col) {
                        self.columns.push(col)
                    } else if self.columns.len() > 1 {
                        self.columns.retain(|&c| c != col);
                        if col == self.sort {
                            self.sort = self.columns[0]
                        }
                    }
                }
                Enter => {
                    self.sort = ALL[*i];
                    if !self.columns.contains(&self.sort) {
                        self.columns.push(self.sort)
                    }
                    self.mode = Mode::List;
                }
                Esc | Char('q' | 'o') | F(2) => self.mode = Mode::List,
                _ => {}
            },
            Mode::Detail(i) => match code {
                Down => *i = (*i + 1).min(ALL.len() - 1),
                Up => *i = i.saturating_sub(1),
                PageDown => *i = (*i + 10).min(ALL.len() - 1),
                PageUp => *i = i.saturating_sub(10),
                Home => *i = 0,
                End => *i = ALL.len() - 1,
                _ => self.mode = Mode::List,
            },
            Mode::Help => self.mode = Mode::List,
            Mode::List => match code {
                Char('q') => return true,
                Char('c') => self.open_clusters(),
                Char('?' | 'h') | F(1) => self.mode = Mode::Help,
                Char('o') | F(2) => self.mode = Mode::Columns(0),
                Enter if key.is_some() => self.mode = Mode::Detail(0),
                Char('f' | '/') => self.mode = Mode::Filter(self.filter.clone()),
                Delete | Esc => self.filter.clear(),
                Char('+' | '=' | '-') => {
                    self.adjust_interval(code != Char('-'));
                    return false;
                }
                Char('r') => self.descending = !self.descending,
                Left | Right => {
                    let n = self.columns.len();
                    let i = self
                        .columns
                        .iter()
                        .position(|&c| c == self.sort)
                        .unwrap_or_default();
                    self.sort = self.columns[(i + if code == Left { n - 1 } else { 1 }) % n];
                }
                Char('1') => self.cpu = !self.cpu,
                Char('2') => self.mem = !self.mem,
                Char('3') => self.net = !self.net,
                Char('6') => self.hbm = !self.hbm,
                Char('5') => self.sm = !self.sm,
                Char('4') => self.table = !self.table,
                Char('7') => self.capacity = !self.capacity,
                Char('8') => self.queue = !self.queue,
                Char('w') if self.queue => {
                    self.recent = !self.recent;
                    self.overview_page = 0;
                }
                Char('.') => self.overview_page = (self.overview_page + 1) % self.overview_pages,
                Char(',') => {
                    self.overview_page =
                        (self.overview_page + self.overview_pages - 1) % self.overview_pages
                }
                Char('F') => {
                    self.focus = !self.focus;
                    self.detail_page = 0;
                }
                Char(']') => self.detail_page = (self.detail_page + 1) % self.detail_pages,
                Char('[') => {
                    self.detail_page =
                        (self.detail_page + self.detail_pages - 1) % self.detail_pages
                }
                Char('e') => self.tree = !self.tree,
                Char(' ') if self.tree => {
                    if let Some(id) = &key
                        && !self.folded.remove(id)
                        && self
                            .rows
                            .get(self.selected + 1)
                            .is_some_and(|row| row.1 > self.rows[self.selected].1)
                    {
                        self.folded.insert(id.clone());
                    }
                }
                code => {
                    let end = self.rows.len().saturating_sub(1);
                    let before = self.selected;
                    self.selected = match code {
                        Up => self.selected.saturating_sub(1),
                        Down => (self.selected + 1).min(end),
                        PageDown => (self.selected + self.page).min(end),
                        PageUp => self.selected.saturating_sub(self.page),
                        Home => 0,
                        End => end,
                        _ => self.selected,
                    };
                    if self.focus && self.selected != before {
                        self.detail_page = 0;
                    }
                    return false;
                }
            },
        }
        self.refresh(key);
        false
    }
}
