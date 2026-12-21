//! Fleet summaries are scoped by cluster before the interactive job filter.
pub mod availability;
use crate::columns;
use serde::Deserialize;
use std::{cmp::Reverse, collections::BTreeMap, sync::Arc};

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Slots {
    pub free: u64,
    pub total: u64,
}

#[derive(Clone, Debug, Default)]
pub struct Capacity {
    pub cluster: String,
    pub slots: Option<Slots>,
    pub sm: Option<f64>,
    pub hbm: Option<f64>,
    // Telemetry coverage can differ from advertised slots, and by metric.
    pub sm_devices: u64,
    pub hbm_capacity: f64,
}

#[derive(Clone, Debug, Deserialize)]
pub struct Wait {
    cluster: String,
    kind: String,
    job_id: Option<String>,
    band: Option<String>,
    tasks: i64,
    gpus: Option<i64>,
    wait_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct QueueGroup {
    pub band: String,
    pub user: Option<String>,
    pub jobs: usize,
    pub gpus: Option<i64>,
    pub median: Option<i64>,
    pub oldest: Option<i64>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Grouping {
    #[default]
    Band,
    UserBand,
    Job,
}

impl Grouping {
    pub fn next(self) -> Self {
        match self {
            Self::Band => Self::UserBand,
            Self::UserBand => Self::Job,
            Self::Job => Self::Band,
        }
    }
}

pub struct QueuedJob {
    pub user: String,
    pub name: String,
    pub cluster: String,
    pub band: String,
    pub gpus: Option<i64>,
    pub wait_ms: Option<i64>,
}

impl From<&Wait> for QueuedJob {
    fn from(row: &Wait) -> Self {
        // Iris JobName is /user/root[/child...]. Keep the path so two
        // children with the same leaf under different roots stay distinct.
        let (user, name) = row
            .job_id
            .as_deref()
            .and_then(|id| id.strip_prefix('/'))
            .and_then(|path| path.split_once('/'))
            .filter(|(user, name)| !user.is_empty() && !name.is_empty())
            .unwrap_or(("—", "—"));
        Self {
            user: user.into(),
            name: name.into(),
            cluster: row.cluster.clone(),
            band: row
                .band
                .as_deref()
                .unwrap_or("unknown")
                .trim_start_matches("PRIORITY_BAND_")
                .to_lowercase(),
            gpus: row.gpus,
            wait_ms: row.wait_ms.filter(|v| *v >= 0),
        }
    }
}

pub struct Queue {
    pub bands: Vec<QueueGroup>,
    pub users: Vec<QueueGroup>,
    pub jobs: Vec<QueuedJob>,
}

impl Queue {
    pub fn len(&self, grouping: Grouping) -> usize {
        match grouping {
            Grouping::Band => self.bands.len(),
            Grouping::UserBand => self.users.len(),
            Grouping::Job => self.jobs.len(),
        }
    }
}

pub type Views = BTreeMap<Option<String>, Overview>;

#[derive(Clone, Default)]
pub struct Overview {
    pub activity: String,
    pub capacity: Vec<Capacity>,
    pub capacity_incomplete: bool,
    pub pending: Option<Arc<Queue>>,
    pub recent: Option<Arc<Queue>>,
    pub handoff: Option<usize>,
    pub fetched: Option<std::time::Instant>,
}

impl Overview {
    pub fn slots(&self) -> Option<Slots> {
        let mut slots = Slots::default();
        for s in self.capacity.iter().filter_map(|c| c.slots) {
            slots.free = slots.free.checked_add(s.free)?;
            slots.total = slots.total.checked_add(s.total)?;
        }
        (slots.total > 0).then_some(slots)
    }

    pub fn fleet_capacity(&self) -> Capacity {
        let mut fleet = Capacity {
            cluster: "Fleet".into(),
            slots: self.slots(),
            ..Default::default()
        };
        let (mut active, mut used) = (0., 0.);
        for c in &self.capacity {
            if let Some(sm) = c.sm {
                active += sm * c.sm_devices as f64;
                fleet.sm_devices += c.sm_devices;
            }
            if let Some(hbm) = c.hbm {
                used += hbm * c.hbm_capacity;
                fleet.hbm_capacity += c.hbm_capacity;
            }
        }
        fleet.sm = (fleet.sm_devices > 0).then(|| active / fleet.sm_devices as f64);
        fleet.hbm = (fleet.hbm_capacity > 0.).then(|| used / fleet.hbm_capacity);
        fleet
    }

    pub fn pending_jobs(&self) -> Option<usize> {
        Some(self.pending.as_ref()?.jobs.len())
    }
}

// Each row represents one job. For a partially dispatched job, count only
// outstanding tasks and measure the age of the oldest one still waiting.
fn queue_snapshot<'a>(
    rows: impl IntoIterator<Item = &'a Wait>,
    cluster: Option<&str>,
    recent: bool,
) -> Option<Arc<Queue>> {
    let kind = if recent { "recent" } else { "pending" };
    let mut jobs = Vec::new();
    let mut expected = BTreeMap::new();
    let mut seen = BTreeMap::new();
    for row in rows
        .into_iter()
        .filter(|r| cluster.is_none_or(|c| c == r.cluster))
    {
        if row.kind == "heartbeat" {
            expected.insert(&row.cluster, row.tasks);
        } else if row.kind == kind {
            let tasks = seen.entry(&row.cluster).or_insert(0_i64);
            *tasks = tasks.checked_add(row.tasks)?;
            jobs.push(QueuedJob::from(row));
        }
    }
    // Never convert a missed heartbeat or incomplete join into an empty queue.
    if !recent
        && (expected.is_empty()
            || expected
                .iter()
                .any(|(k, n)| seen.get(k).copied().unwrap_or(0) != *n)
            || seen.keys().any(|k| !expected.contains_key(k)))
    {
        return None;
    }
    // Wait duration is observable. Scheduler dispatch order is not.
    jobs.sort_by(|a, b| {
        b.wait_ms.cmp(&a.wait_ms).then_with(|| {
            (&a.user, &a.name, &a.cluster, &a.band, a.gpus)
                .cmp(&(&b.user, &b.name, &b.cluster, &b.band, b.gpus))
        })
    });
    Some(Arc::new(Queue {
        bands: summarize(&jobs, false),
        users: summarize(&jobs, true),
        jobs,
    }))
}

// Each group inherits descending wait order, with unknown waits last.
fn summarize(jobs: &[QueuedJob], by_user: bool) -> Vec<QueueGroup> {
    let mut groups = BTreeMap::new();
    for job in jobs {
        let key = (job.band.as_str(), by_user.then_some(job.user.as_str()));
        groups.entry(key).or_insert_with(Vec::new).push(job);
    }
    let mut result = Vec::new();
    for ((band, user), jobs) in groups {
        // A missing wait makes the group's wait statistics incomplete.
        let last = jobs.len() - 1;
        let median = if jobs[last].wait_ms.is_some() {
            jobs[last / 2]
                .wait_ms
                .zip(jobs[jobs.len() / 2].wait_ms)
                .map(|(a, b)| a.midpoint(b))
        } else {
            None
        };
        result.push(QueueGroup {
            band: band.into(),
            user: user.map(str::to_owned),
            jobs: jobs.len(),
            gpus: jobs
                .iter()
                .try_fold(0_i64, |total, j| total.checked_add(j.gpus?)),
            median,
            oldest: median.and(jobs[0].wait_ms),
        });
    }
    result.sort_by_key(|g| (Reverse(columns::priority(&g.band)), Reverse(g.jobs)));
    result
}

// Recompute medians from individual jobs for each scope. An idle cluster
// still contributes a heartbeat and therefore remains selectable.
pub fn queue_views(rows: &[Wait]) -> Views {
    let mut by_cluster: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for row in rows {
        by_cluster.entry(&row.cluster).or_default().push(row);
    }
    fn queue<'a>(samples: impl Iterator<Item = &'a Wait> + Clone) -> Overview {
        Overview {
            pending: queue_snapshot(samples.clone(), None, false),
            recent: queue_snapshot(samples, None, true),
            ..Default::default()
        }
    }
    let mut views = Views::from([(None, queue(rows.iter()))]);
    for (name, samples) in by_cluster {
        views.insert(Some(name.clone()), queue(samples.iter().copied()));
    }
    views
}

pub fn add_capacity(views: &mut Views, capacity: Vec<Capacity>) {
    for c in &capacity {
        views
            .entry(Some(c.cluster.clone()))
            .or_default()
            .capacity
            .push(c.clone());
    }
    views.entry(None).or_default().capacity = capacity;
}

pub fn demo(tick: i64) -> Views {
    let mut capacity = vec![];
    let mut rows = vec![];
    let wave = tick.div_euclid(7);
    for (i, (name, free, total, sm, hbm)) in [
        ("demo-amber", 6, 84, 83., 87.),
        ("demo-blue", 4, 8, 19., 54.),
        ("demo-jade", 0, 12, 76., 62.),
    ]
    .into_iter()
    .enumerate()
    {
        capacity.push(Capacity {
            cluster: name.into(),
            slots: Some(Slots { free, total }),
            sm: Some(sm + 4. * (tick as f64 / 7. + i as f64).sin()),
            hbm: Some(hbm),
            sm_devices: total,
            hbm_capacity: total as f64 * 64.,
        });
        let mut pending = 0;
        for (n, (band, age)) in [
            ("production", 120),
            ("interactive", 18),
            ("batch", 540),
            ("scavenger", 2300),
        ]
        .into_iter()
        .enumerate()
        {
            for recent in [false, true] {
                let count = if recent {
                    3 + n
                } else {
                    (wave + i as i64 * 3 + n as i64 * 2).rem_euclid(5) as usize
                        + wave.rem_euclid(6).abs_diff(3) as usize
                };
                for k in 0..count {
                    if !recent {
                        pending += 1
                    }
                    rows.push(Wait {
                        cluster: name.into(),
                        kind: if recent { "recent" } else { "pending" }.into(),
                        job_id: Some(format!(
                            "/{}/{}-{}-{:02}",
                            ["ada", "kai", "sol"][k % 3],
                            ["train", "eval", "rollout", "index"][n],
                            i + 1,
                            k + 1
                        )),
                        band: Some(band.into()),
                        tasks: 1,
                        gpus: Some([6, 2, 3][i]),
                        wait_ms: Some(1000 * (age * (k as i64 + 1) + tick.rem_euclid(7))),
                    });
                }
            }
        }
        rows.push(Wait {
            cluster: name.into(),
            kind: "heartbeat".into(),
            job_id: None,
            tasks: pending,
            band: None,
            wait_ms: None,
            gpus: None,
        });
    }
    let mut views = queue_views(&rows);
    add_capacity(&mut views, capacity);
    views.entry(None).or_default().handoff = Some(2);
    views
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn fleet_weights_metrics_by_actual_coverage_independently_of_slots() {
        let mut overview = Overview::default();
        assert!(overview.fleet_capacity().sm.is_none());
        assert!(overview.fleet_capacity().hbm.is_none());
        overview.capacity = vec![
            Capacity {
                slots: Some(Slots { free: 2, total: 8 }),
                sm: Some(100.),
                sm_devices: 1,
                hbm: Some(0.),
                hbm_capacity: 300.,
                ..Default::default()
            },
            Capacity {
                slots: None,
                sm: Some(0.),
                sm_devices: 3,
                hbm: Some(80.),
                hbm_capacity: 100.,
                ..Default::default()
            },
            Capacity {
                slots: Some(Slots { free: 3, total: 10 }),
                ..Default::default()
            },
        ];
        let fleet = overview.fleet_capacity();
        assert_eq!(fleet.slots, Some(Slots { free: 5, total: 18 }));
        assert_eq!(fleet.sm, Some(25.));
        assert_eq!(fleet.hbm, Some(20.));
    }

    fn sample() -> Vec<Wait> {
        crate::data::decode(include_bytes!("../fixtures/queue.json")).unwrap()
    }

    #[test]
    fn weight_each_job_once_for_waits_but_sum_its_outstanding_gpu_requests() {
        let rows = sample();
        let current = queue_snapshot(&rows, None, false).unwrap();
        let b = &current.bands[0];
        assert_eq!(b.band, "batch");
        assert_eq!(
            (b.jobs, b.gpus, b.median, b.oldest),
            (2, Some(10), Some(160000), Some(300000))
        );
        let starts = queue_snapshot(&rows, Some("demo-amber"), true).unwrap();
        assert_eq!(starts.bands.len(), 1);
        assert_eq!(starts.bands[0].band, "interactive");
        assert_eq!(starts.bands[0].median, Some(5000));
        assert_eq!(starts.bands[0].gpus, Some(0));
    }

    #[test]
    fn queue_groups_preserve_submissions_paths_and_unknown_waits() {
        let mut rows = sample();
        let queue = queue_snapshot(&rows, None, false).unwrap();
        assert_eq!(queue.users.len(), 2);
        assert_eq!(queue.jobs[0].user, "kai");
        assert_eq!(queue.jobs[0].wait_ms, Some(300000));
        assert_eq!(queue.jobs[1].name, "train/eval");
        rows[1].job_id = rows[0].job_id.clone();
        let queue = queue_snapshot(&rows, None, false).unwrap();
        assert_eq!(queue.users.len(), 1);
        let group = &queue.users[0];
        assert_eq!(group.user.as_deref(), Some("ada"));
        assert_eq!(
            (group.jobs, group.gpus, group.median, group.oldest),
            (2, Some(10), Some(160000), Some(300000))
        );
        rows[1].job_id = None;
        rows[1].wait_ms = Some(-1);
        let queue = queue_snapshot(&rows, None, false).unwrap();
        assert_eq!(queue.jobs[1].name, "—");
        assert_eq!(queue.jobs[1].wait_ms, None);
        assert_eq!(queue.bands[0].median, None);
    }

    #[test]
    fn all_groupings_agree_for_each_cluster_and_time_window() {
        for (scope, view) in demo(0) {
            for q in [view.pending.unwrap(), view.recent.unwrap()] {
                assert!(
                    q.jobs
                        .iter()
                        .all(|j| scope.as_ref().is_none_or(|s| s == &j.cluster))
                );
                let gpus = q.jobs.iter().map(|j| j.gpus.unwrap()).sum::<i64>();
                for groups in [&q.users, &q.bands] {
                    assert_eq!(groups.iter().map(|g| g.jobs).sum::<usize>(), q.jobs.len());
                    assert_eq!(groups.iter().map(|g| g.gpus.unwrap()).sum::<i64>(), gpus);
                }
            }
        }
    }

    #[test]
    fn distinguish_an_idle_cluster_from_incomplete_data() {
        let mut rows = sample();
        rows.push(Wait {
            cluster: "idle".into(),
            kind: "heartbeat".into(),
            job_id: None,
            tasks: 0,
            band: None,
            gpus: None,
            wait_ms: None,
        });
        assert!(
            queue_snapshot(&rows, Some("idle"), false)
                .unwrap()
                .jobs
                .is_empty()
        );
        assert!(queue_snapshot(&rows, Some("absent"), false).is_none());
        let task = rows.iter_mut().find(|r| r.kind == "pending").unwrap();
        task.wait_ms = None;
        task.gpus = None;
        let b = &queue_snapshot(&rows, None, false).unwrap().bands[0];
        assert_eq!((b.median, b.oldest, b.gpus), (None, None, None));
        rows.retain(|r| r.tasks != 4);
        assert!(queue_snapshot(&rows, None, false).is_none());
        assert!(
            queue_snapshot(&rows, Some("idle"), false)
                .unwrap()
                .jobs
                .is_empty()
        );
        assert_eq!(queue_snapshot(&rows, None, true).unwrap().bands.len(), 1);
    }
}
