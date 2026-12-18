use super::*;
use crate::overview::Band;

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

fn bands(app: &App) -> Option<&[Band]> {
    if app.recent {
        app.overview().recent.as_deref()
    } else {
        app.overview().pending.as_deref()
    }
}

fn capacity(app: &App, t: &Theme, w: usize, rows: usize, page: usize) -> Vec<Line<'static>> {
    let data = &app.overview().capacity;
    let w = w.saturating_sub(1);
    let name = data
        .iter()
        .map(|c| c.cluster.chars().count() + 1)
        .max()
        .unwrap_or(12)
        .clamp(12, 32)
        .min(w.saturating_sub(21));
    let free = (w / 8).clamp(5, 9).min(w.saturating_sub(name + 16));
    let bar = w.saturating_sub(name + free + 16);
    let mut lines = vec![
        Line::from(format!(
            " {:<name$}{:bar$}{:>5}{:>free$}{:>5}{:>5}",
            "Cluster", "", "Used", "Free", "SM", "HBM"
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
        let n = c
            .slots
            .map(|s| s.free.to_string())
            .unwrap_or_else(|| "—".into());
        spans.push(Span::raw(format!("{n:>free$}")));
        spans.push(pct(t, c.sm));
        spans.push(pct(t, c.hbm));
        lines.push(Line::from(spans));
    }
    lines
}

fn queue(app: &App, t: &Theme, w: usize, rows: usize, page: usize) -> Vec<Line<'static>> {
    let Some(items) = bands(app) else {
        return vec![Line::from(" Queue data unavailable").fg(t.color("inactive_fg"))];
    };
    let w = w.saturating_sub(1);
    let col = (w.saturating_sub(12) / 4).max(5);
    let name = w.saturating_sub(col * 4 + 1);
    let last = if app.recent || col < 6 {
        "Max"
    } else {
        "Oldest"
    };
    let mut lines = vec![
        Line::from(format!(
            " {:<name$}{:>col$}{:>col$}{:>col$}{last:>col$}",
            "Band", "Jobs", "GPUs", "p50"
        ))
        .fg(t.color("title"))
        .bold(),
    ];
    if items.is_empty() {
        lines.push(
            Line::from(if app.recent {
                " No starts in the last hour"
            } else {
                " No pending jobs · w recent starts"
            })
            .fg(t.color("inactive_fg")),
        );
    }
    for b in items.iter().skip(page * rows).take(rows) {
        let label = clip(&b.name, name as u16);
        let g = b.gpus.map(|v| v.to_string()).unwrap_or_else(|| "—".into());
        lines.push(Line::from(vec![
            Span::raw(format!(" {label:<name$}{:>col$}{g:>col$}", b.jobs)),
            Span::styled(
                format!("{:>col$}{:>col$}", wait(b.median), wait(b.oldest)),
                Style::new().fg(t.color("hi_fg")),
            ),
        ]));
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
    let n = app.capacity as u16 + app.queue as u16;
    if n == 0 {
        return 0;
    }
    let panels = if area.width < 78 { n } else { 1 };
    let spare = room.saturating_sub(3 * graphs);
    let max_rows = (if app.capacity {
        app.overview().capacity.len()
    } else {
        0
    })
    .max(if app.queue {
        bands(app).map_or(0, <[Band]>::len)
    } else {
        0
    });
    let desired = if graphs == 0 && !app.table {
        max_rows.max(4)
    } else {
        max_rows.clamp(4, 8)
    };
    let desired = u16::try_from(desired + 4).unwrap_or(u16::MAX);
    let available = spare.saturating_sub(if app.table && spare >= 10 { 2 } else { 0 });
    if available < 5 * panels {
        n.min(spare)
    } else {
        desired.min(available / panels) * panels
    }
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &mut App, t: &Theme) {
    app.overview_pages = 1;
    if area.height == 0 {
        return;
    }
    let both = app.capacity && app.queue;
    let compact = area.height < 5;
    let areas = if both {
        if area.width < 78 || compact {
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
        app.overview().capacity.len(),
        bands(app).map_or(0, <[Band]>::len),
    ];
    let enabled = [app.capacity, app.queue];
    if !compact {
        for i in 0..2 {
            if enabled[i] {
                app.overview_pages = app.overview_pages.max(pages(counts[i]));
            }
        }
    }
    app.overview_page = app.overview_page.min(app.overview_pages - 1);
    for i in 0..2 {
        if !enabled[i] || areas[i].height == 0 {
            continue;
        }
        let cap = i == 0;
        let a = areas[i];
        let title = if cap {
            "7 Capacity"
        } else if app.recent {
            "8 Starts · 1h [w]"
        } else {
            "8 Queue [w]"
        };
        if compact {
            let mut line = if !cap && app.recent {
                let n = bands(app)
                    .map(|rows| rows.iter().map(|b| b.jobs).sum::<usize>().to_string())
                    .unwrap_or_else(|| "—".into());
                Line::from(format!(" Starts · 1h  {n} [w]"))
            } else {
                footer(app, t, a.width.saturating_sub(4) as usize, cap)
            };
            line.spans
                .insert(0, Span::raw(if cap { " 7 " } else { " 8 " }));
            f.render_widget(line, a);
            continue;
        }
        let page = app.overview_page.min(pages(counts[i]) - 1);
        let suffix = if counts[i] > rows {
            format!(" · , . {}/{}", page + 1, pages(counts[i]))
        } else if let Some(at) = app.overview().fetched {
            format!(" · age {}s", at.elapsed().as_secs())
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
