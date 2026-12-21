//! Physical host totals are independent of the job filter. In focus mode
//! each host contributes once even when it runs several tasks from the job.
use crate::data::{DeviceSample, Job, Key, Node};
use serde::Deserialize;
use std::collections::{BTreeMap, HashMap};

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Telemetry {
    Gpu(DeviceSample),
    Host(HostSample),
}

#[derive(Deserialize)]
pub struct HostSample {
    server_ms: i64,
    cluster: String,
    node: String,
    ram_used: Option<f64>,
    ram_total: Option<f64>,
    disk_used: Option<f64>,
    disk_total: Option<f64>,
    rx: Option<f64>,
    tx: Option<f64>,
}

impl Telemetry {
    pub fn time(&self) -> Option<i64> {
        match self {
            Self::Gpu(d) => d.server_ms,
            Self::Host(h) => Some(h.server_ms),
        }
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Usage {
    pub used: f64,
    pub total: f64,
}
impl Usage {
    fn add(&mut self, used: Option<f64>, total: Option<f64>) {
        if let (Some(u), Some(t)) = (used, total)
            && t > 0.
            && u >= 0.
        {
            self.used += u;
            self.total += t;
        }
    }
    pub fn percent(self) -> Option<f64> {
        (self.total > 0.).then(|| 100. * self.used / self.total)
    }
}

#[derive(Default, Clone, Copy, Debug, PartialEq)]
pub struct Totals {
    // Requested task RAM, physical RAM, local disk, device memory.
    pub memory: [Usage; 4],
    // Physical interfaces RX/TX, then NVLink RX/TX in bytes per second.
    pub rates: [Option<f64>; 4],
}

impl Totals {
    fn merge(&mut self, host: &Self) {
        for (dest, src) in self.memory.iter_mut().zip(host.memory) {
            dest.add(Some(src.used), Some(src.total));
        }
        for (dest, src) in self.rates.iter_mut().zip(host.rates) {
            if let Some(rate) = src.filter(|v| *v >= 0.) {
                *dest.get_or_insert(0.) += rate;
            }
        }
    }
}

#[derive(Default, Clone, Debug, PartialEq)]
pub struct Sample {
    pub utilization: [Option<f64>; 3],
    pub totals: Totals,
}

// One history entry per successful metrics poll, shared across all scopes.
#[derive(Default, Clone, Debug, PartialEq)]
pub struct Frame {
    pub fleet: Sample,
    pub clusters: BTreeMap<String, Sample>,
    pub jobs: HashMap<Key, Sample>,
}

impl Frame {
    // Use the same physical readings as Capacity, including idle devices.
    // Keep a row with missing samples for peers without current telemetry.
    pub fn add_views(&mut self, views: &crate::overview::Views) {
        if let Some(view) = views.get(&None) {
            let fleet = view.fleet_capacity();
            self.fleet.utilization[1] = fleet.sm;
            self.fleet.utilization[2] = fleet.hbm;
        }
        for (name, view) in views {
            if let Some(name) = name {
                let cluster = self.clusters.entry(name.clone()).or_default();
                if let Some(c) = view.capacity.first() {
                    cluster.utilization[1] = c.sm;
                    cluster.utilization[2] = c.hbm;
                }
            }
        }
    }

    pub fn sample(&self, key: Option<&Key>, scope: Option<&str>) -> Option<&Sample> {
        match (key, scope) {
            (Some(job), _) => self.jobs.get(job),
            (None, Some(cluster)) => self.clusters.get(cluster),
            (None, None) => Some(&self.fleet),
        }
    }

    pub fn get(&self, key: Option<&Key>, scope: Option<&str>) -> Totals {
        self.sample(key, scope)
            .map(|s| s.totals)
            .unwrap_or_default()
    }
}

type Hosts = HashMap<(String, String), Totals>;

fn collect(jobs: &[Job], hosts: Hosts) -> Frame {
    let mut frame = Frame::default();
    for ((cluster, _), host) in &hosts {
        frame
            .clusters
            .entry(cluster.clone())
            .or_default()
            .totals
            .merge(host);
        frame.fleet.totals.merge(host);
    }
    let mut cpu: HashMap<&str, Usage> = HashMap::new();
    for j in jobs {
        let cluster = frame.clusters.entry(j.cluster.clone()).or_default();
        // Only include requests with a matching task sample. A partially
        // sampled job still contributes its measured tasks.
        if let Some(cores) = j.cores {
            let usage = cpu.entry(&j.cluster).or_default();
            for pct in j.task_traces.iter().filter_map(|task| task.value) {
                usage.add(Some(cores * pct / 100.), Some(cores));
            }
        }
        let mut totals = Totals::default();
        for node in &j.hosts {
            if let Some(host) = hosts.get(&(j.cluster.clone(), node.clone())) {
                totals.merge(host);
            }
        }
        if let (Some(pct), Some(gib)) = (j.mem, j.ram) {
            let total = gib * j.running as f64 * 1073741824.;
            let used = total * pct / 100.;
            totals.memory[0].add(Some(used), Some(total));
            frame.fleet.totals.memory[0].add(Some(used), Some(total));
            cluster.totals.memory[0].add(Some(used), Some(total));
        }
        frame.jobs.insert(
            j.key(),
            Sample {
                utilization: [j.cpu, j.sm, j.hbm],
                totals,
            },
        );
    }
    let mut fleet_cpu = Usage::default();
    for (cluster, usage) in cpu {
        if let Some(sample) = frame.clusters.get_mut(cluster) {
            sample.utilization[0] = usage.percent();
        }
        fleet_cpu.add(Some(usage.used), Some(usage.total));
    }
    frame.fleet.utilization[0] = fleet_cpu.percent();
    frame
}

pub fn assemble(jobs: &[Job], samples: Vec<HostSample>, nodes: &[Node]) -> Frame {
    let mut hosts = Hosts::new();
    for h in samples {
        let row = hosts.entry((h.cluster, h.node)).or_default();
        row.memory[1].add(h.ram_used, h.ram_total);
        row.memory[2].add(h.disk_used, h.disk_total);
        row.rates[0] = h.rx;
        row.rates[1] = h.tx;
    }
    for n in nodes {
        let row = hosts
            .entry((n.cluster.clone(), n.node.clone()))
            .or_default();
        row.memory[3].add(n.used, n.capacity);
        row.rates[2] = n.link_rx;
        row.rates[3] = n.link_tx;
    }
    collect(jobs, hosts)
}

pub fn demo(jobs: &[Job], tick: i64) -> Frame {
    let mut hosts = Hosts::new();
    for (i, j) in jobs.iter().enumerate() {
        for (n, node) in j.hosts.iter().enumerate() {
            let t = tick as f64;
            let x = t * 0.2 + i as f64 + n as f64 * 0.05;
            let gib = 1073741824.;
            let host = hosts.entry((j.cluster.clone(), node.clone())).or_default();
            host.memory[1] = Usage {
                used: (150. + 32. * (x * 0.4).sin()) * gib,
                total: 256. * gib,
            };
            host.memory[2] = Usage {
                used: (600. + 90. * (x * 0.2).cos()) * gib,
                total: 2048. * gib,
            };
            host.rates[0] = Some((2. + x.sin() + 0.5 * (t * 1.4).cos()) * gib);
            host.rates[1] = Some((1.5 + x.cos() + 0.3 * (t * 1.6).sin()) * gib);
            if let Some(p) = j.hbm {
                let total = j.gpus.unwrap_or_default() as f64 * 64. * gib / j.hosts.len() as f64;
                host.memory[3] = Usage {
                    used: total * p / 100.,
                    total,
                };
                let per_node = j.gpu_traces.len() / j.hosts.len();
                let devices = &j.gpu_traces[n * per_node..(n + 1) * per_node];
                for direction in 0..2 {
                    host.rates[2 + direction] =
                        devices.iter().map(|d| d.value.link[direction]).sum();
                }
            }
        }
    }
    collect(jobs, hosts)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cluster_cpu_weights_measured_tasks_by_request() {
        let job = |cluster: &str, cores, readings: &[Option<f64>]| Job {
            cluster: cluster.into(),
            cores,
            task_traces: readings
                .iter()
                .map(|&value| crate::trace::Trace::new(String::new(), String::new(), value))
                .collect(),
            ..Job::default()
        };
        let frame = collect(
            &[
                job("a", Some(1.), &[Some(100.), None]),
                job("a", Some(3.), &[Some(0.)]),
                job("a", None, &[Some(100.)]),
                job("b", Some(3.), &[Some(150.), Some(100.)]),
                job("c", Some(4.), &[None]),
            ],
            Hosts::default(),
        );
        assert_eq!(frame.clusters["a"].utilization[0], Some(25.));
        assert_eq!(frame.clusters["b"].utilization[0], Some(125.));
        assert_eq!(frame.clusters["c"].utilization[0], None);
        assert_eq!(frame.fleet.utilization[0], Some(85.));
    }

    #[test]
    fn mixed_samples_keep_hosts_distinct_from_gpus_and_respect_cluster_scope() {
        // Two hosts in one cluster, a reused hostname in another. The second
        // host's NIC counters reset or changed source and its disk size is zero.
        let rows: Vec<Telemetry> =
            crate::data::decode(include_bytes!("../fixtures/telemetry.json")).unwrap();
        let mut hosts = vec![];
        let mut devices = vec![];
        for row in rows {
            match row {
                Telemetry::Gpu(d) => devices.push(d),
                Telemetry::Host(h) => hosts.push(h),
            }
        }
        let nodes = crate::data::group_devices(devices);
        assert_eq!(nodes.len(), 1);
        let job = Job {
            cluster: "demo-blue".into(),
            hosts: vec!["h1".into()],
            running: 2,
            ram: Some(4.),
            mem: Some(75.),
            ..Job::default()
        };
        let f = assemble(std::slice::from_ref(&job), hosts, &nodes);
        let focus = f.get(Some(&job.key()), None);
        assert_eq!(focus.memory[1].percent(), Some(30.));
        assert_eq!(f.fleet.totals.memory[0].used, 6. * 1073741824.);
        assert_eq!(f.fleet.totals.memory[1].percent(), Some(50.));
        assert_eq!(f.fleet.totals.memory[2].percent(), Some(50.));
        assert_eq!(f.fleet.totals.memory[3].percent(), Some(25.));
        assert_eq!(
            f.fleet.totals.rates,
            [Some(40.), Some(30.), Some(30.), Some(50.)]
        );
        assert_eq!(focus.rates, f.get(None, Some("demo-blue")).rates);
        assert_eq!(
            f.get(None, Some("demo-jade")).rates,
            [Some(20.), Some(20.), None, None]
        );
        assert_eq!(f.get(None, Some("absent")).rates, [None; 4]);
    }

    #[test]
    fn shared_hosts_count_once_and_absent_readings_remain_unknown() {
        let jobs: Vec<_> = (0..2)
            .map(|i| Job {
                id: i.to_string(),
                cluster: "demo".into(),
                hosts: vec!["shared".into()],
                running: 1,
                mem: Some(25.),
                ram: Some(4.),
                ..Job::default()
            })
            .collect();
        let host = HostSample {
            server_ms: 1,
            cluster: "demo".into(),
            node: "shared".into(),
            ram_used: None,
            ram_total: Some(100.),
            disk_used: None,
            disk_total: None,
            rx: Some(0.),
            tx: Some(10.),
        };
        let f = assemble(&jobs, vec![host], &[]);
        assert_eq!(f.fleet.totals.rates, [Some(0.), Some(10.), None, None]);
        assert_eq!(f.fleet.totals.memory[0].total, 8. * 1073741824.);
        assert_eq!(f.fleet.totals.memory[1].percent(), None);
        assert_eq!(f.get(Some(&jobs[0].key()), None).rates[1], Some(10.));
        assert_eq!(
            f.get(Some(&Key("demo".into(), "0".into(), 1)), None).rates[1],
            None
        );
    }
}
