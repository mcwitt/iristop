use super::*;

#[derive(Clone, Copy, Default)]
pub(super) struct Grid {
    pub(super) cols: usize,
    pub(super) rows: usize,
}
impl Grid {
    pub(super) fn capacity(self) -> usize {
        self.cols * self.rows
    }

    // Spread rows evenly over the shared pages. Panels which already fit
    // stay visible on every page.
    pub(super) fn cells(
        self,
        app: &App,
        area: Rect,
        n: usize,
    ) -> impl Iterator<Item = (usize, Rect)> {
        let (start, end) = if self.capacity() == 0 {
            (0, 0)
        } else if n <= self.capacity() {
            (0, n)
        } else {
            let rows = n.div_ceil(self.cols);
            let first = rows * app.graph_pages.index / app.graph_pages.count;
            let last = (rows * (app.graph_pages.index + 1) / app.graph_pages.count).max(first + 1);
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

pub(super) fn trace_count(job: &crate::data::Job, metric: usize) -> usize {
    if metric == 0 {
        job.task_traces.len()
    } else {
        job.gpu_traces.len()
    }
}

// CPU, SM and HBM need a summary and two borders. Network already
// includes its borders and host totals. Only the grid label is extra.
pub(super) fn grids(app: &App, width: u16, room: u16, enabled: [bool; 4]) -> [Grid; 4] {
    let mut grid = [Grid::default(); 4];
    let Some(job) = app.current() else {
        return grid;
    };
    let mut remaining = (room as usize)
        .saturating_sub(3 * enabled[..3].iter().filter(|&&v| v).count() + enabled[3] as usize);
    let mut desired = [0; 4];
    // Reserve one GPU row before allocating the other detail rows.
    for i in [3, 0, 1, 2] {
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
    shared: bool,
) -> (Line<'static>, bool) {
    let scale = ["cpu", "gpu", "used"][metric];
    let label_width = if metric == 0 { 4 } else { 6 };
    let digits = if shared { 5 } else { 4 };
    let available = width.saturating_sub(label_width + 5 + digits);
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
    let (percent, starred) = percentage(value, shared);
    let color = value
        .map(|v| t.gradient(scale, v))
        .unwrap_or(t.color("inactive_fg"));
    parts.push(Span::styled(
        format!(" {percent:>digits$} "),
        Style::new().fg(color).bold(),
    ));
    (Line::from(parts), starred)
}

// Only values actually rendered in this frame contribute to the footer.
fn percentage(value: Option<f64>, shared: bool) -> (String, bool) {
    match value {
        Some(v) if shared => (format!("{v:.0}%*"), true),
        Some(v) => (format!("{v:.0}%"), false),
        None => ("—".into(), false),
    }
}

fn draw_grid(f: &mut Frame, area: Rect, app: &App, t: &Theme, metric: usize, grid: Grid) -> bool {
    let Some(job) = app.current() else {
        return false;
    };
    let shared = job.shared_gpus;
    let mut starred = false;
    for (index, cell) in grid.cells(app, area, trace_count(job, metric)) {
        let width = cell.width as usize;
        let (mut line, marked) = match metric {
            0 => percent_line(&job.task_traces[index], |v| v, t, metric, width, false),
            1 => percent_line(&job.gpu_traces[index], |v| v.sm, t, metric, width, shared),
            _ => percent_line(&job.gpu_traces[index], |v| v.hbm, t, metric, width, shared),
        };
        if cell.right() < area.right() {
            line.spans
                .push(Span::styled("│", Style::new().fg(t.color("div_line"))));
        }
        starred |= marked;
        f.render_widget(line, cell);
    }
    starred
}

pub(super) fn page_label(app: &App, paged: bool) -> String {
    if paged {
        format!(
            " · [ ] {}/{}",
            app.graph_pages.index + 1,
            app.graph_pages.count
        )
    } else {
        String::new()
    }
}

struct HistoryRow<'a> {
    name: &'a str,
    job: Option<crate::data::Key>,
    shared_gpus: bool,
    selected: bool,
}

fn history_rows(app: &App, height: usize) -> Vec<HistoryRow<'_>> {
    if height == 0 {
        return vec![];
    }
    if !app.focus && app.fleet() {
        vec![HistoryRow {
            name: "Fleet",
            job: None,
            shared_gpus: false,
            selected: false,
        }]
    } else if app.cluster_graphs() {
        app.graph_clusters()
            .skip(app.graph_pages.index * height)
            .take(height)
            .map(|name| HistoryRow {
                name,
                job: None,
                shared_gpus: false,
                selected: false,
            })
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
                HistoryRow {
                    name: &job.name,
                    job: Some(job.key()),
                    shared_gpus: job.shared_gpus,
                    selected: index == app.selected,
                }
            })
            .collect()
    }
}

pub(super) fn draw(f: &mut Frame, areas: [Rect; 3], app: &App, t: &Theme, grid: [Grid; 4]) -> bool {
    // All three graphs share the same summary rows, regardless of grid sizes.
    let Some(area) = areas.iter().find(|a| a.height > 0) else {
        return false;
    };
    let height = if app.focus {
        1
    } else {
        area.height.saturating_sub(2) as usize
    };
    let rows = history_rows(app, height);
    let mut starred = false;
    for (metric, area) in areas.into_iter().enumerate() {
        if area.height > 0 {
            starred |= heatmap(f, area, app, t, metric, grid[metric], &rows);
        }
    }
    starred
}

fn heatmap(
    f: &mut Frame,
    area: Rect,
    app: &App,
    t: &Theme,
    metric: usize,
    grid: Grid,
    rows: &[HistoryRow<'_>],
) -> bool {
    let label = Panel::GRAPHS[metric];
    let (scale, outline) = [("cpu", "cpu_box"), ("gpu", "gpu_box"), ("used", "gpu_box")][metric];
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
        let page = page_label(app, grid.capacity() > 0 && n > grid.capacity());
        let scope = if metric != 0 && job.shared_gpus {
            "shared nodes"
        } else {
            "selected"
        };
        format!("{scope}  ·  {count}{page}")
    } else if app.focus {
        "no job selected".into()
    } else if app.cluster_graphs() || app.fleet() {
        let mut title = if app.fleet() {
            "fleet".to_owned()
        } else {
            format!("clusters{}", page_label(app, app.graph_pages.count > 1))
        };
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
    let mut starred = false;
    if app.focus {
        starred |= draw_grid(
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
    let names = if app.cluster_graphs() { 26 } else { 18 }.min(inner.width / 3);
    let width = inner.width.saturating_sub(names + 9) as usize;
    for (y, row) in rows.iter().enumerate() {
        let selected = row.selected;
        let style = Style::new().fg(t.color(if selected { "hi_fg" } else { "graph_text" }));
        let mut cells = vec![
            Span::styled(if selected { "› " } else { "  " }, style),
            Span::styled(
                format!("{:<n$}", clip(row.name, names), n = names as usize),
                style,
            ),
            Span::raw(" ".repeat(width.saturating_sub(app.history.len()))),
        ];
        let reading = |frame: &crate::resources::Frame| {
            frame
                .sample(row.job.as_ref(), app.cluster_graphs().then_some(row.name))
                .and_then(|sample| sample.utilization[metric])
        };
        for frame in app
            .history
            .iter()
            .skip(app.history.len().saturating_sub(width))
        {
            cells.push(spark(t, scale, reading(frame)).bg(t.color("meter_bg")));
        }
        let (current, marked) = percentage(
            app.history.back().and_then(reading),
            metric != 0 && row.shared_gpus,
        );
        starred |= marked;
        cells.push(Span::styled(format!(" {current:>5}"), style.bold()));
        f.render_widget(
            Line::from(cells),
            Rect::new(inner.x, inner.y + y as u16, inner.width, 1),
        );
    }
    starred
}
