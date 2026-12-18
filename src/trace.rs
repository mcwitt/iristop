//! Histories follow the job submission and the actual attempt or device.
//! The display label alone can be reused when the scheduler moves a task.
use crate::data::Job;
use std::collections::{HashMap, VecDeque};

pub const SAMPLES: usize = 180;
const MAX_GPU_GAP: usize = 8;

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Gpu {
    pub sm: Option<f64>,
    pub hbm: Option<f64>,
    // NVLink bytes per second in receive, transmit order.
    pub link: [Option<f64>; 2],
}

#[derive(Clone, Debug)]
pub struct Trace<T> {
    pub id: String,
    pub label: String,
    pub value: T,
    pub history: VecDeque<T>,
}

impl<T> Trace<T> {
    pub fn new(id: String, label: String, value: T) -> Self {
        Self {
            id,
            label,
            value,
            history: VecDeque::new(),
        }
    }
}

fn append<T: Copy>(previous: &mut [Trace<T>], current: &mut [Trace<T>]) {
    let mut prior: HashMap<_, _> = previous
        .iter_mut()
        .map(|item| (item.id.as_str(), std::mem::take(&mut item.history)))
        .collect();
    for item in current {
        let mut samples = prior.remove(item.id.as_str()).unwrap_or_default();
        if samples.len() >= SAMPLES {
            samples.pop_front();
        }
        samples.push_back(item.value);
        item.history = samples;
    }
}

pub fn advance(previous: &mut [Job], jobs: &mut [Job]) {
    let mut old: HashMap<_, _> = previous.iter_mut().map(|j| (j.key(), j)).collect();
    for job in jobs {
        let (tasks, gpus) = match old.remove(&job.key()) {
            Some(prev) => (
                prev.task_traces.as_mut_slice(),
                prev.gpu_traces.as_mut_slice(),
            ),
            None => (&mut [][..], &mut [][..]),
        };
        // Preserve labels through brief gaps in whole-node attribution.
        if job.gpu_traces.is_empty()
            && job.gpus == Some(gpus.len() as u64)
            && gpus.iter().any(|t| {
                t.history
                    .iter()
                    .rev()
                    .take(MAX_GPU_GAP)
                    .any(|v| *v != Gpu::default())
            })
        {
            job.gpu_traces = gpus
                .iter()
                .map(|t| Trace::new(t.id.clone(), t.label.clone(), Gpu::default()))
                .collect();
        }
        append(tasks, &mut job.task_traces);
        append(gpus, &mut job.gpu_traces);
    }
}

// Offline only. A periodic slowdown on node 07 contrasts with its peers.
// Compute the table and summary graphs from the same samples as the grid.
pub fn simulate(job: &mut Job, tick: i64) {
    let t = tick as f64;
    let phase = |index: usize| index as f64 * 1.79;
    let ripple = |p: f64| (t * 0.39 + p).sin() * 5. + (t * 1.65 + p * 3.).sin() * 4.;
    let stall = job.name == "pretrain" && (tick + 11).rem_euclid(32) < 15;
    for (index, trace) in job.task_traces.iter_mut().enumerate() {
        let p = phase(index);
        trace.value = trace.value.map(|base| {
            if stall && index == 7 {
                98. + ripple(p) * 0.25
            } else {
                base - 12. + 18. * (t * 0.16 + p).sin() + 2. * ripple(p)
            }
            .clamp(0., 100.)
        });
    }
    for (index, trace) in job.gpu_traces.iter_mut().enumerate() {
        let p = phase(index);
        let paused = stall && trace.label == "07.2";
        let sync = if (tick + 9).rem_euclid(21) < 3 {
            30.
        } else {
            0.
        };
        let v = &mut trace.value;
        v.sm = v.sm.map(|base| {
            if paused {
                0.
            } else {
                (base - 3. + ripple(p) - sync + (t * 0.22 + p).cos() * 5.).clamp(0., 100.)
            }
        });
        v.hbm = v
            .hbm
            .map(|base| (base + 2. * (t * 0.08 + p).cos() + ripple(p) * 0.12).clamp(0., 100.));
        let scale = if paused { 0. } else { 1073741824. };
        v.link = [
            Some((5. + 3. * (t * 0.2 + p).cos()) * scale),
            Some((4. + 2. * (t * 0.23 + p).sin()) * scale),
        ];
    }
    if !job.task_traces.is_empty() {
        job.cpu = job
            .task_traces
            .iter()
            .map(|t| t.value)
            .sum::<Option<f64>>()
            .map(|s| s / job.task_traces.len() as f64);
    }
    if !job.gpu_traces.is_empty() {
        let mean = |field: fn(Gpu) -> Option<f64>| {
            job.gpu_traces
                .iter()
                .map(|t| field(t.value))
                .sum::<Option<f64>>()
                .map(|s| s / job.gpu_traces.len() as f64)
        };
        job.sm = mean(|v| v.sm);
        job.hbm = mean(|v| v.hbm);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_history_keeps_bounded_gaps_and_never_crosses_allocations() {
        let sample = Gpu {
            sm: Some(32.),
            hbm: Some(80.),
            link: [Some(42.), None],
        };
        let poll = |prev: &mut [Job], id: Option<&str>| {
            let mut jobs = [Job {
                gpus: Some(1),
                ..Default::default()
            }];
            if let Some(id) = id {
                jobs[0]
                    .gpu_traces
                    .push(Trace::new(id.into(), "00.1".into(), sample));
            }
            advance(prev, &mut jobs);
            jobs
        };
        let mut jobs = poll(&mut [], Some("gpu:uuid:1"));
        jobs = poll(&mut jobs, None);
        assert_eq!(jobs[0].gpu_traces[0].value, Gpu::default());
        jobs = poll(&mut jobs, Some("gpu:uuid:1"));
        assert_eq!(
            jobs[0].gpu_traces[0].history,
            [sample, Gpu::default(), sample]
        );
        jobs = poll(&mut jobs, Some("gpu:uuid:2"));
        assert_eq!(jobs[0].gpu_traces[0].history.len(), 1);
        for _ in 0..=MAX_GPU_GAP {
            jobs = poll(&mut jobs, None);
        }
        assert!(jobs[0].gpu_traces.is_empty());
    }
}
