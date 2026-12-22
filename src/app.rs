use crate::{
    columns::{ALL, Column, Filter},
    data::{Job, Key},
    keys::Navigation,
    overview::Grouping,
    panel::Panel,
    picker::{Item, Picker},
    search::{Edit, Editor},
};
use crossterm::event::{KeyCode as K, KeyEvent, KeyModifiers};
use std::collections::{HashMap, HashSet, VecDeque};

#[derive(Debug)]
pub enum Mode {
    List,
    Filter {
        previous: String,
        input: Editor,
        error: Option<String>,
        selection: Option<Key>,
    },
    Picker(Picker),
    Help(usize),
    Detail(Detail),
}

#[derive(Debug, Default, PartialEq)]
pub struct Detail {
    pub index: usize,
    pub offset: usize,
}

#[derive(Debug, PartialEq)]
pub enum Action {
    Continue,
    Quit,
    Copy(String),
}

// Shared by the list and all scrollable overlays.
fn navigate(code: K, index: &mut usize, len: usize, step: usize) {
    use K::*;
    let last = len.saturating_sub(1);
    *index = match code {
        Up => index.saturating_sub(1),
        Down => index.saturating_add(1).min(last),
        PageUp => index.saturating_sub(step),
        PageDown => index.saturating_add(step).min(last),
        Home => 0,
        End => last,
        _ => *index,
    };
}

pub struct Pages {
    pub index: usize,
    pub count: usize,
}

impl Default for Pages {
    fn default() -> Self {
        Self { index: 0, count: 1 }
    }
}

impl Pages {
    pub fn resize(&mut self, count: usize) {
        self.count = count.max(1);
        self.index = self.index.min(self.count - 1);
    }

    fn step(&mut self, forward: bool) {
        self.index = (self.index + if forward { 1 } else { self.count - 1 }) % self.count;
    }
}

pub struct App {
    pub jobs: Vec<Job>,
    pub rows: Vec<(usize, usize)>,
    pub columns: Vec<Column>,
    pub widths: HashMap<Column, u16>,
    pub sort: Column,
    pub descending: bool,
    pub filter: Filter,
    pub search_history: crate::history::History,
    pub selected: usize,
    pub mode: Mode,
    pub notice: Option<&'static str>,
    pub vim_keys: bool,
    pub panels: HashSet<Panel>,
    pub recent: bool,
    pub grouping: Grouping,
    pub aggregate: bool,
    pub scope: Option<String>,
    pub views: crate::overview::Views,
    pub pending: VecDeque<HashMap<Option<String>, usize>>,
    pub scoped_count: usize,
    pub summary_pages: Pages,
    pub focus: bool,
    pub job_graphs: bool,
    pub graph_pages: Pages,
    pub tree: bool,
    pub folded: HashSet<Key>,
    pub history: VecDeque<crate::resources::Frame>,
    pub job_rows: usize,
    pub overlay_rows: usize,
    pub status: String,
    pub update_ms: u64,
    pub demo: bool,
}

impl App {
    pub fn new(columns: Vec<Column>, sort: Column, filter: Filter) -> Self {
        Self {
            jobs: vec![],
            rows: vec![],
            columns,
            widths: HashMap::new(),
            sort,
            descending: true,
            filter,
            search_history: Default::default(),
            selected: 0,
            mode: Mode::List,
            notice: None,
            vim_keys: true,
            panels: Panel::ALL.into_iter().collect(),
            recent: false,
            grouping: Grouping::default(),
            aggregate: false,
            scope: None,
            views: Default::default(),
            scoped_count: 0,
            pending: VecDeque::new(),
            summary_pages: Pages::default(),
            focus: false,
            job_graphs: false,
            graph_pages: Pages::default(),
            tree: false,
            folded: HashSet::new(),
            history: VecDeque::new(),
            job_rows: 10,
            overlay_rows: 10,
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

    pub fn shows(&self, panel: Panel) -> bool {
        self.panels.contains(&panel)
    }

    pub fn fleet(&self) -> bool {
        self.aggregate && self.scope.is_none()
    }

    pub fn cluster_graphs(&self) -> bool {
        !self.focus && !self.fleet() && !self.job_graphs
    }

    pub fn can_aggregate(&self) -> bool {
        !self.focus
            && self.scope.is_none()
            && self
                .panels
                .iter()
                .any(|p| !matches!(p, Panel::Jobs | Panel::Queue))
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
        let mut picker = Picker::new(choices.into_iter().map(Item::Cluster).collect(), index);
        if let Mode::Picker(old) = &self.mode {
            picker.typing = old.typing;
            if !old.query.is_empty() {
                picker.query.clone_from(&old.query);
                picker.search();
            }
        }
        self.mode = Mode::Picker(picker);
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
        if self.history.len() == 1 && matches!(&self.mode, Mode::Picker(p) if !p.is_columns()) {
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
        indices.retain(|&i| self.filter.matches(&jobs[i]));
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
        let selected = key.and_then(|id| {
            self.rows.iter().position(|r| {
                let job = &jobs[r.0];
                job.cluster == id.0 && job.id == id.1 && job.submitted == id.2
            })
        });
        if selected.is_none() {
            self.notice = None;
            if self.focus {
                self.graph_pages.index = 0;
            }
            if matches!(self.mode, Mode::Detail(_)) {
                self.mode = Mode::List;
            }
        }
        self.selected = selected.unwrap_or(self.selected.min(self.rows.len().saturating_sub(1)));
    }

    fn refresh_rows(&mut self) {
        self.refresh(self.current().map(Job::key));
    }

    fn typing(&self) -> bool {
        matches!(
            &self.mode,
            Mode::Filter { .. } | Mode::Picker(Picker { typing: true, .. })
        )
    }

    pub fn navigation(&self) -> Navigation {
        Navigation::new(self.vim_keys && !self.typing())
    }

    pub fn preferred_navigation(&self) -> Navigation {
        Navigation::new(self.vim_keys)
    }

    fn copy_field(&self, column: Column) -> Action {
        self.current()
            .map_or(Action::Continue, |job| Action::Copy(column.detail(job)))
    }

    pub fn input(&mut self, event: KeyEvent) -> Action {
        use K::*;
        if event.modifiers.contains(KeyModifiers::CONTROL) && event.code == Char('c') {
            return Action::Quit;
        }
        let code = if matches!(self.mode, Mode::Filter { .. }) {
            // The line editor handles the original key including modifiers.
            event.code
        } else if event.modifiers.contains(KeyModifiers::ALT) {
            return Action::Continue;
        } else if event.modifiers.contains(KeyModifiers::CONTROL) {
            if !matches!(self.mode, Mode::Picker(_)) {
                return Action::Continue;
            }
            match event.code {
                Char('n' | 'j') => Down,
                Char('p' | 'k') => Up,
                Char('u') => Delete,
                _ => return Action::Continue,
            }
        } else if self.typing() {
            event.code
        } else {
            self.navigation().translate(event.code)
        };
        self.notice = None;
        let sort = self.sort;
        match &mut self.mode {
            Mode::Filter {
                previous,
                input,
                error,
                selection,
            } => {
                match input.edit(event, self.vim_keys, &self.search_history) {
                    Edit::Cancel => {
                        self.filter = previous.parse().expect("previous filter was valid");
                        let restore = selection.take();
                        self.mode = Mode::List;
                        self.refresh(restore);
                        return Action::Continue;
                    }
                    Edit::Apply => {
                        if error.is_none() {
                            if let Err(e) = self.search_history.record(input.line.value()) {
                                self.notice = Some(match e.kind() {
                                    std::io::ErrorKind::InvalidData => "Invalid history file",
                                    std::io::ErrorKind::WouldBlock => "History busy · save pending",
                                    _ => "History save pending",
                                });
                            }
                            self.mode = Mode::List;
                        }
                        return Action::Continue;
                    }
                    Edit::Unchanged => return Action::Continue,
                    Edit::Changed => {}
                }
                match input.line.value().parse::<Filter>() {
                    Ok(filter) => {
                        *error = None;
                        self.filter = filter;
                        self.selected = 0;
                        self.refresh(None);
                    }
                    Err(e) => {
                        // Keep showing the last valid results while a pattern is incomplete.
                        *error = Some(
                            e.to_string()
                                .lines()
                                .last()
                                .unwrap_or_default()
                                .trim_start_matches("error: ")
                                .to_owned(),
                        );
                    }
                }
            }
            Mode::Picker(picker) => {
                if picker.edit(code) {
                    return Action::Continue;
                }
                match code {
                    Esc | Char('q') | F(2) => self.mode = Mode::List,
                    Char('v') if picker.is_columns() => self.vim_keys = !self.vim_keys,
                    Enter => {
                        let Some(item) = picker.selected().cloned() else {
                            return Action::Continue;
                        };
                        self.mode = Mode::List;
                        match item {
                            Item::Cluster(next) if self.scope != next => {
                                let selected = self.current().map(Job::key);
                                self.scope = next;
                                self.summary_pages.index = 0;
                                self.graph_pages.index = 0;
                                self.selected = 0;
                                self.refresh(selected);
                            }
                            Item::Cluster(_) => {}
                            Item::Column(col) => {
                                self.sort = col;
                                if !self.columns.contains(&col) {
                                    self.columns.push(col);
                                }
                            }
                        }
                    }
                    Char(' ') | Left | Right => {
                        let Some(&Item::Column(col)) = picker.selected() else {
                            return Action::Continue;
                        };
                        if code == Char(' ') {
                            if !self.columns.contains(&col) {
                                self.columns.push(col);
                            } else if self.columns.len() > 1 {
                                self.columns.retain(|&c| c != col);
                                if col == self.sort {
                                    self.sort = Column::sort_key(&self.columns, None).unwrap();
                                }
                            }
                        } else {
                            let width = self.widths.entry(col).or_insert_with(|| col.width());
                            let new = if code == Left { *width - 1 } else { *width + 1 };
                            if col.width_range().contains(&new) {
                                *width = new;
                            }
                        }
                    }
                    _ => navigate(
                        code,
                        &mut picker.cursor,
                        picker.hits.len(),
                        self.overlay_rows,
                    ),
                }
            }
            Mode::Detail(detail) => match code {
                Esc | Enter | Char('q') => self.mode = Mode::List,
                Left => detail.offset = detail.offset.saturating_sub(1),
                Right => detail.offset = detail.offset.saturating_add(1),
                Char('y') => {
                    let col = ALL[detail.index];
                    return self.copy_field(col);
                }
                _ => {
                    let before = detail.index;
                    navigate(code, &mut detail.index, ALL.len(), self.overlay_rows);
                    if detail.index != before {
                        detail.offset = 0;
                    }
                }
            },
            Mode::Help(offset) => match code {
                Up | Down | Home | End | PageDown | PageUp => {
                    navigate(code, offset, usize::MAX, self.overlay_rows)
                }
                _ => self.mode = Mode::List,
            },
            Mode::List => match code {
                Char('q') => return Action::Quit,
                Char('y') => return self.copy_field(Column::Id),
                Char('c') => self.open_clusters(),
                Char('?') | F(1) => self.mode = Mode::Help(0),
                Char('o') | F(2) => self.mode = Mode::Picker(Picker::columns()),
                Enter if self.current().is_some() => self.mode = Mode::Detail(Detail::default()),
                Char('f' | '/') => {
                    self.mode = Mode::Filter {
                        previous: self.filter.text().into(),
                        input: Editor::new(self.filter.text()),
                        error: None,
                        selection: self.current().map(Job::key),
                    }
                }
                Delete | Esc if !self.filter.text().is_empty() => {
                    self.filter = Filter::default();
                    self.refresh_rows();
                }
                Char('+' | '=' | '-') => self.adjust_interval(code != Char('-')),
                Char('r') => {
                    self.descending = !self.descending;
                    self.refresh_rows();
                }
                Left | Right => {
                    let n = self.columns.len();
                    let i = self
                        .columns
                        .iter()
                        .position(|&c| c == self.sort)
                        .unwrap_or_default();
                    self.sort = self.columns[(i + if code == Left { n - 1 } else { 1 }) % n];
                }
                Char(c) if c.is_ascii_digit() => {
                    if let Some(panel) = Panel::from_key(c)
                        && !self.panels.remove(&panel)
                    {
                        self.panels.insert(panel);
                    }
                }
                Char('a') if self.can_aggregate() => {
                    self.aggregate = !self.aggregate;
                    self.graph_pages.index = 0;
                    self.summary_pages.index = 0;
                }
                Char('u') if self.panels.contains(&Panel::Queue) => {
                    self.grouping = self.grouping.next();
                    self.summary_pages.index = 0;
                }
                Char('w') if self.panels.contains(&Panel::Queue) => {
                    self.recent = !self.recent;
                    self.summary_pages.index = 0;
                }
                Char(',' | '.') => self.summary_pages.step(code == Char('.')),
                Char('[' | ']') => self.graph_pages.step(code == Char(']')),
                Char('F') => {
                    self.focus = !self.focus;
                    self.graph_pages.index = 0;
                }
                Char('e') => {
                    self.tree = !self.tree;
                    self.refresh_rows();
                }
                Char(' ') if self.tree => {
                    if let Some(id) = self.current().map(Job::key)
                        && !self.folded.remove(&id)
                        && self
                            .rows
                            .get(self.selected + 1)
                            .is_some_and(|row| row.1 > self.rows[self.selected].1)
                    {
                        self.folded.insert(id);
                    }
                    self.refresh_rows();
                }
                _ => {
                    let before = self.selected;
                    navigate(code, &mut self.selected, self.rows.len(), self.job_rows);
                    if self.focus && self.selected != before {
                        self.graph_pages.index = 0;
                    }
                }
            },
        }
        if sort != self.sort {
            self.refresh_rows();
        }
        Action::Continue
    }
}
