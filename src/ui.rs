mod overview;
mod resources;
use crate::{
    app::{App, Mode},
    columns::{ALL, Column},
    theme::Theme,
};
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Clear, Paragraph, Row, Table},
};
use unicode_width::UnicodeWidthChar;

fn clip(s: &str, max: u16) -> String {
    let mut w = 0;
    let mut result = String::new();
    for c in s.chars().filter(|c| !c.is_control()) {
        if w + c.width().unwrap_or(0) > max as usize {
            while w >= max as usize && !result.is_empty() {
                w -= result.pop().unwrap().width().unwrap_or(0);
            }
            result.push('…');
            break;
        }
        w += c.width().unwrap_or(0);
        result.push(c)
    }
    result
}

fn panel(t: &Theme, title: String, color: &str) -> Block<'static> {
    Block::bordered()
        .border_type(BorderType::Rounded)
        .border_style(Style::new().fg(t.color(color)))
        .title(Span::styled(
            title,
            Style::new().fg(t.color("title")).bold(),
        ))
}

fn spark(t: &Theme, scale: &str, value: Option<f64>) -> Span<'static> {
    if let Some(value) = value {
        let glyph =
            ["▁", "▂", "▃", "▄", "▅", "▆", "▇", "█"][(value.clamp(0., 100.) * 0.079) as usize];
        Span::styled(glyph, Style::new().fg(t.gradient(scale, value)))
    } else {
        Span::styled("·", Style::new().fg(t.color("inactive_fg")))
    }
}

#[derive(Clone, Copy, Default)]
struct Grid {
    cols: usize,
    rows: usize,
}
impl Grid {
    fn capacity(self) -> usize {
        self.cols * self.rows
    }

    // Spread rows evenly over the shared pages. Panels which already fit
    // stay visible on every page.
    fn cells(self, app: &App, area: Rect, n: usize) -> impl Iterator<Item = (usize, Rect)> {
        let (start, end) = if self.capacity() == 0 {
            (0, 0)
        } else if n <= self.capacity() {
            (0, n)
        } else {
            let rows = n.div_ceil(self.cols);
            let first = rows * app.detail_page / app.detail_pages;
            let last = (rows * (app.detail_page + 1) / app.detail_pages).max(first + 1);
            (first * self.cols, (last * self.cols).min(n))
        };
        (start..end).enumerate().map(move |(i, index)| {
            let col = i % self.cols;
            let x = col * area.width as usize / self.cols;
            let w = (col + 1) * area.width as usize / self.cols - x;
            (
                index,
                Rect::new(
                    area.x + x as u16,
                    area.y + (i / self.cols) as u16,
                    w as u16,
                    1,
                ),
            )
        })
    }
}

fn trace_count(job: &crate::data::Job, metric: usize) -> usize {
    if metric == 0 {
        job.task_traces.len()
    } else {
        job.gpu_traces.len()
    }
}

// CPU, SM and HBM have a summary row and two borders. The NVLink grid
// follows its host totals and only needs the borders.
fn grids(app: &App, width: u16, room: u16, links: bool) -> [Grid; 4] {
    let mut grid = [Grid::default(); 4];
    let Some(job) = app.current() else {
        return grid;
    };
    let enabled = [app.cpu, app.sm, app.hbm, links];
    let mut remaining = (room as usize)
        .saturating_sub(3 * enabled[..3].iter().filter(|&&v| v).count() + 2 * links as usize);
    let mut desired = [0; 4];
    for i in 0..4 {
        let n = trace_count(job, i);
        if !enabled[i] || n == 0 {
            continue;
        }
        let target = if i == 0 && room >= 32 { 2 } else { 4 };
        let cell = if i == 3 { 54 } else { 26 };
        grid[i].cols = target.min((width as usize / cell).max(1)).min(n);
        desired[i] = n.div_ceil(grid[i].cols);
        if remaining > 0 {
            grid[i].rows = 1;
            remaining -= 1;
        }
    }
    while remaining > 0 {
        let Some(i) = (0..4)
            .filter(|&i| grid[i].rows < desired[i])
            .max_by_key(|&i| desired[i] * 1000 / (grid[i].rows + 1))
        else {
            break;
        };
        grid[i].rows += 1;
        remaining -= 1;
    }
    grid
}

fn percent_line<T: Copy>(
    trace: &crate::trace::Trace<T>,
    read: fn(T) -> Option<f64>,
    t: &Theme,
    metric: usize,
    width: usize,
) -> Line<'static> {
    let scale = ["cpu", "gpu", "used"][metric];
    let label_width = if metric == 0 { 4 } else { 6 };
    let available = width.saturating_sub(label_width + 9);
    let samples = &trace.history;
    let mut parts = vec![
        Span::styled(
            format!(" {:>label_width$} ", trace.label),
            Style::new().fg(t.color("graph_text")),
        ),
        Span::raw(" ".repeat(available.saturating_sub(samples.len()))),
    ];
    parts.extend(
        samples
            .iter()
            .skip(samples.len().saturating_sub(available))
            .map(|&v| spark(t, scale, read(v))),
    );
    let value = read(trace.value);
    let percent = value
        .map(|v| format!("{v:.0}%"))
        .unwrap_or_else(|| "—".into());
    let color = value
        .map(|v| t.gradient(scale, v))
        .unwrap_or(t.color("inactive_fg"));
    parts.push(Span::styled(
        format!(" {percent:>4} "),
        Style::new().fg(color).bold(),
    ));
    Line::from(parts)
}

fn draw_grid(f: &mut Frame, area: Rect, app: &App, t: &Theme, metric: usize, grid: Grid) {
    let Some(job) = app.current() else { return };
    for (index, cell) in grid.cells(app, area, trace_count(job, metric)) {
        let width = cell.width as usize;
        let mut line = match metric {
            0 => percent_line(&job.task_traces[index], |v| v, t, metric, width),
            1 => percent_line(&job.gpu_traces[index], |v| v.sm, t, metric, width),
            _ => percent_line(&job.gpu_traces[index], |v| v.hbm, t, metric, width),
        };
        if cell.right() < area.right() {
            line.spans
                .push(Span::styled("│", Style::new().fg(t.color("div_line"))));
        }
        f.render_widget(line, cell);
    }
}

fn heatmap(f: &mut Frame, area: Rect, app: &App, t: &Theme, metric: usize, grid: Grid) {
    let (label, scale, outline) = [
        ("1 CPU", "cpu", "cpu_box"),
        ("5 SM", "gpu", "gpu_box"),
        ("6 HBM", "used", "gpu_box"),
    ][metric];
    let scope = if app.focus
        && let Some(job) = app.current()
    {
        let n = trace_count(job, metric);
        let count = match (metric, n) {
            (0, _) => format!("{n} tasks"),
            (_, 0) if job.gpus == Some(0) => "no GPUs".into(),
            (_, 0) => "per-GPU data unavailable".into(),
            _ => format!("{n} GPUs  ·  node.gpu"),
        };
        let page = if grid.capacity() > 0 && n > grid.capacity() {
            format!("  ·  [ ] {}/{}", app.detail_page + 1, app.detail_pages)
        } else {
            String::new()
        };
        format!("selected  ·  {count}{page}")
    } else if app.focus {
        "no job selected".into()
    } else if app.cluster_graphs() {
        let mut title = String::from("clusters");
        if app.detail_pages > 1 {
            title.push_str(&format!(
                "  ·  [ ] {}/{}",
                app.detail_page + 1,
                app.detail_pages
            ));
        }
        if metric == 0 {
            title.push_str("  ·  % of task requests");
        }
        title
    } else {
        "jobs".to_owned()
    };
    let block = panel(t, format!(" {label}  ·  {scope}  ·  old ──▶ now "), outline);
    let inner = block.inner(area);
    f.render_widget(block, area);
    let height = if app.focus { 1 } else { inner.height as usize };
    if app.focus {
        draw_grid(
            f,
            Rect::new(
                inner.x,
                inner.y + 1,
                inner.width,
                inner.height.saturating_sub(1),
            ),
            app,
            t,
            metric,
            grid,
        );
    }
    let rows: Vec<_> = if app.cluster_graphs() {
        app.graph_clusters()
            .skip(app.detail_page * height)
            .take(height)
            .map(|name| (name, None, false))
            .collect()
    } else {
        let start = (app.selected + 1).saturating_sub(height);
        app.rows
            .iter()
            .enumerate()
            .skip(start)
            .take(height)
            .map(|(index, &(idx, _))| {
                let job = &app.jobs[idx];
                (job.name.as_str(), Some(job.key()), index == app.selected)
            })
            .collect()
    };
    let names = if app.cluster_graphs() { 26 } else { 18 }.min(inner.width / 3);
    let width = inner.width.saturating_sub(names + 9) as usize;
    for (y, (name, key, selected)) in rows.into_iter().enumerate() {
        let style = Style::new().fg(t.color(if selected { "hi_fg" } else { "graph_text" }));
        let mut cells = vec![
            Span::styled(if selected { "› " } else { "  " }, style),
            Span::styled(
                format!("{:<n$}", clip(name, names), n = names as usize),
                style,
            ),
            Span::raw(" ".repeat(width.saturating_sub(app.history.len()))),
        ];
        let reading = |frame: &crate::resources::Frame| {
            match &key {
                Some(key) => frame.jobs.get(key),
                None => frame.clusters.get(name),
            }
            .and_then(|sample| sample.utilization[metric])
        };
        for frame in app
            .history
            .iter()
            .skip(app.history.len().saturating_sub(width))
        {
            cells.push(spark(t, scale, reading(frame)).bg(t.color("meter_bg")));
        }
        let current = app
            .history
            .back()
            .and_then(reading)
            .map(|v| format!("{v:.0}%"))
            .unwrap_or_else(|| "—".into());
        cells.push(Span::styled(format!(" {current:>5}"), style.bold()));
        f.render_widget(
            Line::from(cells),
            Rect::new(inner.x, inner.y + y as u16, inner.width, 1),
        );
    }
}

// Keep the sort field in view when there is no room for all columns.
fn visible(app: &App, width: u16) -> Vec<(Column, u16)> {
    use Column::*;
    // Give scarce space to identity and utilization, preserving display order.
    let mut ranked = app.columns.clone();
    ranked.sort_by_key(|&c| {
        if c == app.sort {
            0
        } else {
            match c {
                Name => 1,
                Gpus => 2,
                Sm | Cpu => 3,
                Mem | Hbm => 4,
                User | Device => 5,
                _ => 6,
            }
        }
    });
    // A wide sort column still fits when the terminal shrinks.
    let cells = |c| app.width(c).min(width.saturating_sub(1));
    let mut left = width;
    let mut chosen = vec![];
    for c in ranked {
        if cells(c) < left {
            chosen.push(c);
            left -= cells(c) + 1;
        }
    }
    let mut result: Vec<_> = app
        .columns
        .iter()
        .filter(|c| chosen.contains(c))
        .map(|c| (*c, cells(*c)))
        .collect();
    if !app.widths.contains_key(&Name)
        && let Some(p) = result.iter_mut().find(|(c, _)| *c == Column::Name)
    {
        p.1 += left
    }
    result
}

fn table(f: &mut Frame, area: Rect, app: &mut App, t: &Theme) {
    let arrow = if app.descending { "↓" } else { "↑" };
    let cols = visible(app, area.width.saturating_sub(2));
    let hidden = app.columns.len() - cols.len();
    let title = format!(
        " 4 Jobs  {}/{}  ·  {} {}  {}{} ",
        app.rows.len(),
        app.scoped_count,
        app.sort.key(),
        arrow,
        if app.tree { "tree  " } else { "" },
        if hidden > 0 {
            format!("+{hidden} hidden")
        } else {
            String::new()
        }
    );
    let block = panel(t, title, "proc_box");
    let inner = block.inner(area);
    f.render_widget(block, area);
    app.page = inner.height.saturating_sub(1).max(1) as usize;
    if app.rows.is_empty() {
        f.render_widget(
            Paragraph::new(if app.history.is_empty() {
                "  Waiting for job data…"
            } else {
                "  No matching jobs"
            })
            .fg(t.color("inactive_fg")),
            inner,
        );
        return;
    }
    let header = Row::new(cols.iter().map(|&(c, _)| {
        Cell::from(c.title()).fg(t.color(if c == app.sort { "hi_fg" } else { "title" }))
    }))
    .bold();
    let start = (app.selected + 1).saturating_sub(app.page);
    let rows = app
        .rows
        .iter()
        .enumerate()
        .skip(start)
        .take(app.page)
        .map(|(i, &(idx, depth))| {
            let j = &app.jobs[idx];
            let sel = i == app.selected;
            let row = Row::new(cols.iter().map(|&(col, w)| {
                let mut s = col.display(j);
                if app.tree && col == Column::Name {
                    let marker = if app.folded.contains(&j.key()) {
                        "▸ "
                    } else if depth > 0 {
                        "└ "
                    } else {
                        ""
                    };
                    s = format!("{}{marker}{s}", "  ".repeat(depth.saturating_sub(1)));
                }
                let mut cell = Cell::from(clip(&s, w));
                if !sel {
                    if let Some(v) = match col {
                        Column::Cpu => j.cpu,
                        Column::Sm => j.sm,
                        Column::Mem => j.mem,
                        Column::Hbm => j.hbm,
                        Column::Busy => j.busy,
                        Column::Copy => j.copy,
                        _ => None,
                    } {
                        cell = cell.fg(t.gradient("process", v))
                    } else if s == "—" {
                        cell = cell.fg(t.color("inactive_fg"))
                    }
                }
                cell
            }));
            if sel {
                row.bg(t.color("selected_bg"))
                    .fg(t.color("selected_fg"))
                    .bold()
            } else {
                row
            }
        });
    f.render_widget(
        Table::new(rows, cols.iter().map(|p| Constraint::Length(p.1))).header(header),
        inner,
    );
}

fn overlay(f: &mut Frame, app: &App, t: &Theme) {
    let mut lines = vec![];
    let (title, focus) = match app.mode {
        Mode::Clusters { ref choices, index } => {
            let width = f.area().width.min(80).saturating_sub(2);
            let stats = width >= 50;
            let names = width.saturating_sub(if stats { 30 } else { 6 });
            if stats {
                lines.push(
                    Line::from(format!(
                        "     {:<n$} {:>8} {:>14}",
                        "Cluster",
                        "Jobs",
                        "Free / total",
                        n = names as usize
                    ))
                    .bold()
                    .fg(t.color("title")),
                );
            }
            for (i, scope) in choices.iter().enumerate() {
                let active = if scope == &app.scope { "●" } else { " " };
                let cursor = if index == i { "›" } else { " " };
                let name = clip(scope.as_deref().unwrap_or("All clusters"), names);
                let mut label = format!(" {cursor} {active} {name:<n$}", n = names as usize);
                if stats {
                    let jobs = app
                        .jobs
                        .iter()
                        .filter(|j| scope.as_ref().is_none_or(|c| c == &j.cluster))
                        .count();
                    let free = app
                        .views
                        .get(scope)
                        .and_then(|v| v.slots())
                        .map(|s| format!("{} / {}", s.free, s.total))
                        .unwrap_or_else(|| "—".into());
                    label.push_str(&format!(" {jobs:>8} {free:>14}"));
                }
                let line = Line::from(label);
                lines.push(if i == index {
                    line.bg(t.color("selected_bg"))
                        .fg(t.color("selected_fg"))
                        .bold()
                } else {
                    line
                });
            }
            (
                " Cluster  ·  ↑ ↓ select  ·  Enter apply  ·  Esc cancel ".into(),
                index + stats as usize,
            )
        }
        Mode::Columns(index) => {
            for (i, c) in ALL.iter().enumerate() {
                let check = if app.columns.contains(c) { "×" } else { " " };
                let line = Line::from(format!(
                    " [{check}] {:<12} {:>3}   {}",
                    c.key(),
                    app.width(*c),
                    c.title()
                ));
                lines.push(if index == i {
                    line.bg(t.color("selected_bg"))
                        .fg(t.color("selected_fg"))
                        .bold()
                } else {
                    line
                });
            }
            let (vim, resize) = if app.vim_keys {
                ("on", "h/l")
            } else {
                ("off", "← →")
            };
            (
                format!(
                    " Columns   v Vim {vim}   {resize} width   Space toggle   Enter sort   Esc close "
                ),
                index,
            )
        }
        Mode::Detail(index) => {
            let Some(j) = app.current() else { return };
            for (i, c) in ALL.iter().enumerate() {
                let value = clip(&c.display(j), f.area().width.saturating_sub(15));
                let line = Line::from(format!(" {:<11} {value}", c.key()));
                lines.push(if i == index {
                    line.bg(t.color("selected_bg")).fg(t.color("selected_fg"))
                } else {
                    line
                });
            }
            (" Details  ·  ↑ ↓ scroll  ·  Esc close ".into(), index)
        }
        Mode::Help => {
            if app.vim_keys {
                lines.extend(
                    [
                        " j k         Down / up         g G First / last job",
                        " h l         Previous / next sort column     H Help",
                        "             In columns, j k move and h l resize",
                    ]
                    .into_iter()
                    .map(Line::from),
                );
            }
            lines.extend(
                [
                    " ↑ ↓         Select a job      Home End PgUp PgDn",
                    " ← →         Sort by previous / next enabled column",
                    " + / -       Longer / shorter update interval",
                    " r           Reverse order     e Tree     Space Fold",
                    " f or /      Filter            Del Clear     Esc Cancel / clear list filter",
                    "             user:ada gpus>=4 cpu<80 elapsed>5m",
                    "             sm:? finds jobs without a reading",
                    " c           Choose cluster for all panels",
                    " o or F2     Columns (v toggles Vim keys inside)",
                    " Enter       Job details",
                    " 1 / 5 / 6   CPU / SM / HBM histories",
                    " 2 / 3 / 4   Memory & disk / network (NVLink per GPU in focus) / jobs",
                    " 7 / 8       Capacity / queue    w Waits or starts",
                    " , / .       Previous / next summary page",
                    " F           Focus tasks, GPUs and job hosts",
                    " [ ]         Previous / next cluster or focused graph page",
                    " ·           No sample         — Value unavailable",
                    " q           Quit              ? Help",
                ]
                .into_iter()
                .map(Line::from),
            );
            (" iristop  ·  any key to close ".into(), 0)
        }
        _ => return,
    };
    let a = f.area();
    let w = if matches!(app.mode, Mode::Detail(_)) {
        a.width
    } else {
        a.width.min(80)
    };
    let h = a.height.min(lines.len() as u16 + 2);
    let rect = Rect::new((a.width - w) / 2, (a.height - h) / 2, w, h);
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .scroll((((focus + 1) as u16).saturating_sub(h.saturating_sub(2)), 0))
            .bg(t.color("main_bg"))
            .fg(t.color("main_fg"))
            .block(panel(t, title, "proc_box")),
        rect,
    );
}

// Keep the same key names and order when toggling focus. Omit whole
// hints at the right edge rather than clipping a key away from its action.
fn key_hints(app: &App, width: u16) -> String {
    if matches!(app.mode, Mode::Filter(_)) {
        return " Enter or ↓ apply   Esc cancel   Del clear ".into();
    }
    let (movement, sort, help) = if app.vim_keys {
        ("j/k move", "h/l sort", "H help")
    } else {
        ("↑/↓ move", "←/→ sort", "h help")
    };
    let toggle = if app.focus { "F overview" } else { "F focus" };
    let mut line = String::new();
    for hint in [
        "c cluster",
        movement,
        toggle,
        help,
        "q quit",
        "/ filter",
        if app.focus || app.detail_pages > 1 {
            "[ ] pages"
        } else {
            ""
        },
        sort,
        "o columns",
        "1–8 boxes",
        "r reverse",
        "e tree",
        if app.vim_keys { "g/G first/last" } else { "" },
    ] {
        if hint.is_empty() {
            continue;
        }
        let sep = if line.is_empty() { " " } else { "   " };
        if line.chars().count() + sep.len() + hint.chars().count() > width as usize {
            break;
        }
        line.push_str(sep);
        line.push_str(hint);
    }
    line
}

pub fn draw(f: &mut Frame, app: &mut App, t: &Theme) {
    let area = f.area();
    f.render_widget(
        Block::new().bg(t.color("main_bg")).fg(t.color("main_fg")),
        area,
    );
    if area.width < 30 || area.height < 6 {
        f.render_widget(Paragraph::new("Resize to 30 × 6 or larger"), area);
        return;
    }
    let count = app.cpu as u16 + app.sm as u16 + app.hbm as u16;
    let room = area.height.saturating_sub(if app.table { 7 } else { 3 });
    let links = app.focus
        && app.net
        && app.current().is_some_and(|j| !j.gpu_traces.is_empty())
        && room >= 3 * count + 3;
    let link_min = 3 * links as u16;
    let host_height = resources::height(app, area.width, room - link_min, count);
    let room = room.saturating_sub(host_height);
    let summary = overview::height(
        app,
        area,
        room.saturating_sub(link_min + if app.focus { count } else { 0 }),
        count,
    );
    let room = room.saturating_sub(summary);
    let clusters = if app.cluster_graphs() {
        app.graph_clusters().count()
    } else {
        0
    };
    let steps = if app.focus {
        1
    } else if app.cluster_graphs() {
        // Leave space for a few job rows where possible.
        let available = room.saturating_sub(if app.table { 2 } else { 0 }) / count.max(1);
        clusters.clamp(1, available.saturating_sub(2).max(1) as usize) as u16
    } else {
        app.rows.len().clamp(
            1,
            if app.table {
                (room as usize / 5).clamp(1, 12)
            } else {
                40
            },
        ) as u16
    };
    let height = if count == 0 || room / count < 3 {
        0
    } else {
        (steps + 2).min(room / count)
    };
    let grid = if app.focus && (height > 0 || links) {
        grids(app, area.width - 2, room, links)
    } else {
        [Grid::default(); 4]
    };
    app.detail_pages = (0..4)
        .filter(|&i| grid[i].capacity() > 0)
        .filter_map(|i| {
            app.current()
                .map(|j| trace_count(j, i).div_ceil(grid[i].capacity()))
        })
        .max()
        .unwrap_or(1);
    if height > 2 && app.cluster_graphs() {
        app.detail_pages = clusters.div_ceil(usize::from(height - 2)).max(1);
    }
    app.detail_page = app.detail_page.min(app.detail_pages - 1);
    let [
        top,
        cpu,
        sm,
        hbm,
        hosts,
        nvlink,
        summaries,
        body,
        filter,
        help,
    ] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(height * app.cpu as u16 + grid[0].rows as u16),
        Constraint::Length(height * app.sm as u16 + grid[1].rows as u16),
        Constraint::Length(height * app.hbm as u16 + grid[2].rows as u16),
        Constraint::Length(host_height),
        Constraint::Length(2 * links as u16 + grid[3].rows as u16),
        Constraint::Length(summary),
        Constraint::Min(0),
        Constraint::Length(1),
        Constraint::Length(1),
    ])
    .areas(area);
    f.render_widget(
        Line::from(vec![
            Span::styled(
                " iristop ",
                Style::new()
                    .fg(t.color("main_bg"))
                    .bg(t.color("hi_fg"))
                    .bold(),
            ),
            Span::styled(
                format!("  − {}s +", app.update_ms as f64 / 1000.),
                Style::new().fg(t.color("hi_fg")),
            ),
            Span::styled(
                format!("  [c] {}", app.scope.as_deref().unwrap_or("All clusters")),
                Style::new().fg(t.color("title")).bold(),
            ),
            Span::raw(format!("  ·  {}", app.status)),
            Span::raw(
                if app.overview().activity.is_empty() || app.status != "LIVE" {
                    String::new()
                } else {
                    format!("  ·  {}", app.overview().activity)
                },
            ),
        ]),
        top,
    );
    if cpu.height > 0 {
        heatmap(f, cpu, app, t, 0, grid[0])
    }
    if sm.height > 0 {
        heatmap(f, sm, app, t, 1, grid[1])
    }
    if hbm.height > 0 {
        heatmap(f, hbm, app, t, 2, grid[2]);
    }
    resources::draw(f, hosts, app, t);
    if links {
        resources::nvlink(f, nvlink, app, t, grid[3]);
    }
    overview::draw(f, summaries, app, t);
    if app.table {
        table(f, body, app, t)
    }
    let info = if matches!(app.mode, Mode::Filter(_)) {
        format!(" / {}▎", app.filter)
    } else {
        format!(
            " {}  {}",
            if app.filter.is_empty() {
                "".into()
            } else {
                format!("[{}]", app.filter)
            },
            app.current()
                .map(|j| format!("{}  ·  {}  ·  {}", j.id, j.cluster, j.state))
                .unwrap_or_default()
        )
    };
    f.render_widget(Line::from(info).fg(t.color("hi_fg")), filter);
    f.render_widget(
        Line::from(key_hints(app, help.width)).fg(t.color("graph_text")),
        help,
    );
    overlay(f, app, t)
}
