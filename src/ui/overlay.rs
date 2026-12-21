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
    let movement = if !picker.typing && app.vim_keys {
        "j/k"
    } else {
        "↑/↓"
    };
    let switch = if picker.typing && app.vim_keys {
        "Tab j/k"
    } else if picker.typing {
        "Tab navigate"
    } else {
        "Tab search"
    };
    let extra = if !columns {
        "Ctrl-N/P move   Del clear"
    } else if picker.typing {
        "Space toggle   ←/→ width"
    } else if app.vim_keys {
        "Space toggle   h/l width   v Vim off"
    } else {
        "Space toggle   ←/→ width   v Vim on"
    };
    lines.push(
        Line::from(format!(" {movement} move   {switch}   {extra}")).fg(t.color("graph_text")),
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

pub(super) fn draw(f: &mut Frame, app: &mut App, t: &Theme) {
    let movement = if app.vim_keys { "j/k" } else { "↑/↓" };
    let mut lines = vec![];
    let (title, focus) = match app.mode {
        Mode::Picker(ref picker) => {
            app.overlay_rows = draw_picker(f, app, t, picker);
            return;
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
            (
                format!(" Details  ·  {movement} scroll  ·  Esc close "),
                index,
            )
        }
        Mode::Help(_) => {
            if app.vim_keys {
                lines.extend(
                    [
                        " j k         Down / up         g G First / last job",
                        " h l         Previous / next sort column     H Help",
                        "             In pickers, Tab enables j k and h l navigation",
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
                    " o or F2     Columns (Tab then v toggles Vim keys)",
                    " Enter       Job details",
                    " 1–8         Toggle panels",
                ]
                .into_iter()
                .map(Line::from),
            );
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
                    " w           Queue waits or recent starts",
                    " u           Group by band, user × band, or job by longest wait",
                    " , / .       Previous / next summary page",
                    " F           Focus tasks, GPUs and hosts, including per-GPU NVLink",
                    " [ ]         Previous / next cluster or focused graph page",
                    " ·           No sample         — Value unavailable",
                    " q           Quit              ? Help",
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
    if let Mode::Picker(picker) = &app.mode {
        return if picker.is_columns() {
            " Enter sort   Esc close   Space toggle   ←/→ resize   Ctrl-U clear   Tab switch mode "
                .into()
        } else {
            " Enter apply   Esc cancel   Ctrl-N/P move   Ctrl-U clear   Tab switch mode ".into()
        };
    }
    if matches!(app.mode, Mode::Filter { .. }) {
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
        sort,
        "o columns",
        "1–8 panels",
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
