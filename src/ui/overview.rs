use super::*;
use crate::overview::{Grouping, Queue, Slots};

fn wait(ms: Option<i64>) -> String {
    let Some(ms) = ms else { return "—".into() };
    let s = ms / 1000;
    match s {
        0..60 => format!("{s}s"),
        60..3600 => format!("{}m", s / 60),
        3600..86400 => format!("{}h{:02}", s / 3600, s / 60 % 60),
        _ => format!("{}d{:02}", s / 86400, s / 3600 % 24),
    }
}

fn pct(t: &Theme, x: Option<f64>) -> Span<'static> {
    let label = x.map(|v| format!("{v:.0}%")).unwrap_or_else(|| "—".into());
    Span::styled(
        format!("{label:>5}"),
        Style::new().fg(x
            .map(|v| t.gradient("process", v))
            .unwrap_or(t.color("inactive_fg"))),
    )
}

fn snapshot(app: &App) -> Option<&Queue> {
    if app.recent {
        app.overview().recent.as_deref()
    } else {
        app.overview().pending.as_deref()
    }
}

fn capacity_rows(app: &App) -> usize {
    if app.fleet() {
        1
    } else {
        app.overview().capacity.len()
    }
}

fn capacity(app: &App, t: &Theme, w: usize, rows: usize, page: usize) -> Vec<Line<'static>> {
    let fleet;
    let data = if app.fleet() {
        fleet = [app.overview().fleet_capacity()];
        fleet.as_slice()
    } else {
        &app.overview().capacity
    };
    let w = w.saturating_sub(1);
    let label = "Free GPUs";
    let ratio = |s: Slots| format!("{}/{}", s.free, s.total);
    let free = 1 + data
        .iter()
        .filter_map(|c| c.slots)
        .map(|s| ratio(s).len())
        .max()
        .unwrap_or(0)
        .max(label.len());
    // Keep the full ratio and a readable cluster name on narrow panels.
    let metrics = w >= 8 + 6 + free + 10;
    let fixed = 6 + free + if metrics { 10 } else { 0 };
    let name = data
        .iter()
        .map(|c| c.cluster.chars().count() + 1)
        .max()
        .unwrap_or(12)
        .clamp(12, 32)
        .min(w.saturating_sub(fixed));
    let bar = w.saturating_sub(name + fixed);
    let extra = if metrics { "   SM  HBM" } else { "" };
    let mut lines = vec![
        Line::from(format!(
            " {:<name$}{:bar$}{:>5}{label:>free$}{extra}",
            if app.fleet() { "Scope" } else { "Cluster" },
            "",
            "Used",
        ))
        .fg(t.color("title"))
        .bold(),
    ];
    if data.is_empty() {
        lines.push(Line::from(" Capacity unavailable").fg(t.color("inactive_fg")));
    }
    for c in data.iter().skip(page * rows).take(rows) {
        let used = c
            .slots
            .map(|s| 100. * (s.total - s.free) as f64 / s.total as f64);
        let mut spans = vec![Span::raw(format!(
            " {:<name$}",
            clip(&c.cluster, name as u16)
        ))];
        let filled = used
            .map(|p| (p * bar as f64 / 100.).round() as usize)
            .unwrap_or(0);
        for i in 0..bar {
            spans.push(if i < filled {
                Span::styled(
                    "█",
                    Style::new().fg(t.gradient("used", 100. * (i + 1) as f64 / bar as f64)),
                )
            } else {
                Span::styled("░", Style::new().fg(t.color("inactive_fg")))
            });
        }
        spans.push(pct(t, used));
        let n = c.slots.map(ratio).unwrap_or_else(|| "—".into());
        spans.push(Span::raw(format!("{n:>free$}")));
        if metrics {
            spans.push(pct(t, c.sm));
            spans.push(pct(t, c.hbm));
        }
        lines.push(Line::from(spans));
    }
    lines
}

fn queue(app: &App, t: &Theme, w: usize, rows: usize, page: usize) -> Vec<Line<'static>> {
    let Some(queue) = snapshot(app) else {
        return vec![Line::from(" Queue data unavailable").fg(t.color("inactive_fg"))];
    };
    let header = Style::new().fg(t.color("title")).bold();
    let highlight = Style::new().fg(t.color("hi_fg"));
    let mut lines = vec![];
    let w = w.saturating_sub(2);
    let field = |s: &str, width: usize| -> String {
        if width == 0 {
            return String::new();
        }
        format!("{:<n$} ", clip(s, (width - 1) as u16), n = width - 1)
    };
    let number = |n: Option<i64>| n.map(|x| x.to_string()).unwrap_or_else(|| "—".into());
    if app.grouping == Grouping::Job {
        let jobs = queue.jobs.iter().skip(page * rows).take(rows);
        let cluster = if app.scope.is_none() && w >= 59 {
            (w / 5).min(24)
        } else {
            0
        };
        // Leave spare room for long job paths, especially beside Capacity.
        let user = if w >= 35 {
            jobs.clone()
                .map(|j| unicode_width::UnicodeWidthStr::width(j.user.as_str()) + 1)
                .max()
                .unwrap_or(0)
                .clamp(5, (w / 5).min(17))
        } else {
            0
        };
        let band = (w / 4).clamp(6, 12);
        let name = w.saturating_sub(cluster + user + band + 12);
        let labels = |n: &str, u: &str, b: &str, c: &str| {
            format!(
                " {}{}{}{}",
                field(n, name),
                field(u, user),
                field(b, band),
                field(c, cluster)
            )
        };
        lines.push(
            Line::from(format!(
                "{}{:>5}{:>7}",
                labels("Job", "User", "Band", "Cluster"),
                "GPUs",
                "Wait ↓"
            ))
            .style(header),
        );
        for j in jobs {
            lines.push(Line::from(vec![
                Span::raw(labels(&j.name, &j.user, &j.band, &j.cluster)),
                Span::raw(format!("{:>5}", number(j.gpus))),
                Span::styled(format!("{:>7}", wait(j.wait_ms)), highlight),
            ]));
        }
    } else {
        let users = app.grouping == Grouping::UserBand;
        let groups = if users { &queue.users } else { &queue.bands };
        let show_median = !users || w >= 37;
        let cols = if show_median { 4 } else { 3 };
        let col = (w.saturating_sub(if users { 25 } else { 11 }) / cols).clamp(5, 10);
        let space = w.saturating_sub(col * cols);
        let band = if users { (space / 2).min(12) } else { space };
        let user = space - band;
        let last = if app.recent || col < 6 {
            "Max"
        } else {
            "Oldest"
        };
        let labels = |u: &str, b: &str| format!(" {}{}", field(u, user), field(b, band));
        let times = |median: &str, max: &str| {
            if show_median {
                format!("{median:>col$}{max:>col$}")
            } else {
                format!("{max:>col$}")
            }
        };
        lines.push(
            Line::from(format!(
                "{}{:>col$}{:>col$}{}",
                labels("User", "Band"),
                "Jobs",
                "GPUs",
                times("p50", last)
            ))
            .style(header),
        );
        for g in groups.iter().skip(page * rows).take(rows) {
            lines.push(Line::from(vec![
                Span::raw(labels(g.user.as_deref().unwrap_or(""), &g.band)),
                Span::raw(format!("{:>col$}{:>col$}", g.jobs, number(g.gpus))),
                Span::styled(times(&wait(g.median), &wait(g.oldest)), highlight),
            ]));
        }
    }
    if queue.jobs.is_empty() {
        lines.push(
            Line::from(if app.recent {
                " No starts in the last hour"
            } else {
                " No pending jobs · w recent starts"
            })
            .fg(t.color("inactive_fg")),
        );
    }
    lines
}

fn footer(app: &App, t: &Theme, w: usize, is_capacity: bool) -> Line<'static> {
    if is_capacity {
        let summary = app
            .overview()
            .slots()
            .map(|s| format!(" Free  {} / {} GPUs", s.free, s.total))
            .unwrap_or_else(|| " Free  —".into());
        let partial = if app.overview().capacity_incomplete
            || app.overview().capacity.iter().any(|c| c.slots.is_none())
        {
            " · partial"
        } else {
            ""
        };
        return Line::from(format!("{summary}{partial}"))
            .fg(t.color("hi_fg"))
            .bold();
    }
    let n = app
        .overview()
        .pending_jobs()
        .map(|x| x.to_string())
        .unwrap_or_else(|| "—".into());
    let handoff = if app.scope.is_none() {
        format!(
            "  Handoff {}",
            app.overview()
                .handoff
                .map(|x| x.to_string())
                .unwrap_or_else(|| "—".into())
        )
    } else {
        String::new()
    };
    let label = format!(" Pending {n} ");
    let avail = w.saturating_sub(label.len() + handoff.chars().count() + 1);
    let values = app
        .pending
        .iter()
        .skip(app.pending.len().saturating_sub(avail))
        .map(|sample| sample.get(&app.scope).copied());
    let max = values.clone().flatten().max().unwrap_or(1).max(1);
    let mut spans = vec![
        Span::raw(label),
        Span::raw(" ".repeat(avail.saturating_sub(app.pending.len()))),
    ];
    spans.extend(values.map(|v| spark(t, "process", v.map(|x| 100. * x as f64 / max as f64))));
    spans.push(Span::raw(handoff));
    Line::from(spans).fg(t.color("graph_text"))
}

// Reserve at least one graph row and the job header. On narrow terminals
// stack the summaries when possible, otherwise show each as one compact line.
pub(super) fn height(app: &App, area: Rect, room: u16, graphs: u16) -> u16 {
    let n = app.shows(Panel::Capacity) as u16 + app.shows(Panel::Queue) as u16;
    if n == 0 {
        return 0;
    }
    let panels = if area.width < PAIRED_WIDTH { n } else { 1 };
    let spare = room.saturating_sub(3 * graphs);
    let max_rows = (if app.shows(Panel::Capacity) {
        capacity_rows(app)
    } else {
        0
    })
    .max(if app.shows(Panel::Queue) {
        snapshot(app).map_or(0, |q| q.len(app.grouping))
    } else {
        0
    });
    let desired = if graphs == 0 && !app.shows(Panel::Jobs) {
        max_rows.max(4)
    } else {
        max_rows.clamp(4, 8)
    };
    let desired = u16::try_from(desired + 4).unwrap_or(u16::MAX);
    let available = spare.saturating_sub(if app.shows(Panel::Jobs) && spare >= 10 {
        2
    } else {
        0
    });
    if available < 5 * panels {
        n.min(spare)
    } else {
        desired.min(available / panels) * panels
    }
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &mut App, t: &Theme) {
    if area.height == 0 {
        app.summary_pages.resize(1);
        return;
    }
    let both = app.shows(Panel::Capacity) && app.shows(Panel::Queue);
    let compact = area.height < 5;
    let areas = if both {
        if area.width < PAIRED_WIDTH || compact {
            Layout::vertical([Constraint::Percentage(50); 2]).areas(area)
        } else {
            Layout::horizontal([Constraint::Percentage(50); 2]).areas(area)
        }
    } else {
        [area, area]
    };
    let rows = areas[0].height.saturating_sub(4).max(1) as usize;
    let pages = |n: usize| n.div_ceil(rows).max(1);
    let counts = [
        capacity_rows(app),
        snapshot(app).map_or(0, |q| q.len(app.grouping)),
    ];
    let enabled = [app.shows(Panel::Capacity), app.shows(Panel::Queue)];
    let count = counts
        .iter()
        .zip(enabled)
        .filter(|(_, show)| *show && !compact)
        .map(|(&n, _)| pages(n))
        .max()
        .unwrap_or(1);
    app.summary_pages.resize(count);
    for i in 0..2 {
        if !enabled[i] || areas[i].height == 0 {
            continue;
        }
        let cap = i == 0;
        let a = areas[i];
        let which = if cap { Panel::Capacity } else { Panel::Queue };
        let title = if cap {
            which.to_string()
        } else {
            let mode = if app.recent { "Starts · 1h" } else { "Queue" };
            let grouping = match app.grouping {
                Grouping::Band => "band",
                Grouping::UserBand if a.width >= 52 => "user × band",
                Grouping::UserBand => "user",
                Grouping::Job => "job",
            };
            format!("{} {mode} [w] · {grouping} [u]", which as u8)
        };
        if compact {
            let mut line = if !cap && app.recent {
                let n = snapshot(app)
                    .map(|q| q.jobs.len().to_string())
                    .unwrap_or_else(|| "—".into());
                Line::from(format!(" Starts · 1h  {n} [w]"))
            } else {
                footer(app, t, a.width.saturating_sub(4) as usize, cap)
            };
            line.spans
                .insert(0, Span::raw(format!(" {} ", which as u8)));
            f.render_widget(line, a);
            continue;
        }
        let page = app.summary_pages.index.min(pages(counts[i]) - 1);
        let fits =
            |extra: &str| title.chars().count() + extra.chars().count() + 4 <= a.width as usize;
        let suffix = if counts[i] > rows {
            let position = format!("{}/{}", page + 1, pages(counts[i]));
            let hint = format!(" · , . {position}");
            if fits(&hint) {
                hint
            } else {
                format!(" {position}")
            }
        } else if let Some(at) = app.overview().fetched {
            let age = format!(" · age {}s", at.elapsed().as_secs());
            if fits(&age) { age } else { String::new() }
        } else {
            String::new()
        };
        let block = panel(
            t,
            format!(" {title}{suffix} "),
            if cap { "mem_box" } else { "net_box" },
        );
        let inner = block.inner(a);
        f.render_widget(block, a);
        let w = inner.width as usize;
        let lines = if cap {
            capacity(app, t, w, rows, page)
        } else {
            queue(app, t, w, rows, page)
        };
        f.render_widget(Paragraph::new(lines), inner);
        f.render_widget(
            footer(app, t, w, cap),
            Rect::new(inner.x, inner.bottom() - 1, inner.width, 1),
        );
    }
}
