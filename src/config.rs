use crate::{
    Args,
    app::App,
    clipboard::Clipboard,
    columns::{Column, DEFAULT},
    panel::Panel,
    theme::Theme,
};
use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashSet},
    env, fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

#[derive(Deserialize, Serialize, Clone, Copy, Debug, Default, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum OverviewMode {
    #[default]
    Clusters,
    Fleet,
    Jobs,
}

#[derive(Deserialize, Serialize, Debug)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub cluster: Option<String>,
    pub clipboard: Clipboard,
    hub_host: Option<String>,
    hub_cluster: String,
    pub update_ms: u64,
    vim_keys: Option<bool>,
    color_theme: PathBuf,
    theme_background: bool,
    shown_boxes: String,
    overview_mode: OverviewMode,
    proc_sorting: Option<Column>,
    proc_reversed: bool,
    proc_tree: bool,
    proc_filter: String,
    focus: bool,
    columns: Vec<Column>,
    widths: BTreeMap<Column, u16>,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cluster: None,
            clipboard: Clipboard::default(),
            hub_host: None,
            hub_cluster: "hub".into(),
            update_ms: 15000,
            vim_keys: None,
            color_theme: PathBuf::new(),
            theme_background: true,
            shown_boxes: Panel::ALL.map(|p| p.names()[0]).join(" "),
            overview_mode: OverviewMode::default(),
            proc_sorting: None,
            proc_reversed: false,
            proc_tree: false,
            proc_filter: String::new(),
            focus: false,
            columns: DEFAULT.to_vec(),
            widths: BTreeMap::new(),
        }
    }
}

fn config_home() -> Option<PathBuf> {
    env::var_os("XDG_CONFIG_HOME")
        .filter(|dir| !dir.is_empty())
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
}

pub fn btop_vim_keys(config: &str) -> Option<bool> {
    config.lines().rev().find_map(|line| {
        let (key, value) = line.split('#').next()?.split_once('=')?;
        if key.trim() != "vim_keys" {
            return None;
        }
        value.trim().to_ascii_lowercase().parse().ok()
    })
}

// Overlay user settings by key, retaining inherited widths for other columns.
fn overlay(base: &mut toml::Table, values: toml::Table) {
    for (k, v) in values {
        if let (Some(toml::Value::Table(old)), toml::Value::Table(new)) = (base.get_mut(&k), &v) {
            old.extend(new.clone());
        } else {
            base.insert(k, v);
        }
    }
}

impl Settings {
    pub fn load(args: &Args) -> Result<Self> {
        let mut paths = vec![PathBuf::from("/etc/iristop/iristop.toml")];
        if let Some(dir) = config_home() {
            paths.push(dir.join("iristop/iristop.toml"))
        }
        if let Some(path) = &args.config {
            paths = vec![path.clone()]
        }
        let mut settings = toml::Table::new();
        for path in paths {
            let text = match fs::read_to_string(&path) {
                Ok(s) => s,
                Err(e) if args.config.is_none() && e.kind() == ErrorKind::NotFound => continue,
                Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
            };
            let layer =
                toml::from_str(&text).with_context(|| format!("parsing {}", path.display()))?;
            overlay(&mut settings, layer);
        }
        let mut settings: Self = settings.try_into().context("invalid iristop settings")?;
        settings.apply_args(args)?;
        Ok(settings)
    }

    fn apply_args(&mut self, args: &Args) -> Result<()> {
        self.focus |= args.focus;
        if let Some(seconds) = args.refresh {
            self.update_ms = seconds * 1000
        }
        if let Some(cluster) = &args.cluster {
            self.cluster = Some(cluster.clone())
        }
        self.cluster = self.cluster.take().filter(|s| !s.is_empty());
        if let Some(filter) = &args.filter {
            self.proc_filter = filter.clone()
        }
        if let Some(path) = &args.theme {
            self.color_theme = std::path::absolute(path)?;
        }
        self.vim_keys = Some(
            args.vim_keys
                .or(self.vim_keys)
                .or_else(|| {
                    let config = fs::read_to_string(config_home()?.join("btop/btop.conf")).ok()?;
                    btop_vim_keys(&config)
                })
                .unwrap_or(true),
        );
        if !args.columns.is_empty() {
            self.columns = args.columns.clone()
        }
        let mut seen = HashSet::new();
        self.columns.retain(|c| seen.insert(*c));
        if self
            .proc_sorting
            .is_none_or(|col| !self.columns.contains(&col))
        {
            self.proc_sorting = self
                .columns
                .iter()
                .copied()
                .find(|&c| c == Column::Gpus)
                .or_else(|| self.columns.first().copied());
        }
        self.widths.extend(args.width.iter().copied());
        Ok(())
    }

    pub fn hub(&self) -> Result<crate::live::Hub> {
        let host = self
            .hub_host
            .as_deref()
            .context("Set hub_host in iristop.toml for live data or use --demo")?;
        crate::live::Hub::new(host, &self.hub_cluster)
    }

    pub fn app(&self) -> Result<App> {
        ensure!(
            (10000..=3600000).contains(&self.update_ms),
            "update_ms must be between 10000 and 3600000"
        );
        ensure!(
            !self.columns.is_empty(),
            "columns must contain at least one key"
        );
        if self.hub_host.is_some() {
            self.hub()?;
        }
        let mut app = App::new(
            self.columns.clone(),
            self.proc_filter
                .parse()
                .context("invalid regex in job filter")?,
        );
        app.update_ms = self.update_ms;
        app.vim_keys = self.vim_keys.unwrap_or(app.vim_keys);
        app.tree = self.proc_tree;
        app.descending = !self.proc_reversed;
        app.focus = self.focus;
        app.aggregate = self.overview_mode == OverviewMode::Fleet;
        app.job_graphs = self.overview_mode == OverviewMode::Jobs;
        app.sort = self.proc_sorting.unwrap_or(app.sort);
        for (&col, &width) in &self.widths {
            ensure!(
                col.width_range().contains(&width),
                "invalid width {width} for {}",
                col.key()
            );
            app.widths.insert(col, width);
        }
        app.scope = self.cluster.clone();
        app.panels.clear();
        for name in self.shown_boxes.split_whitespace() {
            let panel = Panel::ALL
                .into_iter()
                .find(|p| p.names().contains(&name))
                .with_context(|| format!("unknown box {name} in shown_boxes"))?;
            app.panels.insert(panel);
        }
        ensure!(
            !app.panels.is_empty(),
            "shown_boxes must include at least one box"
        );
        Ok(app)
    }

    fn theme_file(&self) -> Result<Option<PathBuf>> {
        let system = Path::new("/etc/iristop");
        let user = config_home();
        let name = &self.color_theme;
        if name == Path::new("Default") {
            return Ok(None);
        }
        if name.as_os_str().is_empty() {
            return Ok(user
                .map(|p| p.join("iristop/theme.theme"))
                .into_iter()
                .chain([system.join("theme.theme")])
                .find(|p| p.exists()));
        }
        if name.components().count() > 1 || name.is_absolute() {
            return Ok(Some(name.clone()));
        }
        let mut file = name.clone();
        if file.extension().is_none_or(|ext| ext != "theme") {
            file.as_mut_os_string().push(".theme")
        }
        let dirs = user
            .into_iter()
            .flat_map(|dir| [dir.join("iristop/themes"), dir.join("btop/themes")])
            .chain([system.join("themes")]);
        let path = dirs
            .map(|dir| dir.join(&file))
            .find(|p| p.is_file())
            .with_context(|| format!("cannot find color_theme {}", name.display()))?;
        Ok(Some(path))
    }

    pub fn theme(&self) -> Result<Theme> {
        let mut theme = match self.theme_file()? {
            Some(p) => Theme::parse(
                &fs::read_to_string(&p).with_context(|| format!("reading {}", p.display()))?,
            )
            .with_context(|| format!("parsing {}", p.display()))?,
            None => Theme::default(),
        };
        if !self.theme_background {
            theme.transparent_background()
        }
        Ok(theme)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use clap::Parser;

    #[test]
    fn layers_preserve_independent_widths_and_cli_wins() {
        let mut system: toml::Table = toml::from_str(
            r#"
            update_ms = 25000
            cluster = "test"
            vim_keys = false
            columns = ["user", "name", "gpus"]
            widths.user = 18
            widths.name = 27
        "#,
        )
        .unwrap();
        overlay(
            &mut system,
            toml::from_str(
                r#"
            vim_keys = true
            proc_sorting = "user"
            proc_reversed = true
            proc_tree = true
            proc_filter = "gpus>0"
            shown_boxes = "sm jobs"
            focus = true
            widths.user = 20
        "#,
            )
            .unwrap(),
        );
        let mut cfg: Settings = system.try_into().unwrap();
        assert_eq!(cfg.widths[&Column::User], 20);
        assert_eq!(cfg.vim_keys, Some(true));
        let args = Args::try_parse_from([
            "iristop",
            "--vim-keys=false",
            "--refresh",
            "12",
            "--cluster",
            "",
            "--filter",
            "",
            "--width",
            "user=24",
        ])
        .unwrap();
        cfg.apply_args(&args).unwrap();
        let app = cfg.app().unwrap();
        assert_eq!(cfg.cluster, None);
        assert!(!app.shows(Panel::Queue) && !app.shows(Panel::Capacity));
        assert_eq!(cfg.update_ms, 12000);
        assert_eq!(app.update_ms, 12000);
        assert_eq!(app.width(Column::Name), 27);
        assert_eq!(app.width(Column::User), 24);
        assert!(
            !app.vim_keys
                && !app.shows(Panel::Cpu)
                && app.shows(Panel::Sm)
                && app.shows(Panel::Jobs)
                && app.focus
        );
        assert!(app.tree && !app.descending && app.filter.text().is_empty());
        assert_eq!(app.sort, Column::User);
        let printed = toml::to_string_pretty(&cfg).unwrap();
        let parsed: Settings = toml::from_str(&printed).unwrap();
        assert_eq!(parsed.widths, cfg.widths);
        assert_eq!(parsed.columns, cfg.columns);
    }

    #[test]
    fn panel_keys_and_configuration_names_agree() {
        let all = Settings::default().app().unwrap();
        assert_eq!(all.panels.len(), 8);
        for (key, panel) in ('1'..='8').zip(Panel::ALL) {
            assert_eq!(Panel::from_key(key), Some(panel));
            assert!(panel.to_string().starts_with(key));
            for name in panel.names() {
                let app = Settings {
                    shown_boxes: name.to_string(),
                    ..Settings::default()
                }
                .app()
                .unwrap();
                assert_eq!(app.panels, HashSet::from([panel]));
            }
        }
        let mixed = Settings {
            shown_boxes: "gpu1 hbm mem net".into(),
            ..Settings::default()
        }
        .app()
        .unwrap();
        assert_eq!(
            mixed.panels,
            HashSet::from([Panel::Memory, Panel::Network, Panel::Hbm])
        );
    }

    #[test]
    fn invalid_settings_fail_before_live_access() {
        for s in [
            "vim_key=true",
            "overview_mode='invalid'",
            "proc_sorting='bad'",
            "columns=['madeup']",
            "widths.bad=12",
        ] {
            assert!(toml::from_str::<Settings>(s).is_err(), "{s}");
        }
        for s in [
            "update_ms=9999",
            "update_ms=3600001",
            "widths.user=2",
            "columns=[]",
            "shown_boxes='disk'",
            "shown_boxes=''",
        ] {
            let cfg: Settings = toml::from_str(s).unwrap();
            assert!(cfg.app().is_err(), "{s}");
        }
    }

    #[test]
    fn default_theme_with_terminal_background() {
        let cfg: Settings =
            toml::from_str("theme_background=false\ncolor_theme='Default'").unwrap();
        assert_eq!(
            cfg.theme().unwrap().color("main_bg"),
            ratatui::style::Color::Reset
        );
    }
}
