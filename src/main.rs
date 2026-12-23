mod app;
mod clipboard;
mod columns;
mod config;
mod data;
mod history;
mod keys;
mod live;
mod overview;
mod panel;
mod picker;
mod resources;
mod search;
mod theme;
mod trace;
mod ui;

use anyhow::{Context, Result};
use app::{Action, App};
use clap::Parser;
use crossterm::event::{self, Event, KeyEventKind};
use ratatui::{Terminal, backend::TestBackend};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};
use theme::Theme;

/// Monitor Iris jobs from the terminal.
#[derive(Parser)]
#[command(version)]
struct Args {
    /// Read this TOML file instead of the system and user config files.
    #[arg(long, value_name = "PATH")]
    config: Option<PathBuf>,
    /// Print the resolved TOML settings and exit without contacting Iris.
    #[arg(long)]
    print_config: bool,
    /// Use offline example jobs with simulated history.
    #[arg(long)]
    demo: bool,
    /// Start with per-task CPU and per-GPU graphs for the selected job.
    #[arg(long)]
    focus: bool,
    /// Print a single text frame and exit.
    #[arg(long)]
    snapshot: bool,
    /// Limit the display to a cluster such as demo-amber.
    #[arg(long)]
    cluster: Option<String>,
    /// Minimum seconds between live updates.
    #[arg(long, value_parser = clap::value_parser!(u64).range(10..=3600))]
    refresh: Option<u64>,
    /// Initial filter, e.g. 'user:!^(ada|kai)$ gpus>=4'.
    #[arg(short, long)]
    filter: Option<String>,
    /// Enable or disable Vim navigation, overriding vim_keys.
    #[arg(long, action = clap::ArgAction::Set, num_args = 0..=1, default_missing_value = "true")]
    vim_keys: Option<bool>,
    /// Comma-separated column keys, in display order.
    #[arg(long, value_delimiter = ',')]
    columns: Vec<columns::Column>,
    /// Override a column width in cells, e.g. --width user=24. Repeatable.
    #[arg(long, value_name="COLUMN=CELLS", value_parser=parse_width)]
    width: Vec<(columns::Column, u16)>,
    /// btop theme file, overriding XDG and system defaults.
    #[arg(long)]
    theme: Option<PathBuf>,
}

fn parse_width(arg: &str) -> Result<(columns::Column, u16)> {
    let (key, value) = arg.split_once('=').context("expected COLUMN=CELLS")?;
    let col = key.parse::<columns::Column>().map_err(anyhow::Error::msg)?;
    let width = value.parse::<u16>().context("expected an integer width")?;
    col.validate_width(width)?;
    Ok((col, width))
}

fn snapshot(app: &mut App, theme: &Theme, w: u16, h: u16) -> Result<String> {
    let mut terminal = Terminal::new(TestBackend::new(w, h))?;
    terminal.draw(|f| ui::draw(f, app, theme))?;
    let mut output = String::new();
    for row in terminal.backend().buffer().content.chunks(w as usize) {
        let line = row.iter().map(|c| c.symbol()).collect::<String>();
        output.push_str(line.trim_end());
        output.push('\n');
    }
    Ok(output)
}

fn demo_tick(app: &mut App, jobs: &[data::Job], tick: i64) {
    let mut jobs = jobs.to_vec();
    for job in &mut jobs {
        trace::simulate(job, tick);
        job.elapsed = job.elapsed.map(|s| s.saturating_add_signed(tick));
    }
    app.update(data::Update {
        views: overview::demo(tick),
        resources: resources::demo(&jobs, tick),
        jobs,
    });
}

fn main() -> Result<()> {
    let args = Args::parse();
    let settings = config::Settings::load(&args)?;
    let mut app = settings.app()?;
    if args.print_config {
        print!("{}", toml::to_string_pretty(&settings)?);
        return Ok(());
    }
    let theme = settings.theme()?;
    let mut demo = vec![];
    let mut updates = None;
    if args.demo {
        demo = data::demo()?;
        app.demo = true;
        app.update_ms = 1000;
        app.status = "DEMO  ·  simulated history".into();
        for tick in -180..=0 {
            demo_tick(&mut app, &demo, tick)
        }
    } else if args.snapshot {
        let frame = live::snapshot(&settings.hub()?)?;
        app.status = "LIVE".into();
        app.update(frame);
    } else {
        updates = Some(live::start(
            settings.hub()?,
            Duration::from_millis(app.update_ms),
        ));
    }
    if args.snapshot {
        let height = if app.focus { 68 } else { 38 };
        print!("{}", snapshot(&mut app, &theme, 136, height)?);
        return Ok(());
    }
    if settings.search_history {
        app.search_history = history::History::load(args.demo);
    }
    let start = Instant::now();
    let mut last_demo = start;
    let mut last_success = None;
    let mut term = ratatui::init();
    let result = (|| -> Result<()> {
        loop {
            let tick = start.elapsed().as_secs() as i64;
            if let Some(poller) = &updates {
                match poller.frames.try_recv() {
                    Err(std::sync::mpsc::TryRecvError::Disconnected) => {
                        app.status = "STALE  ·  polling thread stopped  ·  restart iristop".into();
                    }
                    Err(std::sync::mpsc::TryRecvError::Empty) => {}
                    Ok(update) => match update {
                        Ok(frame) => {
                            last_success = Some(tick);
                            app.status = "LIVE".into();
                            app.update(frame);
                        }
                        Err(e) => {
                            let age = last_success
                                .map(|t| format!("last success {}s before error", tick - t))
                                .unwrap_or_else(|| "no data".into());
                            app.status = format!("STALE  ·  {e:#}  ·  {age}  ·  retrying");
                        }
                    },
                }
            } else if last_demo.elapsed() >= Duration::from_millis(app.update_ms) {
                demo_tick(&mut app, &demo, tick);
                last_demo = Instant::now();
            }
            term.draw(|f| ui::draw(f, &mut app, &theme))?;
            if event::poll(Duration::from_millis(200))?
                && let Event::Key(key) = event::read()?
                && key.kind != KeyEventKind::Release
            {
                let before = app.update_ms;
                match app.input(key) {
                    Action::Quit => break,
                    Action::Continue => {}
                    Action::Copy(value) => {
                        app.notice = Some(settings.clipboard.copy(&value));
                    }
                }
                if before != app.update_ms
                    && let Some(poller) = &updates
                {
                    let _ = poller.intervals.send(Duration::from_millis(app.update_ms));
                }
            }
        }
        Ok(())
    })();
    ratatui::restore();
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use columns::Column;
    use config::btop_vim_keys;
    use crossterm::event::{KeyCode::*, KeyEvent, KeyModifiers};
    fn app() -> App {
        let mut app = config::Settings::default().app().unwrap();
        demo_tick(&mut app, &data::demo().unwrap(), 0);
        app
    }
    fn press(app: &mut App, code: event::KeyCode) {
        assert_eq!(
            app.input(KeyEvent::new(code, KeyModifiers::NONE)),
            Action::Continue
        )
    }
    #[test]
    fn interval_keys_follow_steps_and_leave_filter_text_alone() {
        let mut app = app();
        let old_history = app.history.clone();
        app.update_ms = 12_500;
        press(&mut app, Char('+'));
        assert_eq!(app.update_ms, 15_000);
        press(&mut app, Char('='));
        assert_eq!(app.update_ms, 30_000);
        assert!(
            snapshot(&mut app, &Theme::default(), 80, 24)
                .unwrap()
                .contains("− 30s +")
        );
        for _ in 0..15 {
            press(&mut app, Char('-'));
        }
        assert_eq!(app.update_ms, 10_000);
        app.demo = true;
        for _ in 0..5 {
            press(&mut app, Char('-'));
        }
        assert_eq!(app.update_ms, 1_000);
        for _ in 0..20 {
            press(&mut app, Char('+'));
        }
        assert_eq!(app.update_ms, 3_600_000);
        assert_eq!(app.history, old_history);
        press(&mut app, Char('/'));
        for c in "name=sample-+".chars() {
            press(&mut app, Char(c));
        }
        assert_eq!(app.filter.text(), "name=sample-+");
        assert_eq!(app.update_ms, 3_600_000);
    }

    #[test]
    fn vim_preference_and_cli_override() {
        assert_eq!(btop_vim_keys("# vim_keys = true\nother = True"), None);
        assert_eq!(btop_vim_keys("vim_keys = True # navigation"), Some(true));
        assert_eq!(btop_vim_keys("vim_keys=false"), Some(false));
        for (args, expected) in [
            (vec!["iristop"], None),
            (vec!["iristop", "--vim-keys", "--demo"], Some(true)),
            (vec!["iristop", "--vim-keys=false"], Some(false)),
        ] {
            assert_eq!(Args::try_parse_from(args).unwrap().vim_keys, expected);
        }
    }

    #[test]
    fn vim_navigation_matches_arrow_keys_and_preserves_filter_input() {
        let mut arrows = app();
        let mut app = app();
        for (letter, key) in [
            ('j', Down),
            ('k', Up),
            ('G', End),
            ('g', Home),
            ('h', Left),
            ('l', Right),
            ('H', F(1)),
        ] {
            press(&mut app, Char(letter));
            press(&mut arrows, key);
            assert_eq!(app.selected, arrows.selected);
            assert_eq!(app.sort, arrows.sort);
            assert_eq!(
                std::mem::discriminant(&app.mode),
                std::mem::discriminant(&arrows.mode)
            );
        }
        press(&mut app, Esc);
        press(&mut app, Char('/'));
        for c in "hjklgGH/v".chars() {
            press(&mut app, Char(c));
        }
        assert_eq!(app.filter.text(), "hjklgGH/v");
        press(&mut app, Esc);
        press(&mut app, Esc);
        assert!(app.filter.text().is_empty());
        press(&mut app, Char('/'));
        for c in "user:kai".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        assert!(matches!(app.mode, app::Mode::List));
        assert_eq!(app.rows.len(), 2);
    }

    #[test]
    fn editing_a_query_moves_by_character_and_word_and_scrolls() {
        let mut app = app();
        app.vim_keys = false;
        for c in "/user:kxi".chars() {
            press(&mut app, Char(c));
        }
        for key in [Left, Left, Delete, Char('a')] {
            press(&mut app, key);
        }
        assert_eq!(app.filter.text(), "user:kai");
        assert_eq!(app.rows.len(), 2);
        app.input(KeyEvent::new(Left, KeyModifiers::CONTROL));
        app.input(KeyEvent::new(Char('k'), KeyModifiers::CONTROL));
        assert_eq!(app.filter.text(), "user:");
        app.input(KeyEvent::new(Char('u'), KeyModifiers::CONTROL));
        for c in "界".repeat(20).chars().chain("ab".chars()) {
            press(&mut app, Char(c));
        }
        let mut term = Terminal::new(TestBackend::new(30, 12)).unwrap();
        for (key, expected) in [(Left, 'b'), (Home, '界'), (End, ' ')] {
            press(&mut app, key);
            term.draw(|f| ui::draw(f, &mut app, &Theme::default()))
                .unwrap();
            let pos = term.get_cursor_position().unwrap();
            assert_eq!(pos.y, 10);
            assert_eq!(term.backend().buffer()[pos].symbol(), expected.to_string());
        }
        press(&mut app, Esc);
        assert!(app.filter.text().is_empty());
    }

    #[test]
    fn vim_filter_edits_are_local_and_navigation_does_not_reset_selection() {
        let mut app = app();
        press(&mut app, Down);
        let selected = app.selected;
        press(&mut app, Char('/'));
        app.input(KeyEvent::new(Char('k'), KeyModifiers::CONTROL));
        assert_eq!(app.selected, selected);
        for key in [Esc, Char('D'), Char('h'), Char('l'), Char('a')] {
            press(&mut app, key);
        }
        assert_eq!(app.selected, selected);
        for c in "name:evalx".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Esc);
        for c in "x0wCtrain".chars() {
            press(&mut app, Char(c));
        }
        assert_eq!(app.filter.text(), "name:train");
        press(&mut app, Esc);
        for c in "$hxiX".chars() {
            press(&mut app, Char(c));
        }
        assert_eq!(app.filter.text(), "name:traXn");
        app.input(KeyEvent::new(Char('g'), KeyModifiers::CONTROL));
        assert!(matches!(app.mode, app::Mode::List));
        assert!(app.filter.text().is_empty());
        assert_eq!(app.selected, selected);
    }

    #[test]
    fn history_previews_restore_the_draft_and_only_enter_records_queries() {
        let mut app = app();
        for value in ["user:kai", "sm>80"] {
            press(&mut app, Delete);
            for c in format!("/{value}").chars() {
                press(&mut app, Char(c));
            }
            press(&mut app, Enter);
        }
        press(&mut app, Char('f'));
        press(&mut app, Up);
        assert_eq!(app.filter.text(), "user:kai");
        assert_eq!(app.rows.len(), 2);
        press(&mut app, Up);
        assert_eq!(app.filter.text(), "user:kai");
        press(&mut app, Down);
        assert_eq!(app.filter.text(), "sm>80");
        press(&mut app, Esc);
        press(&mut app, Char('k'));
        assert_eq!(app.filter.text(), "user:kai");
        press(&mut app, Char('j'));
        assert_eq!(app.filter.text(), "sm>80");
        press(&mut app, Char('k'));
        press(&mut app, Esc);
        assert_eq!(app.filter.text(), "sm>80");
        assert_eq!(app.search_history.get(0), Some("sm>80"));

        app.vim_keys = false;
        press(&mut app, Delete);
        for c in "/jk".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Left);
        app.input(KeyEvent::new(Char('p'), KeyModifiers::CONTROL));
        assert_eq!(app.filter.text(), "sm>80");
        press(&mut app, Backspace);
        app.input(KeyEvent::new(Char('n'), KeyModifiers::CONTROL));
        press(&mut app, Char('!'));
        assert!(
            matches!(&app.mode, app::Mode::Filter { input, .. } if input.line.value() == "j!k")
        );
        press(&mut app, Esc);
        for c in "/![".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        press(&mut app, Up);
        press(&mut app, Down);
        assert!(matches!(
            &app.mode,
            app::Mode::Filter { error: Some(_), .. }
        ));
        press(&mut app, Esc);
        press(&mut app, Char('/'));
        press(&mut app, Enter);
        assert_eq!(app.search_history.get(0), Some("sm>80"));
        assert_eq!(app.search_history.get(1), Some("user:kai"));
        assert_eq!(app.search_history.get(2), None);
    }

    #[test]
    fn regex_edits_keep_valid_results_until_fixed_or_cancelled() {
        let mut app = app();
        let theme = Theme::default();
        for c in "/user:!^(ada-lovelace|kai_w)$".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        assert_eq!(app.rows.len(), 4);
        press(&mut app, Down);
        let original = app.current().unwrap().key();
        press(&mut app, Char('f'));
        for c in " gpus>=4".chars() {
            press(&mut app, Char(c));
        }
        let valid = app.rows.clone();
        assert!(!valid.is_empty() && valid.len() < 4);
        for c in " ![".chars() {
            press(&mut app, Char(c));
        }
        for key in [Enter, Down] {
            press(&mut app, key);
            assert!(matches!(app.mode, app::Mode::Filter { error: Some(_), .. }));
        }
        demo_tick(&mut app, &data::demo().unwrap(), 1);
        assert_eq!(app.rows, valid);
        assert!(
            snapshot(&mut app, &theme, 96, 24)
                .unwrap()
                .contains("Invalid regex")
        );
        press(&mut app, Backspace);
        assert!(
            !snapshot(&mut app, &theme, 96, 24)
                .unwrap()
                .contains("Invalid regex")
        );
        press(&mut app, Char('['));
        press(&mut app, Esc);
        press(&mut app, Esc);
        assert_eq!(app.current().unwrap().key(), original);
        assert_eq!(app.rows.len(), 4);
        press(&mut app, Delete);
        assert_eq!(app.rows.len(), app.jobs.len());
    }

    #[test]
    fn startup_regexes_validate_before_polling() {
        let cfg: config::Settings =
            toml::from_str("proc_filter='user:!^(beatrice|kai_w)$'").unwrap();
        let mut app = cfg.app().unwrap();
        demo_tick(&mut app, &data::demo().unwrap(), 0);
        assert_eq!(app.rows.len(), 3);
        let bad: config::Settings = toml::from_str("proc_filter='user:!['").unwrap();
        assert!(bad.app().is_err());
    }

    #[test]
    fn vim_column_picker_and_toggle() {
        let mut app = app();
        press(&mut app, Char('o'));
        press(&mut app, Tab);
        press(&mut app, Char('j'));
        press(&mut app, Char('l'));
        assert_eq!(app.width(Column::User), 17);
        press(&mut app, Char('h'));
        assert_eq!(app.width(Column::User), 16);
        press(&mut app, Char('v'));
        press(&mut app, Esc);
        press(&mut app, Char('j'));
        assert_eq!(app.selected, 0);
        press(&mut app, Down);
        assert_eq!(app.selected, 1);
        press(&mut app, Char('h'));
        assert!(matches!(app.mode, app::Mode::Help(0)));
    }
    #[test]
    fn hidden_panels_and_focus_have_a_way_back() {
        let mut app = app();
        let theme = Theme::default();
        for c in "12356".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Char('F'));
        let view = snapshot(&mut app, &theme, 120, 24).unwrap();
        assert!(view.contains("for job metrics") && view.contains("pretrain"));
        for c in "478".chars() {
            press(&mut app, Char(c));
        }
        assert!(
            snapshot(&mut app, &theme, 80, 24)
                .unwrap()
                .contains("1–8 to show")
        );
        for c in '1'..='8' {
            press(&mut app, Char(c));
            let view = snapshot(&mut app, &theme, 120, 36).unwrap();
            assert_eq!(view.matches('╭').count(), 1);
            assert!(view.contains(&format!("╭ {c} ")));
            press(&mut app, Char(c));
        }
    }

    #[test]
    fn fuzzy_pickers_keep_input_literal_and_apply_the_matched_item() {
        let mut app = app();
        let theme = Theme::default();
        for c in "cJd".chars() {
            press(&mut app, Char(c));
        }
        let view = snapshot(&mut app, &theme, 90, 18).unwrap();
        assert!(view.contains("Jd▎") && view.contains("›   demo-jade"));
        demo_tick(&mut app, &data::demo().unwrap(), 1);
        press(&mut app, Enter);
        assert_eq!(app.scope.as_deref(), Some("demo-jade"));
        for c in "czzz".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        assert!(
            snapshot(&mut app, &theme, 30, 6)
                .unwrap()
                .contains("No matches")
        );
        assert_eq!(app.scope.as_deref(), Some("demo-jade"));
        press(&mut app, Delete);
        press(&mut app, Enter);
        assert_eq!(app.scope, None);

        for c in "ohBm".chars() {
            press(&mut app, Char(c));
        }
        let before = app.width(Column::Hbm);
        press(&mut app, Right);
        assert_eq!(app.width(Column::Hbm), before + 1);
        press(&mut app, Char(' '));
        assert!(!app.columns.contains(&Column::Hbm));
        press(&mut app, Enter);
        assert_eq!(app.sort, Column::Hbm);
        assert!(app.columns.contains(&Column::Hbm));

        for c in "ogpus".chars() {
            press(&mut app, Char(c));
        }
        assert!(app.vim_keys);
        press(&mut app, Enter);
        assert_eq!(app.sort, Column::Gpus);
        press(&mut app, Char('c'));
        assert_eq!(
            app.input(KeyEvent::new(Char('n'), KeyModifiers::CONTROL)),
            Action::Continue
        );
        press(&mut app, Enter);
        assert_eq!(app.scope.as_deref(), Some("demo-amber"));
    }

    #[test]
    fn fleet_preference_survives_focus_and_a_single_cluster() {
        let cfg: config::Settings = toml::from_str("overview_mode='fleet'").unwrap();
        let mut app = cfg.app().unwrap();
        let theme = Theme::default();
        let jobs = data::demo().unwrap();
        demo_tick(&mut app, &jobs, 1);
        let render = |app: &mut App| snapshot(app, &theme, 164, 69).unwrap();
        let fleet = render(&mut app);
        assert!(fleet.contains("1 CPU  ·  fleet") && fleet.contains("6 HBM  ·  fleet"));
        press(&mut app, Char('F'));
        press(&mut app, Char('a'));
        assert!(render(&mut app).contains("5 SM  ·  selected"));
        press(&mut app, Char('F'));
        assert_eq!(render(&mut app), fleet);
        for c in "cblue".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        press(&mut app, Char('a'));
        let scoped = render(&mut app);
        assert!(scoped.contains("│  demo-blue") && !scoped.contains("│  Fleet"));
        press(&mut app, Char('c'));
        press(&mut app, Home);
        press(&mut app, Enter);
        assert!(render(&mut app).contains("│  Fleet"));
        assert!(app.aggregate);

        for c in "12356".chars() {
            press(&mut app, Char(c));
        }
        let cap = render(&mut app);
        assert!(cap.contains("│ Fleet"));
        press(&mut app, Char('a'));
        let clusters = render(&mut app);
        assert!(clusters.contains("│ demo-amber"));
        let queue = |screen: &str| {
            screen
                .lines()
                .skip_while(|l| !l.contains("8 Queue"))
                .take(8)
                .map(|l| l.chars().skip(82).collect::<String>())
                .collect::<Vec<_>>()
        };
        assert_eq!(queue(&cap), queue(&clusters));
    }

    #[test]
    fn cancel_filter_restores_selection_even_after_refresh() {
        let mut app = app();
        press(&mut app, Down);
        let selected = app.current().unwrap().key();
        for c in "/gpus>9999".chars() {
            press(&mut app, Char(c));
        }
        assert!(app.rows.is_empty());
        demo_tick(&mut app, &data::demo().unwrap(), 1);
        press(&mut app, Esc);
        press(&mut app, Esc);
        assert_eq!(app.current().unwrap().key(), selected);
    }

    #[test]
    fn popups_share_navigation_and_help_scrolls_on_short_screens() {
        let mut app = app();
        let theme = Theme::default();
        for (vim, keys) in [(true, "j/k"), (false, "↑/↓")] {
            app.vim_keys = vim;
            for code in [Char('c'), Enter, F(1)] {
                press(&mut app, code);
                let view = snapshot(&mut app, &theme, 80, 10).unwrap();
                assert!(view.contains(keys));
                if code == F(1) {
                    assert!(!view.contains("Quit"));
                    press(&mut app, if vim { Char('G') } else { End });
                    assert!(snapshot(&mut app, &theme, 80, 10).unwrap().contains("Quit"));
                }
                press(&mut app, Esc);
            }
            press(&mut app, Char('o'));
            snapshot(&mut app, &theme, 80, 10).unwrap();
            press(&mut app, PageDown);
            assert!(matches!(&app.mode, app::Mode::Picker(p) if p.cursor == app.overlay_rows));
            press(&mut app, PageUp);
            assert!(matches!(&app.mode, app::Mode::Picker(p) if p.cursor == 0));
            press(&mut app, Esc);
        }
    }

    #[test]
    fn selection_follows_identity_through_refresh_and_sort() {
        let mut app = app();
        let key = app.current().unwrap().key();
        press(&mut app, Right);
        assert_eq!(app.sort, Column::Sm);
        press(&mut app, Char('r'));
        let mut jobs = data::demo().unwrap();
        jobs.reverse();
        demo_tick(&mut app, &jobs, 1);
        assert_eq!(app.current().unwrap().key(), key);
        assert_eq!(app.history.len(), 2);
        press(&mut app, Char('F'));
        let view = snapshot(&mut app, &Theme::default(), 120, 25).unwrap();
        assert!(view.contains("selected"));
        assert_eq!(view.matches('›').count(), 3);
    }
    #[test]
    fn tree_filter_and_columns() {
        let mut app = app();
        press(&mut app, Char('e'));
        press(&mut app, Char(' '));
        assert_eq!(app.rows.len(), 7);
        press(&mut app, Char('f'));
        for c in "user:sol".chars() {
            press(&mut app, Char(c))
        }
        assert_eq!(app.rows.len(), 2);
        press(&mut app, Esc);
        press(&mut app, Esc);
        assert_eq!(app.rows.len(), 7);
        press(&mut app, Char('o'));
        press(&mut app, Char(' '));
        assert!(!app.columns.contains(&Column::Name));
        press(&mut app, Enter);
        assert_eq!(app.sort, Column::Name);
        assert!(app.columns.contains(&Column::Name));
        press(&mut app, Char('o'));
        press(&mut app, Char(' '));
        assert_eq!(app.sort, Column::Gpus);
    }
    #[test]
    fn user_width_in_demo_picker_and_cli() {
        let mut app = app();
        let theme = Theme::default();
        assert_eq!(app.width(Column::User), 16);
        assert!(
            snapshot(&mut app, &theme, 136, 28)
                .unwrap()
                .contains("ada-lovelace")
        );
        press(&mut app, Char('o'));
        press(&mut app, Down);
        press(&mut app, Right);
        assert_eq!(app.width(Column::User), 17);
        press(&mut app, Esc);
        let args = Args::try_parse_from(["iristop", "--width", "user=8"]).unwrap();
        app.widths.extend(args.width);
        assert!(
            snapshot(&mut app, &theme, 136, 28)
                .unwrap()
                .contains("ada-lov…")
        );
        assert!(parse_width("user=3").is_err());
        assert!(parse_width("unknown=12").is_err());
    }

    #[test]
    fn compact_header_and_conditional_filter_row() {
        let mut app = app();
        app.panels = [panel::Panel::Jobs].into();
        app.status = "LIVE".into();
        let render = |app: &mut App| snapshot(app, &Theme::default(), 100, 9).unwrap();
        let view = render(&mut app);
        let header = view.lines().next().unwrap();
        assert!(header.contains("− 15s +") && header.ends_with("All clusters  ·  LIVE"));
        assert!(view.lines().last().unwrap().contains("/ filter"));
        assert!(view.lines().rev().nth(1).unwrap().starts_with('╰'));
        assert_eq!(app.job_rows, 4);

        press(&mut app, Char('/'));
        assert!(render(&mut app).contains("Enter apply"));
        assert_eq!(app.job_rows, 3);
        for c in "user:kai".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        let view = render(&mut app);
        assert_eq!(view.lines().rev().nth(1), Some(" [user:kai]"));
        press(&mut app, Char('F'));
        let narrow = snapshot(&mut app, &Theme::default(), 30, 9).unwrap();
        assert!(
            narrow
                .lines()
                .rev()
                .nth(1)
                .unwrap()
                .starts_with(" [user:kai]")
        );
        press(&mut app, Char('F'));
        press(&mut app, Delete);
        app.status = "STALE · offline".into();
        assert!(
            render(&mut app)
                .lines()
                .next()
                .unwrap()
                .ends_with("STALE · offline")
        );
        assert_eq!(app.job_rows, 4);
    }

    #[test]
    fn shared_legend_follows_visible_job_cells() {
        let mut app = app();
        app.panels = [panel::Panel::Jobs].into();
        app.columns = vec![Column::Name, Column::Gpus, Column::Sm, Column::Cpu];
        let idx = app.rows[1].0;
        app.jobs[idx].shared_gpus = true;
        app.jobs[idx].sm = Some(100.);
        let render = |app: &mut App, width| snapshot(app, &Theme::default(), width, 6).unwrap();
        // Only the selected row fits. An offscreen star needs no legend.
        assert!(!render(&mut app, 80).contains("* = shared"));
        press(&mut app, Down);
        for width in [30, 44, 80] {
            let view = render(&mut app, width);
            assert!(
                view.lines().last().unwrap().ends_with(" * = shared"),
                "{view}"
            );
            assert!(view.contains("100%*"));
            assert_eq!(view.matches('*').count(), 2);
        }
        // The open filter takes the only space for a job row.
        press(&mut app, Char('/'));
        assert!(!render(&mut app, 80).contains("* = shared"));
        app.input(KeyEvent::new(Char('g'), KeyModifiers::CONTROL));
        app.widths.insert(Column::Sm, 4);
        assert!(render(&mut app, 80).contains("100*"));
        app.columns.retain(|c| *c != Column::Sm);
        assert!(!render(&mut app, 80).contains("* = shared"));
        app.columns.push(Column::Sm);
        app.jobs[idx].sm = None;
        assert!(!render(&mut app, 80).contains("* = shared"));
        app.jobs[idx].sm = Some(0.);
        for c in "/gpus>50".chars() {
            press(&mut app, Char(c));
        }
        assert!(!render(&mut app, 80).contains("* = shared"));
    }

    #[test]
    fn shared_focus_labels_physical_gpus_and_keeps_cpu_task_specific() {
        let mut app = app();
        let idx = app.rows[0].0;
        app.jobs[idx].shared_gpus = true;
        app.jobs[idx].gpus = Some(30);
        app.focus = true;
        let view = snapshot(&mut app, &Theme::default(), 136, 60).unwrap();
        assert!(view.contains("1 CPU  ·  selected  ·  10 tasks"));
        assert!(view.contains("5 SM  ·  shared nodes  ·  60 GPUs"));
        assert!(view.contains("6 HBM  ·  shared nodes  ·  60 GPUs"));
        assert!(view.contains("NVLink per GPU · shared nodes"));
        assert_eq!(view.matches("* = shared").count(), 1);
        app.panels = [panel::Panel::Sm, panel::Panel::Hbm].into();
        for width in [30, 80, 136] {
            let focus = snapshot(&mut app, &Theme::default(), width, 24).unwrap();
            assert_eq!(focus.matches("* = shared").count(), 1, "{focus}");
            assert_eq!(focus.matches("00.0").count(), 2);
            for line in focus
                .lines()
                .filter(|l| l.contains("00.0") || l.contains("› "))
            {
                assert!(line.contains("%*"), "{line}");
            }
        }
        // Even without an aggregate, a single visible GPU can need the legend.
        app.panels = [panel::Panel::Sm].into();
        let key = app.jobs[idx].key();
        app.history
            .back_mut()
            .unwrap()
            .jobs
            .get_mut(&key)
            .unwrap()
            .utilization[1] = None;
        let render = |app: &mut App| snapshot(app, &Theme::default(), 80, 20).unwrap();
        assert!(render(&mut app).contains("* = shared"));
        for gpu in &mut app.jobs[idx].gpu_traces {
            gpu.value.sm = None;
        }
        assert!(!render(&mut app).contains("* = shared"));
        app.panels = [panel::Panel::Cpu].into();
        assert!(
            !snapshot(&mut app, &Theme::default(), 80, 20)
                .unwrap()
                .contains("* = shared")
        );
        press(&mut app, Enter);
        let view = snapshot(&mut app, &Theme::default(), 136, 60).unwrap();
        assert!(view.contains("%* (shared nodes)"));
    }

    #[test]
    fn focus_retains_history_and_pages_all_grids() {
        let mut app = app();
        let demo = data::demo().unwrap();
        for tick in -181..=0 {
            demo_tick(&mut app, &demo, tick)
        }
        let job = app.current().unwrap();
        assert_eq!(job.task_traces.len(), 10);
        assert_eq!(job.gpu_traces.len(), 60);
        let stalled = &job.gpu_traces[44];
        assert_eq!(stalled.history.len(), trace::SAMPLES);
        assert!(stalled.value.hbm.unwrap() > 80.);
        assert_eq!(stalled.value.sm, Some(0.));
        assert_eq!(stalled.value.link, [Some(0.), Some(0.)]);
        assert!(stalled.history.iter().any(|v| v.link[0].unwrap() > 0.));
        assert!(job.sm.unwrap() > 85.);
        press(&mut app, Char('F'));
        let theme = Theme::default();
        let view = snapshot(&mut app, &theme, 136, 68).unwrap();
        assert!(view.contains("NVLink per GPU") && view.contains("↓ RX  ↑ TX"));
        let mut pages = view.clone();
        for _ in 1..app.graph_pages.count {
            press(&mut app, Char(']'));
            pages.push_str(&snapshot(&mut app, &theme, 136, 68).unwrap());
        }
        assert_eq!(pages.matches("07.2").count(), 3);
        assert_eq!(pages.matches("09.5").count(), 3);
        assert!(
            pages
                .lines()
                .any(|line| line.contains("07.2") && line.matches("0B/s").count() == 2)
        );
        app.graph_pages.index = 0;
        assert!(view.contains("2 Memory · job hosts") && view.contains("3 Network · job hosts"));
        let compact = snapshot(&mut app, &theme, 80, 24).unwrap();
        assert!(!compact.contains("09.5"));
        press(&mut app, Char('['));
        assert!(snapshot(&mut app, &theme, 80, 24).unwrap().contains("09.5"));
        press(&mut app, Char(']'));
        assert_eq!(app.graph_pages.index, 0);
        press(&mut app, Char('F'));
        assert!(
            !snapshot(&mut app, &theme, 136, 42)
                .unwrap()
                .contains("07.2")
        );
    }

    #[test]
    fn nvlink_grid_shares_the_network_border() {
        let mut app = app();
        let theme = Theme::default();
        press(&mut app, Char('F'));
        for (width, height) in [(30, 22), (80, 24), (100, 30), (136, 68)] {
            let view = snapshot(&mut app, &theme, width, height).unwrap();
            let network = view
                .split_once("╭ 3 Network")
                .unwrap()
                .1
                .split_once('╰')
                .unwrap()
                .0;
            assert!(network.contains("NIC") && network.contains("NVLink per GPU"));
            assert!(network.contains("00.0"));
            assert!(!network.contains('╭'));
            assert_eq!(view.matches("NVLink per GPU").count(), 1);
            if height >= 30 {
                assert!(view.contains("2 Memory"));
            }
        }
        press(&mut app, Char('F'));
        let overview = snapshot(&mut app, &theme, 136, 38).unwrap();
        assert!(overview.contains("3 Network") && !overview.contains("NVLink per GPU"));
    }

    #[test]
    fn network_grid_works_alone_and_tracks_the_selected_job() {
        let mut app = app();
        let theme = Theme::default();
        for c in ['1', '2', '5', '6', '7', '8', 'F'] {
            press(&mut app, Char(c));
        }
        let view = snapshot(&mut app, &theme, 136, 30).unwrap();
        assert!(view.contains("NVLink per GPU") && view.contains("00.0"));
        assert!(app.graph_pages.count > 1);
        press(&mut app, Char('['));
        assert!(
            snapshot(&mut app, &theme, 136, 30)
                .unwrap()
                .contains("09.5")
        );
        press(&mut app, Down);
        let view = snapshot(&mut app, &theme, 136, 30).unwrap();
        assert!(view.contains("NVLink per GPU") && !view.contains("09.5"));
        assert_eq!(app.graph_pages.index, 0);
        for (w, h) in [(30, 11), (36, 18), (92, 16), (120, 20)] {
            assert_eq!(
                snapshot(&mut app, &theme, w, h).unwrap().lines().count(),
                h as usize
            );
        }
        press(&mut app, Char('3'));
        assert!(
            !snapshot(&mut app, &theme, 136, 30)
                .unwrap()
                .contains("NVLink")
        );
    }

    #[test]
    fn movement_and_help_hints_match_in_both_views() {
        let mut app = app();
        for (vim, movement, help) in [(true, "j/k move", "H help"), (false, "↑/↓ move", "h help")]
        {
            app.vim_keys = vim;
            for focus in [false, true] {
                app.focus = focus;
                let view = snapshot(&mut app, &Theme::default(), 80, 24).unwrap();
                let hints = view.lines().last().unwrap();
                assert!(hints.contains(movement) && hints.contains(help));
                assert!(hints.contains(if focus { "F overview" } else { "F focus" }));
                assert_eq!(hints.contains("[ ] pages"), app.graph_pages.count > 1);
                press(&mut app, Char(if vim { 'H' } else { 'h' }));
                assert!(matches!(app.mode, app::Mode::Help(0)));
                press(&mut app, Esc);
            }
        }
    }

    #[test]
    fn navigation_hints_follow_input_mode_across_overlays() {
        let mut app = app();
        let render = |app: &mut App| snapshot(app, &Theme::default(), 120, 44).unwrap();
        for (vim, vertical, horizontal, wrong, help) in [
            (true, "j/k", "h/l", "←/→", 'H'),
            (false, "↑/↓", "←/→", "h/l", 'h'),
        ] {
            app.vim_keys = vim;
            for key in [Enter, Char(help)] {
                press(&mut app, key);
                let view = render(&mut app);
                assert!(view.contains(&format!("{horizontal} scroll")));
                assert!(view.contains(vertical) && !view.contains(wrong));
                press(&mut app, Esc);
            }
            press(&mut app, Char('o'));
            let search = render(&mut app);
            assert!(search.contains("↑/↓ move") && search.contains("←/→ resize"));
            press(&mut app, Tab);
            let navigate = render(&mut app);
            assert!(navigate.contains(&format!("{vertical} move")));
            assert!(navigate.contains(&format!("{horizontal} width")));
            assert!(
                navigate.contains(&format!("{horizontal} resize")) && !navigate.contains(wrong)
            );
            press(&mut app, Char('v'));
            assert!(render(&mut app).contains(&format!("{wrong} width")));
            press(&mut app, Esc);
        }
    }

    #[test]
    fn y_copies_the_selected_job_id_in_overview_and_focus() {
        let mut app = app();
        let y = KeyEvent::new(Char('y'), KeyModifiers::NONE);
        press(&mut app, Down);
        let id = "/ada-lovelace/pretrain/eval";
        for vim in [false, true] {
            app.vim_keys = vim;
            for focus in [false, true] {
                app.focus = focus;
                assert_eq!(app.input(y), Action::Copy(id.into()));
                assert_eq!(app.current().unwrap().id, id);
                assert!(matches!(app.mode, app::Mode::List));
                app.notice = Some("Sent to terminal");
                let view = snapshot(&mut app, &Theme::default(), 30, 12).unwrap();
                assert!(view.contains("Sent to terminal"));
            }
        }
        press(&mut app, Char('/'));
        assert_eq!(app.notice, None);
        for c in "user=xyz".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        assert!(app.current().is_none());
        press(&mut app, Char('y'));
    }

    #[test]
    fn details_copy_unclipped_value_and_scroll_only_the_selected_field() {
        let mut app = app();
        let theme = Theme::default();
        let idx = app.rows[app.selected].0;
        let long = "prefix-abcdefghijklmnopqrstuvwxyz-界-end";
        app.jobs[idx].name = format!("{long}\r\n");
        let y = KeyEvent::new(Char('y'), KeyModifiers::NONE);
        let offset = |app: &App| match &app.mode {
            app::Mode::Detail(detail) => detail.offset,
            _ => panic!("expected details"),
        };
        for vim in [false, true] {
            app.vim_keys = vim;
            press(&mut app, Enter);
            let view = snapshot(&mut app, &theme, 36, 12).unwrap();
            assert!(view.contains("prefix-") && view.contains('…'));
            press(&mut app, Char('l'));
            assert_eq!(offset(&app), usize::from(vim));
            press(&mut app, Char('h'));
            assert_eq!(offset(&app), 0);
            for _ in 0..60 {
                press(&mut app, Right);
            }
            let view = snapshot(&mut app, &theme, 36, 12).unwrap();
            let line = view.lines().find(|s| s.contains(" name ")).unwrap();
            assert!(line.contains('‹') && line.contains("-end") && !line.contains("prefix"));
            let end = offset(&app);
            assert_eq!(app.input(y), Action::Copy(long.into()));
            press(&mut app, Left);
            assert_eq!(offset(&app), end - 1);
            press(&mut app, Down);
            assert_eq!(offset(&app), 0);
            assert_eq!(
                app.input(y),
                Action::Copy(Column::User.detail(&app.jobs[idx]))
            );
            press(&mut app, Up);
            press(&mut app, Right);
            snapshot(&mut app, &theme, 96, 12).unwrap();
            assert_eq!(offset(&app), 0);
            press(&mut app, Esc);
        }
    }

    #[test]
    fn queue_grouping_and_wait_modes_are_independent() {
        use overview::Grouping::*;
        let mut app = app();
        let render = |app: &mut App| snapshot(app, &Theme::default(), 164, 45).unwrap();
        for c in "12356".chars() {
            press(&mut app, Char(c));
        }
        assert!(render(&mut app).contains("band [u]"));
        press(&mut app, Char('u'));
        let users = render(&mut app);
        assert!(users.contains("user × band [u]") && users.contains("p50"));
        assert!(users.contains("ada") && users.contains("kai"));
        press(&mut app, Char('.'));
        assert_eq!(app.summary_pages.index, 1);
        press(&mut app, Char('w'));
        assert_eq!(app.summary_pages.index, 0);
        assert_eq!(app.grouping, UserBand);
        press(&mut app, Char('u'));
        let jobs = render(&mut app);
        assert!(jobs.contains("Starts · 1h") && jobs.contains("Wait ↓"));
        assert!(jobs.contains("index-1-06") && jobs.contains("3h50"));
        let narrow = snapshot(&mut app, &Theme::default(), 126, 40).unwrap();
        assert!(narrow.contains("index-1-06") && narrow.contains("Wait ↓"));
        for c in "cblue".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        let scoped = render(&mut app);
        assert!(scoped.contains("index-2-06") && !scoped.contains("index-1-06"));
        press(&mut app, Char('w'));
        assert_eq!(app.grouping, Job);
        assert!(!app.recent);
        press(&mut app, Char('u'));
        assert_eq!(app.grouping, Band);
        press(&mut app, Char('8'));
        press(&mut app, Char('u'));
        assert_eq!(app.grouping, Band);
        for c in "/uy".chars() {
            press(&mut app, Char(c));
        }
        assert_eq!(app.filter.text(), "uy");
    }

    #[test]
    fn details_use_terminal_width_and_scroll_and_leaves_do_not_fold() {
        let mut app = app();
        press(&mut app, Char('e'));
        press(&mut app, End);
        press(&mut app, Char(' '));
        assert!(app.folded.is_empty());
        let index = app.rows[app.selected].0;
        let long = "a-job-with-a-long-and-distinctive-name";
        app.jobs[index].name = long.into();
        press(&mut app, Enter);
        let theme = Theme::default();
        assert!(snapshot(&mut app, &theme, 96, 12).unwrap().contains(long));
        press(&mut app, End);
        assert!(snapshot(&mut app, &theme, 96, 12).unwrap().contains("busy"));
    }

    #[test]
    fn capacity_shows_free_over_total_in_cluster_and_fleet_views() {
        let mut app = app();
        for c in "12356".chars() {
            press(&mut app, Char(c));
        }
        let render = |app: &mut App, width| snapshot(app, &Theme::default(), width, 36).unwrap();
        for width in [30, 78, 80, 136] {
            let view = render(&mut app, width);
            assert!(view.contains("Used Free GPUs"));
            assert!(view.contains("6/84") && view.contains("0/12"));
            if width >= 78 {
                assert!(view.contains("Free GPUs   SM  HBM"));
            }
        }
        press(&mut app, Char('a'));
        assert!(render(&mut app, 80).contains("10/104"));
        press(&mut app, Char('a'));
        let clusters = &mut app.views.get_mut(&None).unwrap().capacity;
        clusters[0].slots = Some(overview::Slots {
            free: 12345,
            total: 20000,
        });
        clusters[1].slots = None;
        let view = render(&mut app, 80);
        assert!(view.contains("38% 12345/20000"));
        assert!(
            view.lines()
                .any(|line| line.contains("demo-blue") && line.matches('—').count() >= 2)
        );
    }

    #[test]
    fn summaries_toggle_page_and_ignore_job_filters() {
        let mut app = app();
        let theme = Theme::default();
        app.demo = true;
        app.filter = "gpus>9999".parse().unwrap();
        demo_tick(&mut app, &data::demo().unwrap(), 0);
        let all = snapshot(&mut app, &theme, 136, 38).unwrap();
        assert!(all.contains("2 Memory") && all.contains("3 Network") && all.contains("6 HBM"));
        assert!(all.contains("NVLink") && all.contains("GiB/s"));
        for key in ['2', '3', '6'] {
            press(&mut app, Char(key));
        }
        let view = snapshot(&mut app, &theme, 80, 24).unwrap();
        assert!(
            view.contains("No matching") && view.contains("7 Capacity") && view.contains("8 Queue")
        );
        assert!(
            view.contains("10 / 104 GPUs") && view.contains("Oldest") && view.contains("Handoff 2")
        );
        assert!(
            !view.contains("2 Memory") && !view.contains("3 Network") && !view.contains("6 HBM")
        );
        press(&mut app, Char('w'));
        let starts = snapshot(&mut app, &theme, 80, 24).unwrap();
        assert!(starts.contains("8 Starts · 1h") && starts.contains("Max"));
        press(&mut app, Char('7'));
        press(&mut app, Char('8'));
        let hidden = snapshot(&mut app, &theme, 80, 24).unwrap();
        assert!(!hidden.contains("7 Capacity") && !hidden.contains("8 Starts"));
        press(&mut app, Char('7'));
        for i in 0..7 {
            app.views
                .get_mut(&None)
                .unwrap()
                .capacity
                .push(overview::Capacity {
                    cluster: format!("extra-{i}"),
                    ..Default::default()
                });
        }
        let first = snapshot(&mut app, &theme, 80, 24).unwrap();
        assert!(first.contains("1/2") && first.contains("partial") && !first.contains("extra-6"));
        press(&mut app, Char('.'));
        assert!(
            snapshot(&mut app, &theme, 80, 24)
                .unwrap()
                .contains("extra-6")
        );
        press(&mut app, Char(','));
        assert_eq!(app.summary_pages.index, 0);
    }

    #[test]
    fn overview_histories_follow_clusters_and_ignore_job_navigation_and_filters() {
        let mut app = app();
        let theme = Theme::default();
        for c in ['2', '3', '4', '7', '8'] {
            press(&mut app, Char(c));
        }
        let all = snapshot(&mut app, &theme, 100, 30).unwrap();
        assert!(all.contains("% of task requests"));
        for cluster in ["demo-amber", "demo-blue", "demo-hub", "demo-jade"] {
            assert_eq!(all.matches(&format!("│  {cluster}")).count(), 3);
        }
        let samples = app.history.back().unwrap();
        for c in &app.overview().capacity {
            assert_eq!(samples.clusters[&c.cluster].utilization[1..], [c.sm, c.hbm]);
        }
        assert_eq!(samples.clusters["demo-hub"].utilization[1..], [None, None]);
        let first = snapshot(&mut app, &theme, 100, 15).unwrap();
        assert!(first.contains("[ ] 1/2") && !first.contains("│  demo-jade"));
        press(&mut app, Char(']'));
        press(&mut app, Down);
        let second = snapshot(&mut app, &theme, 100, 15).unwrap();
        assert!(second.contains("[ ] 2/2") && second.contains("│  demo-jade"));
        for c in "/gpus>9999".chars() {
            press(&mut app, Char(c));
        }
        press(&mut app, Enter);
        assert!(app.rows.is_empty());
        let filtered = snapshot(&mut app, &theme, 100, 30).unwrap();
        let graphs = |s: &str| {
            s.lines()
                .filter(|l| l.starts_with("│  demo-"))
                .collect::<String>()
        };
        assert_eq!(graphs(&filtered), graphs(&all));
        press(&mut app, Char('c'));
        press(&mut app, Down);
        press(&mut app, Enter);
        let single = snapshot(&mut app, &theme, 100, 30).unwrap();
        assert_eq!(single.matches("│  demo-amber").count(), 3);
        assert!(!single.contains("demo-jade"));
        press(&mut app, Char('F'));
        assert!(
            snapshot(&mut app, &theme, 100, 30)
                .unwrap()
                .contains("no job selected")
        );
    }

    #[test]
    fn resource_rows_page_with_graphs_and_switch_to_fleet_without_polling() {
        let mut app = app();
        let before = app.history.clone();
        let theme = Theme::default();
        let wide = snapshot(&mut app, &theme, 164, 69).unwrap();
        for cluster in ["demo-amber", "demo-blue", "demo-hub", "demo-jade"] {
            assert_eq!(wide.matches(&format!("│  {cluster}")).count(), 5);
        }
        let net = wide
            .split_once("3 Network")
            .unwrap()
            .1
            .split_once('╰')
            .unwrap()
            .0;
        let hub = net.lines().find(|line| line.contains("demo-hub")).unwrap();
        assert_eq!(hub.matches('—').count(), 2);
        let first = snapshot(&mut app, &theme, 136, 38).unwrap();
        assert_eq!(first.matches("│  demo-amber").count(), 5);
        press(&mut app, Char(']'));
        let second = snapshot(&mut app, &theme, 136, 38).unwrap();
        assert_eq!(second.matches("│  demo-jade").count(), 5);
        press(&mut app, Char('a'));
        let fleet = snapshot(&mut app, &theme, 164, 69).unwrap();
        assert!(fleet.contains("2 Memory · fleet") && fleet.contains("3 Network · fleet"));
        assert!(!fleet.contains("│  demo-amber"));
        assert_eq!(fleet.matches("│  Fleet").count(), 3);
        assert!(fleet.contains("│ Fleet") && fleet.contains("10 / 104 GPUs"));
        press(&mut app, Char('a'));
        assert_eq!(snapshot(&mut app, &theme, 164, 69).unwrap(), wide);
        assert_eq!(app.history, before);
        for c in "145678".chars() {
            press(&mut app, Char(c));
        }
        for (w, h) in [(30, 10), (45, 18), (70, 69), (136, 38)] {
            let view = snapshot(&mut app, &theme, w, h).unwrap();
            assert!(view.contains("2 Memory") && view.contains("3 Network"));
        }
    }

    #[test]
    fn optional_job_overview_tracks_selection() {
        let cfg: config::Settings = toml::from_str("overview_mode='jobs'").unwrap();
        let mut app = cfg.app().unwrap();
        demo_tick(&mut app, &data::demo().unwrap(), 0);
        press(&mut app, Down);
        let view = snapshot(&mut app, &Theme::default(), 136, 42).unwrap();
        assert_eq!(
            view.matches(&format!("› {}", app.current().unwrap().name))
                .count(),
            3
        );
        assert!(view.contains("5 SM  ·  jobs"));
    }

    #[test]
    fn cluster_picker_switches_every_panel_without_a_poll() {
        let mut app = app();
        let theme = Theme::default();
        let demo = data::demo().unwrap();
        app.demo = true;
        app.vim_keys = true;
        app.filter = "gpus>0".parse().unwrap();
        for tick in -4..=0 {
            demo_tick(&mut app, &demo, tick);
        }
        let before = app.history.clone();
        let original = app.overview().pending_jobs();
        press(&mut app, Char('c'));
        let picker = snapshot(&mut app, &theme, 100, 32).unwrap();
        assert!(
            picker.contains("● All clusters")
                && picker.contains("Free / total")
                && picker.contains("Enter apply")
        );
        press(&mut app, Tab);
        press(&mut app, Char('j'));
        press(&mut app, Enter);
        assert_eq!(app.scope.as_deref(), Some("demo-amber"));
        assert_eq!(app.filter.text(), "gpus>0");
        assert!(
            app.rows
                .iter()
                .all(|&(i, _)| app.jobs[i].cluster == "demo-amber")
        );
        assert_eq!(
            app.scoped_count,
            demo.iter().filter(|j| j.cluster == "demo-amber").count()
        );
        let view = snapshot(&mut app, &theme, 136, 38).unwrap();
        assert!(view.contains("[c] demo-amber") && view.contains("6 / 84 GPUs"));
        assert!(view.contains("Memory · cluster") && view.contains("Network · cluster"));
        assert!(!view.contains("demo-blue") && !view.contains("Handoff"));
        assert_ne!(app.overview().pending_jobs(), original);
        assert!(app.pending.iter().all(|p| p.contains_key(&app.scope)));
        assert_eq!(app.history, before);
        press(&mut app, Char('c'));
        press(&mut app, Down);
        press(&mut app, Esc);
        assert_eq!(app.scope.as_deref(), Some("demo-amber"));
        press(&mut app, Char('c'));
        press(&mut app, Tab);
        press(&mut app, Char('g'));
        press(&mut app, Enter);
        assert_eq!(app.scope, None);
        assert_eq!(app.scoped_count, demo.len());
        assert_eq!(app.overview().pending_jobs(), original);
        assert_eq!(app.history, before);
        press(&mut app, Char('/'));
        press(&mut app, Char('c'));
        assert!(app.filter.text().ends_with('c'));
    }

    #[test]
    fn picker_keeps_idle_cluster_selection_stable_across_refreshes() {
        let mut app = config::Settings::default().app().unwrap();
        let demo = data::demo().unwrap();
        app.scope = Some("demo-blue".into());
        app.vim_keys = false;
        demo_tick(&mut app, &demo, 0);
        assert_eq!(app.scoped_count, 1);
        app.views.insert(Some("idle".into()), Default::default());
        press(&mut app, Char('c'));
        press(&mut app, End);
        // A new cluster sorts before the highlighted choice.
        demo_tick(&mut app, &demo, 1);
        app.views.insert(Some("alpha".into()), Default::default());
        press(&mut app, Enter);
        assert_eq!(app.scope.as_deref(), Some("idle"));
        assert!(app.rows.is_empty());
        assert_eq!(app.overview().slots(), None);
        let view = snapshot(&mut app, &Theme::default(), 136, 38).unwrap();
        assert!(view.contains("No matching jobs") && !view.contains("demo-amber"));
        press(&mut app, Char('c'));
        press(&mut app, Home);
        press(&mut app, Enter);
        assert_eq!(app.rows.len(), demo.len());
    }

    #[test]
    fn cluster_scope_and_summary_history_survive_resize() {
        let mut app = config::Settings::default().app().unwrap();
        let theme = Theme::default();
        app.scope = Some("demo-blue".into());
        let mut views = overview::demo(0);
        views.get_mut(&None).unwrap().fetched = Some(Instant::now());
        for tick in 0..2 {
            let jobs = data::demo().unwrap();
            app.update(data::Update {
                views: views.clone(),
                resources: resources::demo(&jobs, tick),
                jobs,
            });
        }
        assert_eq!(app.history.len(), 2);
        assert_eq!(app.pending.len(), 1);
        let view = snapshot(&mut app, &theme, 136, 28).unwrap();
        assert!(view.contains("4 / 8 GPUs") && !view.contains("Handoff"));
        for w in [30, 45, 77, 78, 79, 80, 100, 136] {
            for h in [6, 14, 15, 18, 19, 24, 28, 36] {
                assert_eq!(
                    snapshot(&mut app, &theme, w, h).unwrap().lines().count(),
                    h as usize
                );
            }
        }
    }

    #[test]
    fn resize_and_empty_filter() {
        let mut app = app();
        let theme = Theme::default();
        for (w, h) in [(1, 1), (29, 8), (30, 6), (45, 15), (80, 24), (136, 28)] {
            let view = snapshot(&mut app, &theme, w, h).unwrap();
            assert_eq!(view.lines().count(), h as usize);
            if w >= 80 {
                assert!(view.contains("GPUs") && view.contains("HBM"));
            }
        }
        app.filter = "gpus>9999".parse().unwrap();
        demo_tick(&mut app, &data::demo().unwrap(), 0);
        assert!(
            snapshot(&mut app, &theme, 80, 24)
                .unwrap()
                .contains("No matching")
        );
    }
}
