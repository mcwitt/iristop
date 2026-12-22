use crate::trace::{Gpu, Trace};
use std::{
    collections::{BTreeMap, BTreeSet, HashMap},
    io::Cursor,
};

use anyhow::{Context, Result, ensure};
use arrow_ipc::reader::StreamReader;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::{Deserialize, de::DeserializeOwned};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Response {
    arrow_ipc: String,
    #[serde(default)]
    row_count: Option<String>,
}

// Connect JSON carries an Arrow stream. Convert one batch at a time so the
// typed projection stays independent of Arrow integer and string widths.
pub fn decode<T: DeserializeOwned>(bytes: &[u8]) -> Result<Vec<T>> {
    let wire: Response =
        serde_json::from_slice(bytes).context("expected StatsService.Query JSON")?;
    let reader = StreamReader::try_new(Cursor::new(STANDARD.decode(wire.arrow_ipc)?), None)?;
    let mut rows = Vec::new();
    for batch in reader {
        let mut writer = arrow_json::ArrayWriter::new(Vec::new());
        writer.write(&batch?)?;
        writer.finish()?;
        rows.extend(serde_json::from_slice::<Vec<T>>(&writer.into_inner())?);
    }
    if let Some(count) = wire.row_count {
        ensure!(
            count.parse::<usize>()? == rows.len(),
            "incomplete Arrow response"
        );
    }
    Ok(rows)
}

pub struct Update {
    pub views: crate::overview::Views,
    pub resources: crate::resources::Frame,
    pub jobs: Vec<Job>,
}

#[derive(Clone, Debug, Default)]
pub struct Job {
    pub task_traces: Vec<Trace<Option<f64>>>,
    pub gpu_traces: Vec<Trace<Gpu>>,
    pub hosts: Vec<String>,
    pub id: String,
    pub name: String,
    pub user: String,
    pub cluster: String,
    pub parent: String,
    pub band: String,
    pub device: String,
    pub state: String,
    pub backend: String,
    pub category: String,
    pub submitted: i64,
    pub elapsed: Option<u64>,
    pub retries: Option<u64>,
    pub nodes: Option<u64>,
    pub gpus: Option<u64>,
    // GPU readings cover all devices on the job's hosts, including unallocated ones.
    pub shared_gpus: bool,
    pub tasks: u64,
    pub running: u64,
    pub cpu: Option<f64>,
    pub sm: Option<f64>,
    pub busy: Option<f64>,
    pub mem: Option<f64>,
    pub hbm: Option<f64>,
    pub copy: Option<f64>,
    pub peak: Option<f64>,
    pub cores: Option<f64>,
    pub ram: Option<f64>,
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct Key(pub String, pub String, pub i64);
impl Job {
    pub fn key(&self) -> Key {
        Key(self.cluster.clone(), self.id.clone(), self.submitted)
    }
}

#[derive(Deserialize, Debug)]
pub struct Placement {
    cluster: String,
    job_id: String,
    submitted: i64,
    name: String,
    user_id: String,
    parent_job_id: Option<String>,
    backend_id: String,
    state: String,
    started: Option<i64>,
    num_tasks: u64,
    priority_band: Option<String>,
    accelerator_kind: Option<String>,
    accelerator_type: Option<String>,
    accelerators_per_task: Option<u64>,
    res_cpu_millicores: Option<f64>,
    res_memory_bytes: Option<f64>,
    category: Option<String>,
    task_id: Option<String>,
    attempt_id: Option<u64>,
    task_state: Option<String>,
    node: Option<String>,
    attempt_start: Option<i64>,
}

#[derive(Deserialize)]
pub struct Sample {
    pub server_ms: Option<i64>,
    cluster: String,
    task_id: String,
    attempt_id: u64,
    sampled: i64,
    cpu_millicores: Option<f64>,
    memory_mb: Option<f64>,
    memory_peak_mb: Option<f64>,
}

#[derive(Deserialize)]
pub struct DeviceSample {
    pub server_ms: Option<i64>,
    cluster: String,
    node: String,
    device: String,
    link_rx: Option<f64>,
    link_tx: Option<f64>,
    gpu_index: Option<String>,
    sampled: i64,
    sm: Option<f64>,
    busy: Option<f64>,
    pub used: Option<f64>,
    pub capacity: Option<f64>,
    copy: Option<f64>,
}

#[derive(Deserialize)]
pub struct Node {
    #[serde(skip)]
    readings: Vec<DeviceSample>,
    pub cluster: String,
    pub node: String,
    pub link_rx: Option<f64>,
    pub link_tx: Option<f64>,
    devices: u64,
    sampled: i64,
    sm: Option<f64>,
    busy: Option<f64>,
    pub used: Option<f64>,
    pub capacity: Option<f64>,
    copy: Option<f64>,
}

// The single telemetry query returns one row per UUID. Keep the device
// samples for focus, and require full coverage for each node aggregate.
pub fn group_devices(rows: Vec<DeviceSample>) -> Vec<Node> {
    let mut groups = BTreeMap::new();
    for row in rows {
        groups
            .entry((row.cluster.clone(), row.node.clone()))
            .or_insert_with(Vec::new)
            .push(row);
    }
    groups
        .into_iter()
        .map(|((cluster, node), mut readings)| {
            readings.sort_by_key(|d| d.gpu_index.as_ref().and_then(|s| s.parse::<u32>().ok()));
            let devices = readings.len() as u64;
            let total = |field: fn(&DeviceSample) -> Option<f64>| {
                readings.iter().map(field).sum::<Option<f64>>()
            };
            Node {
                cluster,
                node,
                devices,
                sampled: readings.iter().map(|d| d.sampled).min().unwrap(),
                link_rx: total(|d| d.link_rx),
                link_tx: total(|d| d.link_tx),
                sm: total(|d| d.sm).map(|v| v / devices as f64),
                busy: total(|d| d.busy).map(|v| v / devices as f64),
                copy: total(|d| d.copy).map(|v| v / devices as f64),
                used: total(|d| d.used),
                capacity: total(|d| d.capacity),
                readings,
            }
        })
        .collect()
}

const GIB: f64 = 1073741824.0;
fn percent(value: f64, total: Option<f64>) -> Option<f64> {
    total.filter(|t| *t > 0.).map(|t| 100. * value / t)
}

/// Hardware coverage is independent of the set of jobs and includes idle GPUs.
pub fn fleet_sm(nodes: &[Node], cluster: Option<&str>, now: i64) -> Option<(u64, f64)> {
    let mut count = 0;
    let mut busy = 0.;
    for node in nodes {
        if cluster.is_none_or(|s| s == node.cluster)
            && now - node.sampled <= 120_000
            && let Some(sm) = node.sm
        {
            count += node.devices;
            busy += sm * node.devices as f64;
        }
    }
    if count == 0 {
        None
    } else {
        Some((count, busy / count as f64))
    }
}

/// Use all reporting nodes, even for clusters with no capacity heartbeat.
pub fn add_telemetry(
    capacity: &mut Vec<crate::overview::Capacity>,
    nodes: &[Node],
    scope: Option<&str>,
    now: i64,
) {
    let mut hbm = BTreeMap::new();
    for n in nodes
        .iter()
        .filter(|n| scope.is_none_or(|s| s == n.cluster) && now - n.sampled <= 120_000)
    {
        let totals = hbm.entry(&n.cluster).or_insert((0., 0.));
        if let (Some(used), Some(total)) = (n.used, n.capacity)
            && total > 0.
        {
            totals.0 += used;
            totals.1 += total;
        }
    }
    for (cluster, (used, total)) in hbm {
        let i = capacity
            .iter()
            .position(|c| &c.cluster == cluster)
            .unwrap_or_else(|| {
                capacity.push(crate::overview::Capacity {
                    cluster: cluster.clone(),
                    ..Default::default()
                });
                capacity.len() - 1
            });
        let sm = fleet_sm(nodes, Some(cluster), now);
        capacity[i].sm = sm.map(|(_, sm)| sm);
        capacity[i].sm_devices = sm.map_or(0, |(n, _)| n);
        capacity[i].hbm = percent(used, Some(total));
        capacity[i].hbm_capacity = total;
    }
    capacity.sort_by(|a, b| a.cluster.cmp(&b.cluster));
}

pub fn assemble(
    placements: &[Placement],
    samples: &[Sample],
    nodes: &[Node],
    now: i64,
) -> Vec<Job> {
    let usage: HashMap<_, _> = samples
        .iter()
        .map(|s| ((s.cluster.as_str(), s.task_id.as_str(), s.attempt_id), s))
        .collect();
    let hardware: HashMap<_, _> = nodes
        .iter()
        .map(|n| ((n.cluster.as_str(), n.node.as_str()), n))
        .collect();
    let mut groups = BTreeMap::new();
    let mut claims = HashMap::new();
    for p in placements {
        if p.task_state.as_deref() == Some("TASK_STATE_RUNNING")
            && p.accelerator_kind.as_deref() == Some("gpu")
            && let Some(node) = p.node.as_deref()
        {
            *claims.entry((p.cluster.as_str(), node)).or_insert(0u64) +=
                p.accelerators_per_task.unwrap_or(0);
        }
        groups
            .entry((&p.cluster, &p.job_id, p.submitted))
            .or_insert_with(Vec::new)
            .push(p);
    }
    // A reused job name has a new submission time. Never attach readings from
    // the last run or from a different cluster, including for child jobs.
    groups
        .into_values()
        .map(|rows| {
            let p = rows[0];
            let is_gpu = p.accelerator_kind.as_deref() == Some("gpu");
            let device = match p.accelerator_kind.as_deref() {
                Some(kind) => format!(
                    "{} {}",
                    kind.to_uppercase(),
                    p.accelerator_type.as_deref().unwrap_or("any")
                ),
                None if p.accelerators_per_task.is_some() => "CPU".into(),
                None => String::new(),
            };
            let mut active: Vec<_> = rows
                .iter()
                .copied()
                .filter(|r| r.task_state.as_deref() == Some("TASK_STATE_RUNNING"))
                .collect();
            let task_index = |r: &Placement| {
                r.task_id
                    .as_deref()?
                    .rsplit('/')
                    .next()?
                    .parse::<u64>()
                    .ok()
            };
            active.sort_by_key(|r| task_index(r));
            let running = active.len() as u64;
            let complete =
                rows.len() as u64 == p.num_tasks && rows.iter().all(|r| r.attempt_id.is_some());
            let mut machines = BTreeSet::new();
            let has_nodes = active.iter().all(|r| match r.node.as_deref() {
                Some(n) if !n.is_empty() => {
                    machines.insert(n);
                    true
                }
                _ => false,
            });
            let sample = |r: &Placement| {
                let s = usage.get(&(p.cluster.as_str(), r.task_id.as_deref()?, r.attempt_id?))?;
                (s.sampled >= r.attempt_start? && now - s.sampled <= 120_000).then_some(*s)
            };
            let measured: Option<Vec<_>> = active.iter().map(|r| sample(r)).collect();
            let mut job = Job {
                id: p.job_id.clone(),
                name: p.name.clone(),
                user: p.user_id.clone(),
                cluster: p.cluster.clone(),
                parent: p.parent_job_id.clone().unwrap_or_default(),
                backend: p.backend_id.clone(),
                state: p.state.trim_start_matches("JOB_STATE_").to_lowercase(),
                category: p.category.clone().unwrap_or_default(),
                band: p
                    .priority_band
                    .as_deref()
                    .unwrap_or_default()
                    .trim_start_matches("PRIORITY_BAND_")
                    .to_lowercase(),
                device,
                submitted: p.submitted,
                elapsed: p.started.map(|t| (now - t).max(0) as u64 / 1000),
                retries: complete.then(|| rows.iter().filter_map(|r| r.attempt_id).sum()),
                tasks: p.num_tasks,
                running,
                nodes: has_nodes.then_some(machines.len() as u64),
                hosts: if has_nodes {
                    machines.iter().map(|&n| n.to_owned()).collect()
                } else {
                    vec![]
                },
                gpus: p
                    .accelerators_per_task
                    .map(|n| if is_gpu { n * running } else { 0 }),
                cores: p.res_cpu_millicores.map(|n| n / 1000.),
                ram: p.res_memory_bytes.map(|n| n / GIB),
                ..Default::default()
            };
            for r in &active {
                if let (Some(index), Some(attempt)) = (task_index(r), r.attempt_id) {
                    let cpu =
                        sample(r).and_then(|s| percent(s.cpu_millicores?, p.res_cpu_millicores));
                    job.task_traces.push(Trace::new(
                        format!("cpu:{index}:{attempt}"),
                        format!("{index:02}"),
                        cpu,
                    ));
                }
            }
            let fresh = measured.is_some();
            if let Some(stats) = measured.filter(|s| !s.is_empty()) {
                let total = |field: fn(&Sample) -> Option<f64>| {
                    stats.iter().map(|s| field(s)).sum::<Option<f64>>()
                };
                job.cpu = total(|s| s.cpu_millicores)
                    .and_then(|v| percent(v, p.res_cpu_millicores.map(|n| n * running as f64)));
                job.mem = total(|s| s.memory_mb)
                    .and_then(|v| percent(v / 1024., job.ram.map(|n| n * running as f64)));
                job.peak = total(|s| s.memory_peak_mb).map(|v| v / 1024.);
            }
            // DCGM has no task-to-device mapping. Use every GPU on each host,
            // and flag the whole result if any host is only partly allocated
            // to this job. Conflicting claims and stale samples still fail closed.
            if is_gpu && has_nodes && fresh && running > 0 {
                let mut allocation = HashMap::new();
                // Number nodes in order of the first running task on each.
                for r in &active {
                    let ordinal = allocation.len();
                    let entry = allocation
                        .entry(r.node.as_deref().unwrap())
                        .or_insert((0, 0, ordinal));
                    entry.0 += p.accelerators_per_task.unwrap_or_default();
                    entry.1 = entry.1.max(r.attempt_start.unwrap_or(i64::MAX));
                }
                let readings: Option<Vec<_>> = allocation
                    .iter()
                    .map(|(&name, &(count, start, _))| {
                        let key = (p.cluster.as_str(), name);
                        let n = hardware.get(&key)?;
                        (count > 0
                            && *claims.get(&key)? <= n.devices
                            && n.sampled >= start
                            && now - n.sampled <= 120_000)
                            .then_some(*n)
                    })
                    .collect();
                if let Some(mut g) = readings {
                    job.shared_gpus = g.iter().any(|n| allocation[n.node.as_str()].0 < n.devices);
                    g.sort_by_key(|n| allocation[n.node.as_str()].2);
                    for (ordinal, n) in g.iter().enumerate() {
                        let start = allocation[n.node.as_str()].1;
                        for gpu in &n.readings {
                            if let Some(index) =
                                gpu.gpu_index.as_deref().and_then(|s| s.parse::<u32>().ok())
                            {
                                job.gpu_traces.push(Trace::new(
                                    format!("gpu:{}:{start}", gpu.device),
                                    format!("{ordinal:02}.{index}"),
                                    Gpu {
                                        sm: gpu.sm,
                                        hbm: gpu.used.and_then(|u| percent(u, gpu.capacity)),
                                        link: [gpu.link_rx, gpu.link_tx]
                                            .map(|rate| rate.filter(|v| v.is_finite() && *v >= 0.)),
                                    },
                                ));
                            }
                        }
                    }
                    let weighted = |metric: fn(&Node) -> Option<f64>| {
                        let sum: Option<f64> =
                            g.iter().map(|n| Some(metric(n)? * n.devices as f64)).sum();
                        sum.map(|v| v / g.iter().map(|n| n.devices).sum::<u64>() as f64)
                    };
                    job.sm = weighted(|n| n.sm);
                    job.busy = weighted(|n| n.busy);
                    job.copy = weighted(|n| n.copy);
                    let used: Option<f64> = g.iter().map(|n| n.used).sum();
                    job.hbm = used.and_then(|u| percent(u, g.iter().map(|n| n.capacity).sum()));
                }
            }
            job
        })
        .collect()
}

pub const DEMO_NOW: i64 = 1_800_000_000_000;
pub fn demo() -> Result<Vec<Job>> {
    let mut jobs = assemble(
        &decode(include_bytes!("../fixtures/jobs.json"))?,
        &decode(include_bytes!("../fixtures/tasks.json"))?,
        &decode(include_bytes!("../fixtures/nodes.json"))?,
        DEMO_NOW,
    );
    for j in &mut jobs {
        if let (Some(gpus), Some(nodes), Some(sm)) = (j.gpus, j.nodes, j.sm)
            && nodes > 0
        {
            for node in 0..nodes {
                for gpu in 0..gpus / nodes {
                    let label = format!("{node:02}.{gpu}");
                    j.gpu_traces.push(Trace::new(
                        format!("demo:{label}"),
                        label,
                        Gpu {
                            sm: Some(sm),
                            hbm: j.hbm,
                            ..Default::default()
                        },
                    ));
                }
            }
        }
    }
    Ok(jobs)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn individual_gpus_are_sorted_and_shared_hosts_include_every_device() {
        let mut placements: Vec<Placement> =
            decode(include_bytes!("../fixtures/jobs.json")).unwrap();
        let samples: Vec<Sample> = decode(include_bytes!("../fixtures/tasks.json")).unwrap();
        placements.truncate(1);
        let p = &mut placements[0];
        p.num_tasks = 1;
        p.accelerators_per_task = Some(4);
        let rows = (0..4)
            .rev()
            .map(|i| DeviceSample {
                cluster: p.cluster.clone(),
                node: p.node.clone().unwrap(),
                device: format!("uuid-{i}"),
                gpu_index: Some(i.to_string()),
                server_ms: Some(DEMO_NOW),
                sampled: DEMO_NOW,
                busy: Some(95.),
                link_rx: Some(i as f64),
                link_tx: (i != 1).then_some(10. + i as f64),
                sm: Some(if i == 2 { 0. } else { 80. }),
                copy: None,
                used: Some(2.),
                capacity: Some(8.),
            })
            .collect();
        let nodes = group_devices(rows);
        let job = assemble(&placements, &samples, &nodes, DEMO_NOW).remove(0);
        assert!(!job.shared_gpus);
        assert_eq!(job.sm, Some(60.));
        assert_eq!(job.busy, Some(95.));
        assert_eq!(job.hbm, Some(25.));
        assert_eq!(job.gpu_traces[2].value.hbm, Some(25.));
        assert_eq!(job.gpu_traces[2].label, "00.2");
        assert_eq!(job.gpu_traces[2].value.sm, Some(0.));
        assert_eq!(job.gpu_traces[2].value.link, [Some(2.), Some(12.)]);
        assert_eq!(job.gpu_traces[1].value.link, [Some(1.), None]);
        assert_eq!(job.gpu_traces[0].value.link, [Some(0.), Some(10.)]);
        placements[0].accelerators_per_task = Some(2);
        let shared = assemble(&placements, &samples, &nodes, DEMO_NOW).remove(0);
        assert!(shared.shared_gpus);
        assert_eq!(shared.gpus, Some(2));
        assert_eq!(shared.gpu_traces.len(), 4);
        assert_eq!(
            (shared.sm, shared.hbm, shared.busy),
            (job.sm, job.hbm, job.busy)
        );
        assert_eq!(shared.gpu_traces[3].value.link, [Some(3.), Some(13.)]);
        assert_eq!(shared.copy, None);
    }

    #[test]
    fn fleet_uses_device_weighting_and_limits_coverage() {
        let nodes: Vec<Node> = decode(include_bytes!("../fixtures/nodes.json")).unwrap();
        let (count, sm) = fleet_sm(&nodes, Some("demo-amber"), DEMO_NOW).unwrap();
        assert_eq!(count, 72);
        assert!((sm - (60. * 96. + 12. * 48.) / 72.).abs() < 0.001);
        let mut capacity = vec![];
        add_telemetry(&mut capacity, &nodes, Some("demo-amber"), DEMO_NOW);
        assert_eq!(capacity.len(), 1);
        assert_eq!(capacity[0].slots, None);
        assert_eq!(capacity[0].sm, Some(sm));
        assert!(capacity[0].hbm.is_some());
        assert_eq!(fleet_sm(&nodes, None, DEMO_NOW + 125_000), None);
    }

    #[test]
    fn recorded_connect_responses() {
        // Recorded Arrow schemas, rebuilt with fictional rows.
        let job = decode::<Placement>(include_bytes!("../fixtures/recorded-job.json"))
            .unwrap()
            .remove(0);
        assert_eq!(job.priority_band.as_deref(), Some("PRIORITY_BAND_BATCH"));
        assert_eq!(job.accelerators_per_task, Some(6));
        assert_eq!(job.parent_job_id, None);
        assert_eq!(job.attempt_id, Some(0));
        let sample = decode::<Sample>(include_bytes!("../fixtures/recorded-task.json"))
            .unwrap()
            .remove(0);
        assert_eq!(sample.sampled, 1020000);
        assert_eq!(sample.memory_mb, Some(2048.));
        let gpu = decode::<DeviceSample>(include_bytes!("../fixtures/recorded-node.json"))
            .unwrap()
            .remove(0);
        assert_eq!(gpu.device, "demo-gpu");
        assert_eq!(gpu.gpu_index.as_deref(), Some("1"));
        assert_eq!(gpu.sm, Some(25.));
        assert_eq!(gpu.busy, Some(75.));
        assert_eq!(gpu.capacity, Some(24. * GIB));
        assert!(gpu.server_ms.unwrap() >= gpu.sampled);
    }

    #[test]
    fn rejects_corruption_and_truncation() {
        assert!(decode::<Node>(br#"{"arrowIpc":"invalid!"}"#).is_err());
        let mut bad: serde_json::Value =
            serde_json::from_slice(include_bytes!("../fixtures/recorded-job.json")).unwrap();
        bad["rowCount"] = "2".into();
        assert!(decode::<Placement>(&serde_json::to_vec(&bad).unwrap()).is_err());
    }

    #[test]
    fn task_totals_and_missing_data() {
        let jobs = demo().unwrap();
        let job = jobs.iter().find(|j| j.name == "pretrain").unwrap();
        assert_eq!(
            (job.nodes, job.gpus, job.retries),
            (Some(10), Some(60), Some(2))
        );
        assert_eq!((job.sm, job.cpu), (Some(96.), Some(64.)));
        assert!((job.mem.unwrap() - 51.).abs() < 0.01);
        assert!((job.hbm.unwrap() - 91.).abs() < 0.01);
        let cpu = jobs.iter().find(|j| j.device == "CPU").unwrap();
        assert_eq!((cpu.sm, cpu.hbm, cpu.gpus), (None, None, Some(0)));
        let waiting = jobs.iter().find(|j| j.state == "pending").unwrap();
        assert_eq!(
            (waiting.elapsed, waiting.nodes, waiting.cpu),
            (None, Some(0), None)
        );
    }

    #[test]
    fn stale_or_ambiguous_measurements_are_not_attributed() {
        let mut jobs: Vec<Placement> = decode(include_bytes!("../fixtures/jobs.json")).unwrap();
        let mut tasks: Vec<Sample> = decode(include_bytes!("../fixtures/tasks.json")).unwrap();
        let mut nodes: Vec<Node> = decode(include_bytes!("../fixtures/nodes.json")).unwrap();
        let first = |j: &[Placement], t: &[Sample], n: &[Node], now| {
            assemble(j, t, n, now)
                .into_iter()
                .find(|j| j.name == "pretrain")
                .unwrap()
        };
        let stale = first(&jobs, &tasks, &nodes, DEMO_NOW + 121_000);
        assert_eq!((stale.sm, stale.cpu, stale.hbm), (None, None, None));
        nodes[0].devices = 8;
        let shared = first(&jobs, &tasks, &nodes, DEMO_NOW);
        assert!(shared.shared_gpus);
        assert_eq!((shared.sm, shared.cpu), (Some(96.), Some(64.)));
        jobs[10].node = jobs[0].node.clone();
        jobs[10].accelerators_per_task = Some(2);
        let shared = first(&jobs, &tasks, &nodes, DEMO_NOW);
        assert!(shared.shared_gpus);
        assert_eq!(shared.sm, Some(96.));
        nodes[0].sampled = DEMO_NOW - 121_000;
        assert!(first(&jobs, &tasks, &nodes, DEMO_NOW).sm.is_none());
        nodes[0].sampled = DEMO_NOW;
        nodes[0].devices = 6;
        assert!(first(&jobs, &tasks, &nodes, DEMO_NOW).sm.is_none());
        tasks[0].sampled = jobs[0].attempt_start.unwrap() - 1;
        assert!(first(&jobs, &tasks, &nodes, DEMO_NOW).cpu.is_none());
        tasks[0].sampled = DEMO_NOW;
        tasks[0].attempt_id += 1;
        assert!(first(&jobs, &tasks, &nodes, DEMO_NOW).mem.is_none());
        tasks[0].attempt_id -= 1;
        tasks[0].cluster = "other".into();
        assert!(first(&jobs, &tasks, &nodes, DEMO_NOW).cpu.is_none());
    }
}
