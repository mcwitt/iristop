use super::*;
use crate::resources::{Totals, Usage};

pub(super) enum Panels {
    SideBySide(u16),
    Stacked { memory: u16, network: u16 },
}

impl Panels {
    pub(super) fn new(app: &App, width: u16, room: u16, graphs: u16, links: bool) -> Self {
        let reserved = graphs * (if app.focus { 4 } else { 3 })
            + app.shows(Panel::Capacity) as u16
            + app.shows(Panel::Queue) as u16;
        let available = room.saturating_sub(reserved);
        if links {
            // Keep the GPU grid full width. The caller reserves at least
            // four rows for Network's borders and compact host rates.
            let memory = match (app.shows(Panel::Memory), available) {
                (true, 12..) => 6,
                (true, 7..) => 3,
                _ => 0,
            };
            let network = if available - memory >= 6 { 6 } else { 4 };
            return Self::Stacked { memory, network };
        }
        let beside = app.shows(Panel::Memory) && app.shows(Panel::Network) && width >= PAIRED_WIDTH;
        let rows = if beside {
            1
        } else {
            app.shows(Panel::Memory) as u16 + app.shows(Panel::Network) as u16
        };
        let height = if available >= 6 * rows {
            6 * rows
        } else {
            available.min(3 * rows)
        };
        if beside {
            Self::SideBySide(height)
        } else {
            let memory = match (app.shows(Panel::Memory), app.shows(Panel::Network)) {
                (false, _) => 0,
                (true, false) => height,
                (true, true) => height.div_ceil(2),
            };
            Self::Stacked {
                memory,
                network: height - memory,
            }
        }
    }

    pub(super) fn height(&self) -> u16 {
        match *self {
            Self::SideBySide(height) => height,
            Self::Stacked { memory, network } => memory + network,
        }
    }

    fn areas(&self, area: Rect) -> [Rect; 2] {
        match *self {
            Self::SideBySide(_) => Layout::horizontal([Constraint::Percentage(50); 2]).areas(area),
            Self::Stacked { memory, .. } => {
                Layout::vertical([Constraint::Length(memory), Constraint::Min(0)]).areas(area)
            }
        }
    }
}

fn bytes(n: f64) -> String {
    let mut v = n;
    for unit in ["B", "KiB", "MiB", "GiB", "TiB", "PiB"] {
        if v < 1024. || unit == "PiB" {
            return if v >= 10. || v.fract() < 0.05 {
                format!("{v:.0}{unit}")
            } else {
                format!("{v:.1}{unit}")
            };
        }
        v /= 1024.;
    }
    unreachable!()
}

fn memory_label(usage: Usage, wide: bool) -> String {
    let Some(pct) = usage.percent() else {
        return "—".into();
    };
    if wide {
        format!("{}/{} {pct:.0}%", bytes(usage.used), bytes(usage.total))
    } else {
        format!("{pct:.0}%")
    }
}

fn rate(v: Option<f64>) -> String {
    v.map(|v| format!("{}/s", bytes(v)))
        .unwrap_or_else(|| "—".into())
}

fn row(t: &Theme, width: usize, history: &[Totals], index: usize, network: bool) -> Line<'static> {
    let current = history.last().copied().unwrap_or_default();
    let (label, scale, value) = if network {
        (
            ["NIC ↓", "NIC ↑", "NVLink ↓", "NVLink ↑"][index],
            if index.is_multiple_of(2) {
                "download"
            } else {
                "upload"
            },
            rate(current.rates[index]),
        )
    } else {
        (
            ["Tasks", "RAM", "Disk", "HBM"][index],
            "used",
            memory_label(current.memory[index], width >= 36),
        )
    };
    let label_width = if network { 9 } else { 6 };
    let value_width = if network {
        10
    } else if width >= 36 {
        22
    } else {
        6
    };
    let w = width.saturating_sub(label_width + value_width + 4);
    let visible = &history[history.len().saturating_sub(w)..];
    let peak = if network {
        visible
            .iter()
            .filter_map(|h| h.rates[index])
            .fold(1., f64::max)
    } else {
        100.
    };
    let mut spans = vec![
        Span::raw(format!(" {label:<label_width$} ")),
        Span::raw(" ".repeat(w.saturating_sub(visible.len()))),
    ];
    spans.extend(visible.iter().map(|h| {
        let sample = if network {
            h.rates[index].map(|v| 100. * v / peak)
        } else {
            h.memory[index].percent()
        };
        spark(t, scale, sample).bg(t.color("meter_bg"))
    }));
    spans.push(Span::styled(
        format!(" {value:>value_width$}"),
        Style::new().fg(t.color("hi_fg")),
    ));
    Line::from(spans)
}

pub(super) fn draw(f: &mut Frame, area: Rect, app: &App, t: &Theme, panels: Panels, grid: Grid) {
    if area.height == 0 {
        return;
    }
    let key = app.current().filter(|_| app.focus).map(|j| j.key());
    let history: Vec<_> = app
        .history
        .iter()
        .map(|frame| {
            if app.focus && key.is_none() {
                Totals::default()
            } else {
                frame.get(key.as_ref(), app.scope.as_deref())
            }
        })
        .collect();
    let current = history.last().copied().unwrap_or_default();
    for (i, a) in panels.areas(area).into_iter().enumerate() {
        if a.height == 0 {
            continue;
        }
        let network = i == 1;
        let (title, color) = if network {
            (Panel::Network, "net_box")
        } else {
            (Panel::Memory, "mem_box")
        };
        let scope = if app.focus && app.current().is_none() {
            "no job selected"
        } else if network
            && app.focus
            && let Some(job) = app.current()
            && job.gpu_traces.is_empty()
        {
            if job.gpus == Some(0) {
                "job hosts · no GPUs"
            } else {
                "job hosts · per-GPU data unavailable"
            }
        } else if app.focus {
            "job hosts"
        } else if app.scope.is_some() {
            "cluster"
        } else {
            "fleet"
        };
        let block = panel(t, format!(" {title} · {scope} "), color);
        let with_grid = network && grid.capacity() > 0;
        let summary = if with_grid || a.height >= 6 {
            let inner = block.inner(a);
            f.render_widget(block, a);
            if with_grid {
                let [summary, links] = Layout::vertical([
                    Constraint::Min(0),
                    Constraint::Length(1 + grid.rows as u16),
                ])
                .areas(inner);
                nvlink(f, links, app, t, grid);
                summary
            } else {
                inner
            }
        } else {
            a
        };
        if summary.height < 4 {
            let mut lines = vec![];
            if !with_grid && summary.height >= 3 {
                lines.push(
                    Line::from(format!(" {title} · {scope}"))
                        .bold()
                        .fg(t.color(color)),
                );
            }
            if network {
                for (name, k) in [("NIC", 0), ("NVLink", 2)] {
                    lines.push(Line::from(format!(
                        " {name:<6} ↓{} ↑{}",
                        rate(current.rates[k]),
                        rate(current.rates[k + 1])
                    )));
                }
            } else {
                let m = current.memory.map(|v| memory_label(v, false));
                lines.push(Line::from(format!(" Tasks {}   RAM {}", m[0], m[1])));
                lines.push(Line::from(format!(" Disk  {}   HBM {}", m[2], m[3])));
            }
            f.render_widget(Paragraph::new(lines), summary);
            continue;
        }
        let w = summary.width as usize;
        let lines: Vec<_> = (0..4).map(|k| row(t, w, &history, k, network)).collect();
        f.render_widget(Paragraph::new(lines), summary);
    }
}

// Use a single peak over the visible time window on *all* pages. Two
// directions on different GPUs can then be compared at a glance.
fn nvlink(f: &mut Frame, area: Rect, app: &App, t: &Theme, grid: Grid) {
    let Some(job) = app.current() else { return };
    let devices = &job.gpu_traces;
    let width = area.width as usize / grid.cols;
    let samples = width.saturating_sub(31) / 2;
    let peak = devices
        .iter()
        .flat_map(|d| d.history.iter().rev().take(samples.max(1)))
        .flat_map(|value| value.link)
        .flatten()
        .reduce(f64::max);
    let page = graphs::page_label(app, devices.len() > grid.capacity());
    let label = if peak.is_none() {
        "rates unavailable".to_owned()
    } else {
        format!("peak {}", rate(peak))
    };
    let title = format!(" NVLink per GPU{page} · ↓ RX  ↑ TX · {label} · node.gpu ");
    let [heading, inner] =
        Layout::vertical([Constraint::Length(1), Constraint::Min(0)]).areas(area);
    f.render_widget(Line::from(title).fg(t.color("title")).bold(), heading);
    for (i, cell) in grid.cells(app, inner, devices.len()) {
        let trace = &devices[i];
        let mut spans = vec![Span::styled(
            format!(" {:>5}", trace.label),
            Style::new().fg(t.color("graph_text")),
        )];
        for (dir, (arrow, scale)) in [("↓", "download"), ("↑", "upload")].into_iter().enumerate()
        {
            spans.push(Span::styled(
                format!(" {arrow}"),
                Style::new().fg(t.gradient(scale, 75.)),
            ));
            spans.push(Span::raw(
                " ".repeat(samples.saturating_sub(trace.history.len())),
            ));
            spans.extend(
                trace
                    .history
                    .iter()
                    .skip(trace.history.len().saturating_sub(samples))
                    .map(|v| {
                        spark(
                            t,
                            scale,
                            v.link[dir].map(|n| 100. * n / peak.unwrap_or(1.).max(1.)),
                        )
                        .bg(t.color("meter_bg"))
                    }),
            );
            let value = rate(trace.value.link[dir]);
            let digits = if width < 31 { 9 } else { 10 };
            spans.push(Span::styled(
                format!("{value:>digits$}"),
                Style::new().fg(t.color("hi_fg")),
            ));
        }
        let mut line = Line::from(spans);
        if cell.right() < inner.right() {
            line.spans.push(Span::raw(
                " ".repeat((cell.width as usize).saturating_sub(line.width() + 1)),
            ));
            line.spans
                .push(Span::styled("│", Style::new().fg(t.color("div_line"))));
        }
        f.render_widget(line, cell);
    }
}
