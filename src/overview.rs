//! Fleet summaries are scoped by cluster before the interactive job filter.
pub mod availability;
use crate::columns;
use serde::Deserialize;
use std::collections::BTreeMap;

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
    band: Option<String>,
    tasks: i64,
    gpus: Option<i64>,
    wait_ms: Option<i64>,
}

#[derive(Clone, Debug)]
pub struct Band {
    pub name: String,
    pub jobs: usize,
    pub gpus: Option<i64>,
    pub median: Option<i64>,
    pub oldest: Option<i64>,
}

pub type Views = BTreeMap<Option<String>, Overview>;

#[derive(Clone, Default)]
pub struct Overview {
    pub activity: String,
    pub capacity: Vec<Capacity>,
    pub capacity_incomplete: bool,
    pub pending: Option<Vec<Band>>,
    pub recent: Option<Vec<Band>>,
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
        Some(self.pending.as_ref()?.iter().map(|b| b.jobs).sum())
    }
}

// Each row represents one job. For a partially dispatched job, count only
// outstanding tasks and measure the age of the oldest one still waiting.
fn bands<'a>(
    rows: impl IntoIterator<Item = &'a Wait>,
    cluster: Option<&str>,
    recent: bool,
) -> Option<Vec<Band>> {
    let kind = if recent { "recent" } else { "pending" };
    let mut groups: BTreeMap<String, Vec<&Wait>> = BTreeMap::new();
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
            let name = row
                .band
                .as_deref()
                .unwrap_or("unknown")
                .trim_start_matches("PRIORITY_BAND_")
                .to_lowercase();
            groups.entry(name).or_default().push(row);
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
    let mut result = Vec::new();
    for (name, jobs) in groups {
        let mut ages: Vec<_> = jobs
            .iter()
            .filter_map(|j| j.wait_ms.filter(|v| *v >= 0))
            .collect();
        ages.sort_unstable();
        let median = (ages.len() == jobs.len()).then(|| {
            let mid = ages.len() / 2;
            ages[mid].midpoint(ages[(ages.len() - 1) / 2])
        });
        result.push(Band {
            name,
            jobs: jobs.len(),
            gpus: jobs
                .iter()
                .try_fold(0_i64, |total, j| total.checked_add(j.gpus?)),
            median,
            oldest: median.and_then(|_| ages.last().copied()),
        });
    }
    result.sort_by_key(|b| std::cmp::Reverse(columns::priority(&b.name)));
    Some(result)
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
            pending: bands(samples.clone(), None, false),
            recent: bands(samples, None, true),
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
        let current = bands(&rows, None, false).unwrap();
        let b = &current[0];
        assert_eq!(b.name, "batch");
        assert_eq!(
            (b.jobs, b.gpus, b.median, b.oldest),
            (2, Some(10), Some(160000), Some(300000))
        );
        let starts = bands(&rows, Some("demo-amber"), true).unwrap();
        assert_eq!(starts.len(), 1);
        assert_eq!(starts[0].name, "interactive");
        assert_eq!(starts[0].median, Some(5000));
        assert_eq!(starts[0].gpus, Some(0));
    }

    #[test]
    fn distinguish_an_idle_cluster_from_incomplete_data() {
        let mut rows = sample();
        rows.push(Wait {
            cluster: "idle".into(),
            kind: "heartbeat".into(),
            tasks: 0,
            band: None,
            gpus: None,
            wait_ms: None,
        });
        assert!(bands(&rows, Some("idle"), false).unwrap().is_empty());
        assert!(bands(&rows, Some("absent"), false).is_none());
        let task = rows.iter_mut().find(|r| r.kind == "pending").unwrap();
        task.wait_ms = None;
        task.gpus = None;
        let b = &bands(&rows, None, false).unwrap()[0];
        assert_eq!((b.median, b.oldest, b.gpus), (None, None, None));
        rows.retain(|r| r.tasks != 4);
        assert!(bands(&rows, None, false).is_none());
        assert!(bands(&rows, Some("idle"), false).unwrap().is_empty());
        assert_eq!(bands(&rows, None, true).unwrap().len(), 1);
    }
}
