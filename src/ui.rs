mod graphs;
mod overlay;
mod overview;
mod resources;
use crate::{
    app::{App, Mode},
    columns::{ALL, Column, percent},
    panel::Panel,
    theme::Theme,
};
use graphs::Grid;
use ratatui::{
    Frame,
    layout::{Constraint, Layout, Rect},
    style::{Style, Stylize},
    text::{Line, Span},
    widgets::{Block, BorderType, Cell, Clear, Paragraph, Row, Table},
};
use unicode_width::UnicodeWidthChar;

const PAIRED_WIDTH: u16 = 78;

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

fn table(f: &mut Frame, area: Rect, app: &mut App, t: &Theme) -> bool {
    let arrow = if app.descending { "↓" } else { "↑" };
    let cols = visible(app, area.width.saturating_sub(2));
    let hidden = app.columns.len() - cols.len();
    let title = format!(
        " {}  {}/{}  ·  {} {}  {}{} ",
        Panel::Jobs,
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
    app.job_rows = inner.height.saturating_sub(1).max(1) as usize;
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
        return false;
    }
    let header = Row::new(cols.iter().map(|&(c, _)| {
        Cell::from(c.title()).fg(t.color(if c == app.sort { "hi_fg" } else { "title" }))
    }))
    .bold();
    let start = (app.selected + 1).saturating_sub(app.job_rows);
    let mut starred = false;
    let rows = app
        .rows
        .iter()
        .enumerate()
        .skip(start)
        .take(inner.height.saturating_sub(1) as usize)
        .map(|(i, &(idx, depth))| {
            let j = &app.jobs[idx];
            let sel = i == app.selected;
            let row = Row::new(cols.iter().map(|&(col, w)| {
                let (mut s, marked) = col.cell(j, w as usize);
                starred |= marked;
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
                    if let Some(v) = col.utilization(j) {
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
    starred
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
    let graphs @ [cpu, sm, hbm] = Panel::GRAPHS.map(|p| app.shows(p));
    let grouped = app.cluster_graphs()
        && app.scope.is_none()
        && (app.shows(Panel::Memory) || app.shows(Panel::Network));
    let resources = [Panel::Memory, Panel::Network].map(|p| grouped && app.shows(p));
    let extra = resources.iter().filter(|&&v| v).count() as u16;
    let count = graphs.iter().filter(|&&v| v).count() as u16 + extra;
    let room = area
        .height
        .saturating_sub(if app.shows(Panel::Jobs) { 7 } else { 3 });
    let links = app.focus
        && app.shows(Panel::Network)
        && app.current().is_some_and(|j| !j.gpu_traces.is_empty())
        && room >= 3 * count + 6;
    let link_min = 2 * links as u16;
    // Pay for one column header per grouped panel, then size and page
    // all cluster histories together. Compact panels omit the bottom border.
    let headers = if room
        >= 3 * count + extra + app.shows(Panel::Capacity) as u16 + app.shows(Panel::Queue) as u16
    {
        extra
    } else {
        0
    };
    let panels = if grouped {
        None
    } else {
        Some(resources::Panels::new(
            app,
            area.width,
            room - link_min,
            count,
            links,
        ))
    };
    let host_height = panels.as_ref().map_or(0, resources::Panels::height);
    let room = room.saturating_sub(host_height + headers);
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
    let steps = if app.focus || app.fleet() {
        1
    } else if app.cluster_graphs() {
        // Leave space for a few job rows where possible.
        let reserve = if app.shows(Panel::Jobs) && room >= count * 4 + 2 {
            2
        } else {
            0
        };
        let available = room.saturating_sub(reserve) / count.max(1);
        clusters.clamp(1, available.saturating_sub(2).max(1) as usize) as u16
    } else {
        app.rows.len().clamp(
            1,
            if app.shows(Panel::Jobs) {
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
        graphs::grids(app, area.width - 2, room, [cpu, sm, hbm, links])
    } else {
        [Grid::default(); 4]
    };
    let pages = if height > 2 && app.cluster_graphs() {
        clusters.div_ceil(usize::from(height - 2))
    } else if let Some(job) = app.current() {
        grid.iter()
            .enumerate()
            .filter(|(_, g)| g.capacity() > 0)
            .map(|(i, g)| graphs::trace_count(job, i).div_ceil(g.capacity()))
            .max()
            .unwrap_or(1)
    } else {
        1
    };
    app.graph_pages.resize(pages);
    let [top, cpu, sm, hbm, hosts, summaries, body, filter, help] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Length(height * graphs[0] as u16 + grid[0].rows as u16),
        Constraint::Length(height * graphs[1] as u16 + grid[1].rows as u16),
        Constraint::Length(height * graphs[2] as u16 + grid[2].rows as u16),
        Constraint::Length(
            host_height + headers + height * extra + links as u16 + grid[3].rows as u16,
        ),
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
    let mut starred = graphs::draw(f, [cpu, sm, hbm], app, t, grid);
    if let Some(panels) = panels {
        resources::draw(f, hosts, app, t, panels, grid[3]);
    } else if height > 2 {
        resources::draw_clusters(f, hosts, app, t, resources, height - 2);
    }
    overview::draw(f, summaries, app, t);
    if app.shows(Panel::Jobs) {
        starred |= table(f, body, app, t);
    } else if app.panels.is_empty() {
        f.render_widget(Paragraph::new(" Press 1–8 to show a panel"), body);
    }
    if let Mode::Filter { input, .. } = &app.mode {
        let prompt = if input.normal {
            " / [N] "
        } else if app.vim_keys {
            " / [I] "
        } else {
            " / "
        };
        let [prefix, field] =
            Layout::horizontal([Constraint::Length(prompt.len() as u16), Constraint::Min(0)])
                .areas(filter);
        f.render_widget(Line::from(prompt).fg(t.color("hi_fg")), prefix);
        // Leave room for the cursor on a double-width character.
        let scroll = input
            .line
            .visual_scroll(field.width.saturating_sub(2) as usize);
        let x = input.line.visual_cursor().saturating_sub(scroll);
        f.render_widget(
            Paragraph::new(input.line.value())
                .fg(t.color("hi_fg"))
                .scroll((0, scroll as u16)),
            field,
        );
        f.set_cursor_position((field.x + x as u16, field.y));
    } else {
        let hint =
            if app.focus && count == 0 && !app.shows(Panel::Memory) && !app.shows(Panel::Network) {
                "Focus · 1–3, 5 or 6 for job metrics  "
            } else {
                ""
            };
        let info = format!(
            " {hint}{}  {}",
            if app.filter.text().is_empty() {
                "".into()
            } else {
                format!("[{}]", app.filter.text())
            },
            app.current()
                .map(|j| format!("{}  ·  {}  ·  {}", j.id, j.cluster, j.state))
                .unwrap_or_default()
        );
        f.render_widget(Line::from(info).fg(t.color("hi_fg")), filter);
    }
    let help = if starred {
        let legend = "  * = shared ";
        let [hints, right] =
            Layout::horizontal([Constraint::Min(0), Constraint::Length(legend.len() as u16)])
                .areas(help);
        f.render_widget(Line::from(legend).fg(t.color("hi_fg")), right);
        hints
    } else {
        help
    };
    f.render_widget(
        Line::from(overlay::key_hints(app, help.width)).fg(t.color("graph_text")),
        help,
    );
    overlay::draw(f, app, t)
}
