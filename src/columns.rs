mod filter;
pub use filter::Filter;

use std::cmp::Ordering;

use crate::data::Job;

#[derive(
    Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Debug, serde::Deserialize, serde::Serialize,
)]
#[serde(rename_all = "lowercase")]
pub enum Column {
    Name,
    User,
    Cluster,
    Band,
    Device,
    Elapsed,
    Retries,
    Nodes,
    Gpus,
    Sm,
    Cpu,
    Mem,
    Hbm,
    Id,
    Parent,
    State,
    Backend,
    Category,
    Tasks,
    Running,
    Cores,
    Ram,
    Peak,
    Submitted,
    Copy,
    Busy,
}

use Column::*;

pub const DEFAULT: &[Column] = &[
    Name, User, Cluster, Band, Device, Elapsed, Retries, Nodes, Gpus, Sm, Cpu, Mem, Hbm,
];

pub const ALL: &[Column] = &[
    Name, User, Cluster, Band, Device, Elapsed, Retries, Nodes, Gpus, Sm, Cpu, Mem, Hbm, Id,
    Parent, State, Backend, Category, Tasks, Running, Cores, Ram, Peak, Submitted, Copy, Busy,
];

enum Value<'a> {
    Text(&'a str),
    Number(f64),
}

impl std::str::FromStr for Column {
    type Err = String;

    fn from_str(key: &str) -> Result<Self, String> {
        ALL.iter()
            .copied()
            .find(|col| col.key().eq_ignore_ascii_case(key))
            .ok_or_else(|| format!("unknown column {key}"))
    }
}

impl Column {
    pub fn sort_key(enabled: &[Self], preferred: Option<Self>) -> Option<Self> {
        preferred
            .filter(|c| enabled.contains(c))
            .or_else(|| enabled.contains(&Gpus).then_some(Gpus))
            .or_else(|| enabled.first().copied())
    }

    pub fn validate_width(self, width: u16) -> anyhow::Result<()> {
        let range = self.width_range();
        anyhow::ensure!(
            range.contains(&width),
            "{} width must be {} to {} cells",
            self.key(),
            range.start(),
            range.end()
        );
        Ok(())
    }

    // Stable filter key, header, default width in terminal cells.
    fn metadata(self) -> (&'static str, &'static str, u16) {
        match self {
            Name => ("name", "Job", 14),
            User => ("user", "User", 16),
            Cluster => ("cluster", "Cluster", 14),
            Band => ("band", "Band", 11),
            Device => ("device", "Device", 10),
            Elapsed => ("elapsed", "Elapsed", 9),
            Retries => ("retries", "Retry", 5),
            Nodes => ("nodes", "Nodes", 5),
            Gpus => ("gpus", "GPUs", 5),
            Sm => ("sm", "SM", 5),
            Cpu => ("cpu", "CPU", 5),
            Mem => ("mem", "Mem", 5),
            Hbm => ("hbm", "HBM", 5),
            Id => ("id", "Job ID", 26),
            Parent => ("parent", "Parent", 24),
            State => ("state", "State", 10),
            Backend => ("backend", "Backend", 12),
            Category => ("category", "Category", 14),
            Tasks => ("tasks", "Tasks", 6),
            Running => ("running", "Running", 7),
            Cores => ("cores", "Cores/task", 10),
            Ram => ("ram", "GiB/task", 9),
            Peak => ("peak", "Peak GiB", 9),
            Busy => ("busy", "GPU busy", 8),
            Copy => ("copy", "GPU copy", 8),
            Submitted => ("submitted", "Submit (ms)", 13),
        }
    }

    pub fn key(self) -> &'static str {
        self.metadata().0
    }

    pub fn title(self) -> &'static str {
        self.metadata().1
    }

    pub fn width_range(self) -> std::ops::RangeInclusive<u16> {
        self.title().len() as u16..=128
    }

    pub fn width(self) -> u16 {
        self.metadata().2
    }

    // Use the same unrounded values for sorting and predicates. Epoch milliseconds
    // and Iris resource counts are small enough for exact integer storage in f64.
    fn value(self, job: &Job) -> Option<Value<'_>> {
        let value = match self {
            Name => Value::Text(&job.name),
            User => Value::Text(&job.user),
            Cluster => Value::Text(&job.cluster),
            Band => Value::Text(&job.band),
            Device => Value::Text(&job.device),
            Id => Value::Text(&job.id),
            Parent => Value::Text(&job.parent),
            State => Value::Text(&job.state),
            Backend => Value::Text(&job.backend),
            Category => Value::Text(&job.category),
            Elapsed => Value::Number(job.elapsed? as f64),
            Retries => Value::Number(job.retries? as f64),
            Nodes => Value::Number(job.nodes? as f64),
            Gpus => Value::Number(job.gpus? as f64),
            Sm | Cpu | Mem | Hbm | Busy | Copy => Value::Number(self.utilization(job)?),
            Tasks => Value::Number(job.tasks as f64),
            Running => Value::Number(job.running as f64),
            Cores => Value::Number(job.cores?),
            Ram => Value::Number(job.ram?),
            Peak => Value::Number(job.peak?),
            Submitted => Value::Number(job.submitted as f64),
        };
        match value {
            Value::Text("") => None,
            Value::Number(n) if !n.is_finite() => None,
            _ => Some(value),
        }
    }

    pub fn utilization(self, job: &Job) -> Option<f64> {
        match self {
            Sm => job.sm,
            Cpu => job.cpu,
            Mem => job.mem,
            Hbm => job.hbm,
            Busy => job.busy,
            Copy => job.copy,
            _ => None,
        }
    }

    pub fn shared(self, job: &Job) -> bool {
        job.shared_gpus && matches!(self, Sm | Hbm | Busy | Copy) && self.value(job).is_some()
    }

    pub fn display(self, job: &Job) -> String {
        self.cell(job, usize::MAX).0
    }

    pub fn cell(self, job: &Job, width: usize) -> (String, bool) {
        let label = match self.value(job) {
            None => "—".to_owned(),
            Some(Value::Text(text)) => text.to_owned(),
            Some(Value::Number(n)) => match self {
                Elapsed => duration(n as u64),
                Sm | Cpu | Mem | Hbm | Copy | Busy => {
                    return percent(Some(n), self.shared(job), width);
                }
                Cores | Ram | Peak => format!("{n:.1}"),
                _ => n.to_string(),
            },
        };
        (label, false)
    }

    // Copy exactly the single-line value shown by Details before clipping.
    pub fn detail(self, job: &Job) -> String {
        let mut value = self.display(job);
        value.retain(|c| !c.is_control());
        value
    }

    pub fn compare(self, a: &Job, b: &Job, descending: bool) -> Ordering {
        let order = match (self.value(a), self.value(b)) {
            (Some(Value::Text(x)), Some(Value::Text(y))) => {
                let lexical = || x.to_ascii_lowercase().cmp(&y.to_ascii_lowercase());
                if self == Band {
                    priority(x).cmp(&priority(y)).then_with(lexical)
                } else {
                    lexical()
                }
            }
            (Some(Value::Number(x)), Some(Value::Number(y))) => x.total_cmp(&y),
            (None, Some(_)) => return Ordering::Greater,
            (Some(_), None) => return Ordering::Less,
            _ => Ordering::Equal,
        };
        if descending { order.reverse() } else { order }
    }

    fn number(self, literal: &str) -> Option<f64> {
        let (n, scale) = match self {
            Elapsed => match literal.as_bytes().last()? {
                b's' => (&literal[..literal.len() - 1], 1.),
                b'm' => (&literal[..literal.len() - 1], 60.),
                b'h' => (&literal[..literal.len() - 1], 3600.),
                b'd' => (&literal[..literal.len() - 1], 86400.),
                _ => (literal, 1.),
            },
            Sm | Cpu | Mem | Hbm | Copy | Busy => {
                (literal.strip_suffix('%').unwrap_or(literal), 1.)
            }
            _ => (literal, 1.),
        };
        let result = n.parse::<f64>().ok()? * scale;
        result.is_finite().then_some(result)
    }
}

// Return whether the rendered reading needs the shared-node legend.
// A narrow column can drop the unit or number, never the marker.
pub fn percent(value: Option<f64>, shared: bool, width: usize) -> (String, bool) {
    let Some(n) = value.filter(|n| n.is_finite()) else {
        return ("—".into(), false);
    };
    let mut label = format!("{n:.0}");
    if shared && label.len() >= width {
        return ("*".into(), true);
    }
    if !shared || label.len() + 1 < width {
        label.push('%');
    }
    if shared {
        label.push('*');
    }
    (label, shared)
}

pub fn priority(band: &str) -> usize {
    ["scavenger", "batch", "interactive", "production", "system"]
        .iter()
        .position(|name| name.eq_ignore_ascii_case(band))
        .map_or(0, |i| i + 1)
}

fn duration(seconds: u64) -> String {
    let hours = seconds / 3600;
    let minutes = seconds / 60 % 60;
    if hours >= 24 {
        format!("{}d{:02}:{minutes:02}", hours / 24, hours % 24)
    } else {
        format!("{hours:02}:{minutes:02}:{:02}", seconds % 60)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;

    #[test]
    fn unique_keys_and_default_width() {
        let mut keys = HashSet::new();
        for &col in ALL {
            assert!(keys.insert(col.key()));
            assert!(col.title().len() <= col.width() as usize);
        }
        assert!(ALL.starts_with(DEFAULT));
        assert!(DEFAULT.iter().map(|col| col.width() + 1).sum::<u16>() <= 125);
    }

    #[test]
    fn only_present_gpu_percentages_are_starred() {
        let job = Job {
            shared_gpus: true,
            sm: Some(49.8),
            busy: Some(100.),
            copy: Some(0.),
            cpu: Some(25.),
            mem: Some(75.),
            ..Default::default()
        };
        assert_eq!(Sm.display(&job), "50%*");
        assert_eq!(Busy.display(&job), "100%*");
        assert_eq!(Copy.display(&job), "0%*");
        assert_eq!(Hbm.display(&job), "—");
        assert_eq!(Cpu.display(&job), "25%");
        assert_eq!(Mem.display(&job), "75%");
        assert!("sm:* sm<50 hbm:?".parse::<Filter>().unwrap().matches(&job));
    }

    #[test]
    fn compare_numeric_and_missing() {
        let a = Job {
            cpu: Some(100.1),
            gpus: Some(2),
            ..Default::default()
        };
        let b = Job {
            cpu: Some(100.2),
            gpus: Some(10),
            ..Default::default()
        };
        assert_eq!(Cpu.display(&a), Cpu.display(&b));
        assert!(Cpu.compare(&a, &b, true).is_gt());
        assert!(Gpus.compare(&a, &b, false).is_lt());
        for desc in [false, true] {
            assert!(Cpu.compare(&a, &Job::default(), desc).is_lt());
            assert!(Cpu.compare(&Job::default(), &a, desc).is_gt());
        }
    }

    #[test]
    fn compare_priority_by_scheduler_rank() {
        let a = Job {
            band: "SYSTEM".into(),
            ..Default::default()
        };
        let b = Job {
            band: "scavenger".into(),
            ..Default::default()
        };
        assert!(Band.compare(&a, &b, true).is_lt());
    }

    #[test]
    fn predicates_include_hidden_columns_and_distinguish_unknown_from_zero() {
        let matches = |job: &Job, text: &str| text.parse::<Filter>().unwrap().matches(job);
        let job = Job {
            name: "Warmup".into(),
            user: "Sam".into(),
            category: "Pre-Training".into(),
            elapsed: Some(7200),
            sm: Some(0.),
            gpus: Some(8),
            ..Default::default()
        };
        assert!(matches(&job, "warm USER:am category=pre-training"));
        assert!(matches(
            &job,
            "training gpus>=8 sm=0% elapsed>1.5h elapsed<=120m"
        ));
        assert!(matches(&job, "cpu:? sm<1 user!=alex band!=batch cpu!=0"));
        for invalid in [
            "sm:?",
            "cpu=0",
            "gpus>8",
            "elapsed>2h",
            "sm>=",
            "user=s",
            "sm!=0",
            "sm<NaN",
            "x:1",
        ] {
            assert!(!matches(&job, invalid), "{invalid}");
        }
        assert_eq!(Elapsed.display(&job), "02:00:00");
        assert_eq!(duration(90060), "1d01:01");
    }
}
