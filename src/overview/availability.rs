//! Small projections of ControllerService's Connect JSON responses.
use super::{Capacity, Slots};
use serde::Deserialize;
use std::collections::BTreeMap;

// Connect encodes int64 values as strings. Also accept JSON numbers.
#[derive(Deserialize)]
#[serde(untagged)]
enum Amount {
    Text(String),
    Number(u64),
}

impl Amount {
    fn value(&self) -> Option<u64> {
        match self {
            Self::Text(s) => s.parse().ok(),
            Self::Number(n) => Some(*n),
        }
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Availability {
    version: u32,
    observation_epoch_ms: Option<Amount>,
    amounts: BTreeMap<String, Amount>,
    total_amounts: BTreeMap<String, Amount>,
}

impl Availability {
    fn slots(&self, now: i64) -> Option<Slots> {
        // v2 and v3 both subtract only admitted work. An omitted free
        // amount is zero, but a missing denominator is never inferred.
        let observed = self.observation_epoch_ms.as_ref()?.value()?;
        if !matches!(self.version, 2 | 3)
            || observed.abs_diff(u64::try_from(now).ok()?) > 120_000
            || self
                .amounts
                .keys()
                .any(|k| !self.total_amounts.contains_key(k))
        {
            return None;
        }
        let mut slots = Slots::default();
        for (kind, total) in &self.total_amounts {
            let total = total.value()?;
            let free = self.amounts.get(kind).map_or(Some(0), Amount::value)?;
            if free > total {
                return None;
            }
            slots.free = slots.free.checked_add(free)?;
            slots.total = slots.total.checked_add(total)?;
        }
        Some(slots)
    }
}

#[derive(Deserialize)]
struct Attribute {
    #[serde(default)]
    values: Vec<String>,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
struct Backend {
    advertised_attributes: BTreeMap<String, Attribute>,
    availability: Availability,
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct Peer {
    peer_id: String,
    reachable: bool,
    backends: Vec<Backend>,
}

#[derive(Deserialize, Default)]
pub struct Peers {
    #[serde(default)]
    peers: Vec<Peer>,
}

impl Peers {
    pub fn names(&self) -> impl Iterator<Item = &str> {
        self.peers.iter().map(|p| p.peer_id.as_str())
    }

    pub fn add_hub(&mut self, name: &str, local: Peer) {
        self.peers.push(Peer {
            peer_id: name.into(),
            reachable: true,
            ..local
        });
    }

    pub fn capacity(&self, scope: Option<&str>, now: i64) -> Vec<Capacity> {
        let mut result = Vec::new();
        for peer in &self.peers {
            if scope.is_some_and(|c| c != peer.peer_id) {
                continue;
            }
            let mut gpu = peer
                .backends
                .iter()
                .filter(|b| {
                    b.advertised_attributes
                        .get("device-type")
                        .is_some_and(|a| a.values.iter().any(|v| v == "gpu"))
                })
                .peekable();
            if gpu.peek().is_none() {
                continue;
            }
            let slots = gpu.try_fold(Slots::default(), |acc, b| {
                if !peer.reachable || b.advertised_attributes["device-type"].values.len() != 1 {
                    return None;
                }
                let s = b.availability.slots(now)?;
                Some(Slots {
                    free: acc.free.checked_add(s.free)?,
                    total: acc.total.checked_add(s.total)?,
                })
            });
            result.push(Capacity {
                cluster: peer.peer_id.clone(),
                slots: slots.filter(|s| s.total != 0),
                ..Capacity::default()
            });
        }
        result
    }
}

#[derive(Deserialize, Default)]
#[serde(default, rename_all = "camelCase")]
pub struct PendingJobs {
    jobs: Vec<Job>,
    has_more: bool,
    total_count: usize,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Job {
    peer_status: Option<String>,
}

impl PendingJobs {
    pub fn handoff(&self) -> Option<usize> {
        if self.has_more || self.total_count != self.jobs.len() {
            return None;
        }
        Some(
            self.jobs
                .iter()
                .filter(|j| j.peer_status.as_deref() == Some("PEER_STATUS_PENDING_SCHEDULING"))
                .count(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn combine_gpu_backends_and_reject_stale_or_invalid_capacity() {
        let gpu = json!({
            "advertisedAttributes":{"device-type":{"values":["gpu"]}},
            "availability":{"version":3, "observationEpochMs":"123456",
                            "amounts":{"quartz":"3"}, "totalAmounts":{"quartz":"8","opal":2}}
        });
        let full = json!({
            "advertisedAttributes":{"device-type":{"values":["gpu"]}},
            "availability":{"version":2, "observationEpochMs":123456, "totalAmounts":{"opal":8}}
        });
        let mut peers: Peers = serde_json::from_value(json!({"peers":[
            {"peerId":"demo-blue","reachable":true,"backends":[gpu,full]},
            {"peerId":"demo-jade","backends":[gpu]}
        ]}))
        .unwrap();
        peers.add_hub(
            "hub",
            serde_json::from_value(json!({"backends":[full]})).unwrap(),
        );
        let rows = peers.capacity(None, 123456);
        assert_eq!(rows[0].slots, Some(Slots { free: 3, total: 18 }));
        assert_eq!(rows[1].slots, None);
        assert_eq!(rows[2].slots, Some(Slots { free: 0, total: 8 }));
        assert_eq!(peers.capacity(Some("hub"), 250000)[0].slots, None);
        for (key, value) in [
            ("version", json!(4)),
            ("totalAmounts", json!({})),
            ("amounts", json!({"quartz":"9"})),
            ("amounts", json!({"other":"2"})),
        ] {
            let mut broken = gpu.clone();
            broken["availability"][key] = value;
            let mut peers = Peers::default();
            peers.add_hub(
                "hub",
                serde_json::from_value(json!({"backends":[full,broken]})).unwrap(),
            );
            assert_eq!(peers.capacity(None, 123456)[0].slots, None);
        }
    }

    #[test]
    fn handoff_counts_only_unacknowledged_jobs_and_requires_complete_page() {
        let mut page: PendingJobs = serde_json::from_value(json!({
            "totalCount":4,"jobs":[{},
                {"peerStatus":"PEER_STATUS_PENDING_SCHEDULING"},
                {"peerStatus":"PEER_STATUS_ASSIGNED"},
                {"peerStatus":"PEER_STATUS_SYNCED"}]
        }))
        .unwrap();
        assert_eq!(page.handoff(), Some(1));
        page.has_more = true;
        assert_eq!(page.handoff(), None);
        assert_eq!(PendingJobs::default().handoff(), Some(0));
    }
}
