use super::*;

pub(super) fn draw(f: &mut Frame, app: &mut App, t: &Theme) {
    let movement = if app.vim_keys { "j/k" } else { "↑/↓" };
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
                format!(" Cluster  ·  {movement} select  ·  Enter apply  ·  Esc cancel "),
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
                    " w           Queue waits or recent starts",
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
        "q quit",
        "/ filter",
        if app.graph_pages.count > 1 {
            "[ ] pages"
        } else {
            ""
        },
        if app.summary_pages.count > 1 {
            ", . summaries"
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
