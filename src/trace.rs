//! Histories follow the job submission and the actual attempt or device.
//! The display label alone can be reused when the scheduler moves a task.
use crate::data::Job;
use std::collections::{HashMap, VecDeque};

pub const SAMPLES: usize = 180;
const MAX_GPU_GAP: usize = 8;

#[derive(Clone, Debug)]
pub struct Trace {
    pub id: String,
    pub label: String,
    pub value: Option<f64>,
    pub history: VecDeque<Option<f64>>,
}

impl Trace {
    pub fn new(id: String, label: String, value: Option<f64>) -> Self {
        Self {
            id,
            label,
            value,
            history: VecDeque::new(),
        }
    }
}

pub fn advance(previous: &mut [Job], jobs: &mut [Job]) {
    let mut old: HashMap<_, _> = previous
        .iter_mut()
        .map(|j| (j.key(), &mut j.traces))
        .collect();
    for job in jobs {
        let mut prior = HashMap::new();
        if let Some(series) = old.remove(&job.key()) {
            // A missing task or device can invalidate attribution for a whole
            // poll. Keep gaps visible until the same UUID and attempt return.
            for (current, previous) in job.traces.iter_mut().zip(series.iter()).skip(1) {
                if current.is_empty()
                    && job.gpus == Some(previous.len() as u64)
                    && previous.iter().any(|t| {
                        t.history
                            .iter()
                            .rev()
                            .take(MAX_GPU_GAP)
                            .any(Option::is_some)
                    })
                {
                    *current = previous
                        .iter()
                        .map(|t| Trace::new(t.id.clone(), t.label.clone(), None))
                        .collect();
                }
            }
            for item in series.iter_mut().flatten() {
                prior.insert(item.id.as_str(), std::mem::take(&mut item.history));
            }
        }
        for item in job.traces.iter_mut().flatten() {
            let mut samples = prior.remove(item.id.as_str()).unwrap_or_default();
            if samples.len() >= SAMPLES {
                samples.pop_front();
            }
            samples.push_back(item.value);
            item.history = samples;
        }
    }
}

// Offline only. A periodic slowdown on node 07 contrasts with its peers.
// Compute the table and summary graphs from the same samples as the grid.
pub fn simulate(job: &mut Job, tick: i64) {
    for (metric, traces) in job.traces.iter_mut().enumerate() {
        if traces.is_empty() {
            continue;
        }
        let mut total = 0.;
        for (index, trace) in traces.iter_mut().enumerate() {
            let Some(base) = trace.value else { continue };
            let t = tick as f64;
            let phase = index as f64 * 1.79;
            let ripple = (t * 0.39 + phase).sin() * 5. + (t * 1.65 + phase * 3.).sin() * 4.;
            let cycle = (tick + 11).rem_euclid(32);
            let utilization = if metric == 0 {
                if job.name == "pretrain" && index == 7 && cycle < 15 {
                    98. + ripple * 0.25
                } else {
                    base - 12. + 18. * (t * 0.16 + phase).sin() + 2. * ripple
                }
            } else if metric == 2 {
                base + 2. * (t * 0.08 + phase).cos() + ripple * 0.12
            } else if job.name == "pretrain" && trace.label == "07.2" && cycle < 15 {
                0.
            } else {
                let sync = if (tick + 9).rem_euclid(21) < 3 {
                    30.
                } else {
                    0.
                };
                base - 3. + ripple - sync + (t * 0.22 + phase).cos() * 5.
            };
            let value = utilization.clamp(0., 100.);
            trace.value = Some(value);
            total += value;
        }
        let mean = traces
            .iter()
            .all(|t| t.value.is_some())
            .then(|| total / traces.len() as f64);
        if metric == 0 {
            job.cpu = mean
        } else if metric == 1 {
            job.sm = mean
        } else {
            job.hbm = mean
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_history_keeps_bounded_gaps_and_never_crosses_allocations() {
        let poll = |prev: &mut [Job], id: Option<&str>| {
            let mut jobs = [Job {
                gpus: Some(1),
                ..Default::default()
            }];
            if let Some(id) = id {
                jobs[0].traces[1].push(Trace::new(id.into(), "00.1".into(), Some(32.)));
            }
            advance(prev, &mut jobs);
            jobs
        };
        let mut jobs = poll(&mut [], Some("gpu:uuid:1"));
        jobs = poll(&mut jobs, None);
        assert_eq!(jobs[0].traces[1][0].value, None);
        jobs = poll(&mut jobs, Some("gpu:uuid:1"));
        assert_eq!(jobs[0].traces[1][0].history, [Some(32.), None, Some(32.)]);
        jobs = poll(&mut jobs, Some("gpu:uuid:2"));
        assert_eq!(jobs[0].traces[1][0].history.len(), 1);
        for _ in 0..=MAX_GPU_GAP {
            jobs = poll(&mut jobs, None);
        }
        assert!(jobs[0].traces[1].is_empty());
    }
}
