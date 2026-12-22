use super::*;
use crate::picker::{Item, Picker};

fn draw_picker(f: &mut Frame, app: &App, t: &Theme, picker: &Picker) -> usize {
    let columns = picker.is_columns();
    let area = f.area();
    let w = area.width.min(80);
    let stats = w >= 52 && !columns && area.height >= 8;
    let headers = 1 + stats as u16;
    let h = area
        .height
        .min(picker.items.len().min(16) as u16 + headers + 3);
    let rect = Rect::new((area.width - w) / 2, (area.height - h) / 2, w, h);
    let rows = (h - headers - 3) as usize;
    let title = if columns { "Columns" } else { "Cluster" };
    let action = if columns { "Enter sort" } else { "Enter apply" };
    let mode = if picker.typing { "search" } else { "navigate" };
    let mut lines = vec![];
    let count = format!("{} / {}", picker.hits.len(), picker.items.len());
    let prompt = if picker.typing { "›" } else { "·" };
    let cursor = if picker.typing { "▎" } else { "" };
    let space = (w as usize).saturating_sub(9 + count.len());
    let start = picker.query.chars().count().saturating_sub(space);
    let query: String = picker.query.chars().skip(start).collect();
    lines.push(
        Line::from(format!(
            " {prompt} {query}{cursor:<1} {:>pad$} ",
            count,
            pad = (w as usize).saturating_sub(query.chars().count() + 8)
        ))
        .bold()
        .fg(t.color("hi_fg")),
    );
    let names = w.saturating_sub(if stats {
        32
    } else if columns {
        14
    } else {
        8
    });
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
    let first = picker
        .cursor
        .saturating_sub(rows / 2)
        .min(picker.hits.len().saturating_sub(rows));
    for (pos, hit) in picker.hits.iter().enumerate().skip(first).take(rows) {
        let item = &picker.items[hit.index];
        let selected = pos == picker.cursor;
        let mark = if selected { "›" } else { " " };
        let (prefix, suffix) = match item {
            Item::Cluster(scope) => {
                let active = if scope == &app.scope { "●" } else { " " };
                let stats = if stats {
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
                    format!(" {jobs:>8} {free:>14}")
                } else {
                    String::new()
                };
                (format!(" {mark} {active} "), stats)
            }
            Item::Column(c) => {
                let check = if app.columns.contains(c) { "×" } else { " " };
                (
                    format!(" {mark} [{check}] "),
                    format!(" {:>3}", app.width(*c)),
                )
            }
        };
        let name = clip(&item.label(), names);
        let mut spans = vec![Span::raw(prefix)];
        let mut positions = hit.positions.iter().copied().peekable();
        for (i, c) in name.chars().enumerate() {
            let mut style = Style::new();
            if positions.next_if_eq(&i).is_some() {
                style = style.bold().underlined();
                if !selected {
                    style = style.fg(t.color("hi_fg"));
                }
            }
            spans.push(Span::styled(c.to_string(), style));
        }
        spans.push(Span::raw(format!(
            "{}{suffix}",
            " ".repeat((names as usize).saturating_sub(name.chars().count()))
        )));
        let line = Line::from(spans);
        lines.push(if selected {
            line.bg(t.color("selected_bg"))
                .fg(t.color("selected_fg"))
                .bold()
        } else {
            line
        });
    }
    if picker.hits.is_empty() {
        lines.push(Line::from(" No matches").fg(t.color("inactive_fg")));
    }
    lines.resize(headers as usize + rows, Line::default());
    let keys = app.navigation();
    let switch = if picker.typing {
        format!("Tab {} navigate", app.preferred_navigation().vertical)
    } else {
        "Tab search".into()
    };
    let extra = if columns {
        let toggle = if picker.typing { "" } else { keys.toggle };
        format!("Space toggle   {} width   {toggle}", keys.horizontal)
    } else {
        "Ctrl-N/P move   Del clear".into()
    };
    lines.push(
        Line::from(format!(" {} move   {switch}   {extra}", keys.vertical))
            .fg(t.color("graph_text")),
    );
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .bg(t.color("main_bg"))
            .fg(t.color("main_fg"))
            .block(panel(
                t,
                format!(" {title} · {mode} · {action} · Esc close "),
                "proc_box",
            )),
        rect,
    );
    rows
}

// Clamp to the last full viewport, including after a resize or refresh.
// Offsets count characters, widths count terminal cells.
fn detail_window(value: &str, width: u16, offset: &mut usize) -> String {
    if *offset != 0 {
        let mut cells = 0;
        let suffix = value
            .chars()
            .rev()
            .take_while(|c| {
                cells += c.width().unwrap_or(0);
                cells <= width as usize
            })
            .count();
        *offset = (*offset).min(value.chars().count() - suffix);
    }
    let start = value
        .char_indices()
        .nth(*offset)
        .map_or(value.len(), |(byte, _)| byte);
    let marker = if *offset == 0 { ' ' } else { '‹' };
    format!("{marker}{}", clip(&value[start..], width))
}

pub(super) fn draw(f: &mut Frame, app: &mut App, t: &Theme) {
    let keys = app.navigation();
    let (movement, horizontal) = (keys.vertical, keys.horizontal);
    let mut lines = vec![];
    let (title, focus) = match app.mode {
        Mode::Picker(ref picker) => {
            app.overlay_rows = draw_picker(f, app, t, picker);
            return;
        }
        Mode::Detail(ref mut detail) => {
            let Some(&(row, _)) = app.rows.get(app.selected) else {
                return;
            };
            let job = &app.jobs[row];
            let width = f.area().width.saturating_sub(15);
            for (i, c) in ALL.iter().enumerate() {
                let value = c.detail(job);
                let selected = i == detail.index;
                let shown = if selected {
                    detail_window(&value, width, &mut detail.offset)
                } else {
                    format!(" {}", clip(&value, width))
                };
                let scope = if c.shared(job) { " (shared nodes)" } else { "" };
                let line = Line::from(format!(" {:<11}{shown}{scope}", c.key()));
                lines.push(if selected {
                    line.bg(t.color("selected_bg")).fg(t.color("selected_fg"))
                } else {
                    line
                });
            }
            let copy = app.notice.unwrap_or("y copy");
            (
                format!(
                    " Details  ·  {copy}  ·  {movement} field  ·  {horizontal} scroll  ·  Esc close "
                ),
                detail.index,
            )
        }
        Mode::Help(_) => {
            lines.push(Line::from(format!(
                " {movement:<11} Select a job      {} First / last    PgUp PgDn",
                keys.ends
            )));
            lines.push(Line::from(format!(
                " {horizontal:<11} Sort by previous / next enabled column"
            )));
            lines.push(Line::from(format!(" {} / ? / F1  Help", keys.help)));
            lines.extend(
                [
                    " + / -       Longer / shorter update interval",
                    " r           Reverse order     e Tree     Space Fold",
                    " f or /      Edit filter       Enter apply     Ctrl-G cancel",
                    "             ↑/↓ history   Ctrl-P/N previous/next   Down restores draft",
                    "             Arrows move   Ctrl-arrows word   Home/End   Del   Ctrl-U clear",
                    if app.vim_keys {
                        "             Esc normal  k/j recall  h/l b/w 0/$ x D  i/a insert  Esc cancel"
                    } else {
                        "             Esc cancels and restores the original filter and selection"
                    },
                    " Esc or Del  Clear the filter from the jobs list",
                    "             user:ada gpus>=4 cpu<80 elapsed>5m",
                    "             sm:? finds jobs without a reading",
                    "             !regex searches all fields   user:!^(ada|kai)$ matches either",
                    " c           Choose cluster for all panels",
                    " y           Copy the selected job's full ID",
                    " o or F2     Columns (Tab then v toggles Vim keys)",
                    " Tab         Switch between search and navigation in pickers",
                ]
                .into_iter()
                .map(Line::from),
            );
            lines.push(Line::from(format!(
                " Enter       Job details (y copy, {horizontal} scroll a value)"
            )));
            lines.push(Line::from(" 1–8         Toggle panels"));
            for group in Panel::ALL.chunks(4) {
                let labels = group
                    .iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join("    ");
                lines.push(Line::from(format!("             {labels}")));
            }
            lines.extend(
                [
                    " a           Toggle fleet totals for utilization and capacity",
                    " Free GPUs   Available without preemption / total advertised GPUs",
                    " w           Queue waits or recent starts",
                    " u           Group by band, user × band, or job by longest wait",
                    " , / .       Previous / next summary page",
                    " F           Focus tasks, GPUs and hosts, including per-GPU NVLink",
                    " [ ]         Previous / next cluster or focused graph page",
                    " ·           No sample         — Value unavailable",
                    " *           All GPUs on the job's nodes, including other jobs and idle GPUs",
                    " q           Quit",
                ]
                .into_iter()
                .map(Line::from),
            );
            (format!(" iristop  ·  {movement} scroll  ·  Esc close "), 0)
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
    let visible = h.saturating_sub(2) as usize;
    app.overlay_rows = visible.max(1);
    let scroll = if let Mode::Help(offset) = &mut app.mode {
        *offset = (*offset).min(lines.len().saturating_sub(visible));
        *offset
    } else {
        (focus + 1).saturating_sub(visible)
    };
    f.render_widget(Clear, rect);
    f.render_widget(
        Paragraph::new(lines)
            .scroll((scroll as u16, 0))
            .bg(t.color("main_bg"))
            .fg(t.color("main_fg"))
            .block(panel(t, title, "proc_box")),
        rect,
    );
}

// Keep the same key names and order when toggling focus. Omit whole
// hints at the right edge rather than clipping a key away from its action.
pub(super) fn key_hints(app: &App, width: u16) -> String {
    let keys = app.navigation();
    let (movement, horizontal) = (keys.vertical, keys.horizontal);
    if matches!(app.mode, Mode::Help(_)) {
        return format!(
            " {movement} scroll   {} first/last   PgUp/PgDn page   Esc close ",
            keys.ends
        );
    }
    if matches!(app.mode, Mode::Detail(_)) {
        return format!(
            " y copy   {horizontal} scroll   {movement} field   PgUp/PgDn page   Esc close "
        );
    }
    if let Mode::Picker(picker) = &app.mode {
        return if picker.is_columns() {
            format!(
                " Enter sort   Esc close   Space toggle   {horizontal} resize   Ctrl-U clear   Tab switch mode "
            )
        } else {
            format!(" Enter apply   Esc cancel   {movement} move   Ctrl-U clear   Tab switch mode ")
        };
    }
    if let Mode::Filter { input, error, .. } = &app.mode {
        if let Some(message) = error {
            return format!(" Invalid regex · {message}   Ctrl-G cancel ");
        }
        return if input.normal {
            fit(
                width,
                &[
                    "Enter apply",
                    "k/j history",
                    "Esc cancel",
                    "h/l move",
                    "b/w word",
                    "i/a insert",
                ],
            )
        } else if app.vim_keys {
            fit(
                width,
                &[
                    "Enter apply",
                    "↑/↓ history",
                    "Esc normal",
                    "Ctrl-G cancel",
                    "←/→ move",
                    "Ctrl-U clear",
                ],
            )
        } else {
            fit(
                width,
                &[
                    "Enter apply",
                    "↑/↓ history",
                    "Esc cancel",
                    "←/→ move",
                    "Ctrl-U clear",
                ],
            )
        };
    }
    let toggle = if app.focus { "F overview" } else { "F focus" };
    let hints: &[&str] = &[
        app.notice.unwrap_or(""),
        "c cluster",
        &format!("{movement} move"),
        toggle,
        &format!("{} help", keys.help),
        if app.graph_pages.count > 1 {
            "[ ] pages"
        } else {
            ""
        },
        if !app.can_aggregate() {
            ""
        } else if app.aggregate {
            if app.job_graphs {
                "a overview"
            } else {
                "a by cluster"
            }
        } else {
            "a fleet"
        },
        "q quit",
        "/ filter",
        if app.current().is_some() {
            "y copy ID"
        } else {
            ""
        },
        if app.summary_pages.count > 1 {
            ", . summaries"
        } else {
            ""
        },
        if app.shows(Panel::Queue) {
            "u group   w waits/starts"
        } else {
            ""
        },
        &format!("{horizontal} sort"),
        "o columns",
        "1–8 panels",
        "r reverse",
        "e tree",
        &format!("{} first/last", keys.ends),
    ];
    fit(width, hints)
}

fn fit(width: u16, hints: &[&str]) -> String {
    let mut line = String::new();
    for &hint in hints {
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
