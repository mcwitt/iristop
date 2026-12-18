use std::collections::HashMap;

use anyhow::{Context, Result, ensure};
use ratatui::style::Color;

const DEFAULT: &str = r##"
theme[main_bg]="#101722"
theme[main_fg]="#d9e4f0"
theme[title]="#f2f7ff"
theme[hi_fg]="#66e1cd"
theme[selected_bg]="#26445e"
theme[selected_fg]="#ffffff"
theme[inactive_fg]="#8396b0"
theme[graph_text]="#c8d6e5"
theme[meter_bg]="#233042"
theme[proc_misc]="#98c9ff"
theme[cpu_box]="#6abafa"
theme[mem_box]="#9cdea3"
theme[net_box]="#c8a3ff"
theme[proc_box]="#53ccb8"
theme[div_line]="#364b63"
theme[cpu_start]="#335e83"
theme[cpu_mid]="#4ed8bb"
theme[cpu_end]="#ffe180"
theme[used_start]="#78dda5"
theme[used_mid]="#ffd680"
theme[used_end]="#ff7785"
theme[download_start]="#4392ae"
theme[download_mid]="#52d7d1"
theme[download_end]="#b4ffcd"
theme[upload_start]="#8e70c4"
theme[upload_mid]="#c8a3ff"
theme[upload_end]="#ffdca5"
theme[process_start]="#83cdff"
theme[process_mid]="#63efd2"
theme[process_end]="#ffe180"
"##;

#[derive(Clone)]
pub struct Theme {
    colors: HashMap<String, Color>,
    // Cache the 101 meter colors to avoid allocating keys per heatmap cell.
    scales: HashMap<String, [Color; 101]>,
}

impl Default for Theme {
    fn default() -> Self {
        Self::parse("").expect("valid built-in theme")
    }
}

impl Theme {
    pub fn parse(source: &str) -> Result<Self> {
        let mut colors = read_colors(DEFAULT)?;
        let overrides = read_colors(source)?;
        // Each new start defines its own scale, even if the file omits stops.
        for name in overrides.keys().filter_map(|k| k.strip_suffix("_start")) {
            colors.remove(&format!("{name}_mid"));
            colors.remove(&format!("{name}_end"));
        }
        colors.extend(overrides);
        let scales = colors
            .iter()
            .filter_map(|(key, &start)| {
                let name = key.strip_suffix("_start")?;
                let mid = colors.get(&format!("{name}_mid")).copied();
                let end = colors.get(&format!("{name}_end")).copied();
                let scale = std::array::from_fn(|i| match (mid, end) {
                    (_, None | Some(Color::Reset)) => start,
                    (None | Some(Color::Reset), Some(end)) => mix(start, end, i, 100),
                    (Some(mid), _) if i <= 50 => mix(start, mid, i, 50),
                    (Some(mid), Some(end)) => mix(mid, end, i - 50, 50),
                });
                Some((name.to_owned(), scale))
            })
            .collect();
        Ok(Self { colors, scales })
    }

    pub fn transparent_background(&mut self) {
        self.colors.insert("main_bg".into(), Color::Reset);
    }

    pub fn color(&self, key: &str) -> Color {
        self.colors.get(key).copied().unwrap_or_else(|| match key {
            "gpu_box" => self.colors["cpu_box"],
            _ => self.colors["main_fg"],
        })
    }

    pub fn gradient(&self, name: &str, percent: f64) -> Color {
        let scale = self.scales.get(name).unwrap_or(&self.scales["cpu"]);
        scale[percent.clamp(0.0, 100.0).round() as usize]
    }
}

fn mix(low: Color, high: Color, step: usize, steps: usize) -> Color {
    let (Color::Rgb(r, g, b), Color::Rgb(x, y, z)) = (low, high) else {
        return low;
    };
    let channel = |a: u8, b: u8| {
        ((a as usize * (steps - step) + b as usize * step + steps / 2) / steps) as u8
    };
    Color::Rgb(channel(r, x), channel(g, y), channel(b, z))
}

fn read_colors(source: &str) -> Result<HashMap<String, Color>> {
    let mut colors = HashMap::new();
    for (i, line) in source.lines().enumerate() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let (name, color) =
            assignment(line).with_context(|| format!("invalid theme on line {}", i + 1))?;
        colors.insert(name.to_owned(), color);
    }
    Ok(colors)
}

fn assignment(line: &str) -> Result<(&str, Color)> {
    let (key, rhs) = line
        .split_once('=')
        .context("expected theme[key]=\"value\"")?;
    let name = key
        .trim()
        .strip_prefix("theme[")
        .and_then(|s| s.strip_suffix(']'))
        .filter(|s| !s.is_empty())
        .context("expected theme[key]")?;
    let (value, tail) = rhs
        .trim_start()
        .strip_prefix('"')
        .and_then(|s| s.split_once('"'))
        .context("expected a quoted color")?;
    ensure!(
        tail.trim().is_empty() || tail.trim_start().starts_with('#'),
        "unexpected text after color"
    );
    let value = value.trim();
    let color = if value.is_empty() {
        Color::Reset
    } else if let Some(hex) = value.strip_prefix('#') {
        ensure!(
            matches!(hex.len(), 2 | 6) && hex.bytes().all(|b| b.is_ascii_hexdigit()),
            "expected #RRGGBB or #BW"
        );
        let n = u32::from_str_radix(hex, 16)?;
        if hex.len() == 2 {
            Color::Rgb(n as u8, n as u8, n as u8)
        } else {
            Color::Rgb((n >> 16) as u8, (n >> 8) as u8, n as u8)
        }
    } else {
        let mut rgb = value.split_whitespace();
        let mut next = || {
            rgb.next()
                .context("expected three RGB components")?
                .parse::<u8>()
                .context("RGB components must be in 0..255")
        };
        let color = Color::Rgb(next()?, next()?, next()?);
        ensure!(rgb.next().is_none(), "expected three RGB components");
        color
    };
    Ok((name, color))
}

#[cfg(test)]
mod tests {
    use super::*;
    use Color::Rgb;

    #[test]
    fn btop_and_stylix_files() {
        let theme = Theme::parse(
            r##"
            # Generated by Stylix
            theme[main_bg]=""
            theme[main_fg] = "#FdE810" # inline comment
            theme[title]="#fe"
            theme[cpu_box]="0 90 255"
            theme[free_start]="#00"
        "##,
        )
        .unwrap();
        assert_eq!(theme.color("main_bg"), Color::Reset);
        assert_eq!(theme.color("main_fg"), Rgb(253, 232, 16));
        assert_eq!(theme.color("title"), Rgb(254, 254, 254));
        assert_eq!(theme.color("gpu_box"), Rgb(0, 90, 255));
        assert_eq!(theme.color("proc_box"), Theme::default().color("proc_box"));
    }

    #[test]
    fn single_two_and_three_color_meters() {
        let theme = Theme::parse(
            r##"
            theme[cpu_end]="#ff"
            theme[cpu_mid]=""
            theme[cpu_start]="#00"
            theme[used_start]="#20"
            theme[process_start]="#ff0000"
            theme[process_mid]="#00ff00"
            theme[process_end]="#0000ff"
        "##,
        )
        .unwrap();
        assert_eq!(theme.gradient("used", 90.), Rgb(32, 32, 32));
        assert_eq!(theme.gradient("gpu", 50.), Rgb(128, 128, 128));
        assert_eq!(theme.gradient("process", -1.), Rgb(255, 0, 0));
        assert_eq!(theme.gradient("process", 25.), Rgb(128, 128, 0));
        assert_eq!(theme.gradient("process", 50.), Rgb(0, 255, 0));
        assert_eq!(theme.gradient("process", 75.), Rgb(0, 128, 128));
        assert_eq!(theme.gradient("process", 105.), Rgb(0, 0, 255));
    }

    #[test]
    fn rejects_bad_colors_with_line_number() {
        for value in ["#fff", "#gg", "0 1 256", "1 2", "#💛00", "1 2 3 4"] {
            let result = Theme::parse(&format!("\ntheme[main_fg]=\"{value}\""));
            assert!(result.err().unwrap().to_string().contains("line 2"));
        }
    }
}
