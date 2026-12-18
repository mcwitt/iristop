//! Read-only Finelog queries and controller list calls. The same
//! validated HTTPS origin scopes the credential helper and the request.
//! The cluster filter, column choices and search text never reach SQL.
use crate::data::{self, Job, Placement, Sample};
use crate::overview::{
    self, Overview, Wait,
    availability::{Peers, PendingJobs},
};
use crate::resources::{self, Telemetry};
use anyhow::{Context, Result, bail, ensure};
use reqwest::{
    blocking::Client,
    header::{HeaderMap, HeaderValue},
    redirect::Policy,
};
use serde::de::DeserializeOwned;
use std::{
    io::Read,
    process::{Command, Stdio},
    sync::mpsc::{self, Receiver},
    thread,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

const QUERY_PATH: &str = "/proxy/system.log-server/finelog.stats.StatsService/Query";
const INVENTORY: &str = include_str!("sql/jobs.sql");
const TASKS: &str = include_str!("sql/tasks.sql");
const NODES: &str = include_str!("sql/nodes.sql");
const QUEUE: &str = include_str!("sql/queue.sql");
const PEERS: &str = "/iris.cluster.ControllerService/ListPeers";
const BACKENDS: &str = "/iris.cluster.ControllerService/ListBackends";
const PENDING: &str = "/iris.cluster.ControllerService/ListJobs";
const LOGIN: &str = "Iris login unavailable. Refresh your login or use --demo";
const MAX_RESPONSE: u64 = 64 * 1024 * 1024;

pub struct Hub {
    origin: String,
    cluster: String,
}

impl Hub {
    pub fn new(host: &str, cluster: &str) -> Result<Self> {
        // Require a DNS hostname. Never accept userinfo, a port, a URL
        // path, or a query string from a configuration file.
        ensure!(
            host.len() <= 253
                && host.contains('.')
                && host.split('.').all(|part| {
                    (1..=63).contains(&part.len())
                        && !part.starts_with('-')
                        && !part.ends_with('-')
                        && part.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
                }),
            "hub_host must be a DNS hostname"
        );
        let origin = format!("https://{}", host.to_ascii_lowercase());
        ensure!(
            reqwest::Url::parse(&origin)?.domain().is_some(),
            "hub_host must be a DNS hostname"
        );
        // The hub label is the only substitution in the SELECTs.
        // No SQL metacharacters, quotes or escapes can enter the literal.
        ensure!(
            (1..=128).contains(&cluster.len())
                && cluster
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')),
            "hub_cluster must contain only ASCII letters, digits, dots, dashes and underscores"
        );
        Ok(Self {
            origin,
            cluster: cluster.into(),
        })
    }

    fn sql(&self, template: &'static str) -> String {
        template.replace("__HUB_CLUSTER__", &self.cluster)
    }
}

fn credentials(hub: &Hub) -> Result<HeaderMap> {
    let mut child = Command::new("cloudflared")
        .args(["access", "token"])
        .arg(format!("-app={}", hub.origin))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .context("cannot start cloudflared")?;
    let started = Instant::now();
    while child.try_wait()?.is_none() {
        if started.elapsed() > Duration::from_secs(30) {
            let _ = child.kill();
            let _ = child.wait();
            bail!("cloudflared timed out");
        }
        thread::sleep(Duration::from_millis(40));
    }
    let output = child.wait_with_output()?;
    let token = output.stdout.trim_ascii();
    ensure!(output.status.success() && !token.is_empty(), LOGIN);
    let mut auth = HeaderValue::from_bytes(token).context("invalid Cloudflare response")?;
    auth.set_sensitive(true);
    let mut headers = HeaderMap::new();
    headers.insert("cf-access-token", auth);
    headers.insert("connect-protocol-version", HeaderValue::from_static("1"));
    Ok(headers)
}

fn post(
    client: &Client,
    hub: &Hub,
    auth: &HeaderMap,
    path: &'static str,
    body: &serde_json::Value,
) -> Result<Vec<u8>> {
    let response = client
        .post(format!("{}{path}", hub.origin))
        .headers(auth.clone())
        .json(body)
        .timeout(Duration::from_secs(if path == QUERY_PATH { 32 } else { 8 }))
        .send()?;
    let status = response.status();
    ensure!(
        !status.is_redirection() && !matches!(status.as_u16(), 401 | 403),
        LOGIN
    );
    ensure!(status.is_success(), "Iris returned {status}");
    let mut bytes = vec![];
    response.take(MAX_RESPONSE + 1).read_to_end(&mut bytes)?;
    ensure!(
        bytes.len() as u64 <= MAX_RESPONSE,
        "Iris response too large"
    );
    Ok(bytes)
}

fn query<T: DeserializeOwned>(
    client: &Client,
    hub: &Hub,
    auth: &HeaderMap,
    sql: &'static str,
) -> Result<Vec<T>> {
    let bytes = post(
        client,
        hub,
        auth,
        QUERY_PATH,
        &serde_json::json!({"sql":hub.sql(sql)}),
    )?;
    let rows = data::decode(&bytes)?;
    ensure!(rows.len() <= 50_000, "query exceeded 50,000 rows");
    Ok(rows)
}

// Keep the extra reads off the fast metrics path. Independent failures
// leave their own fields unknown without losing the job view.
struct Summaries {
    at: Instant,
    peers: Peers,
    overview: Overview,
}

impl Summaries {
    fn fetch(client: &Client, hub: &Hub, auth: &HeaderMap, scope: Option<&str>) -> Self {
        let rpc = |path, body| post(client, hub, auth, path, &body).ok();
        let mut overview = Overview::default();
        let mut peers = Peers::default();
        if scope != Some(hub.cluster.as_str()) {
            if let Some(remote) = rpc(PEERS, serde_json::json!({}))
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            {
                peers = remote;
            } else {
                overview.capacity_incomplete = true;
            }
        }
        if scope.is_none_or(|s| s == hub.cluster) {
            if let Some(local) = rpc(BACKENDS, serde_json::json!({}))
                .and_then(|bytes| serde_json::from_slice(&bytes).ok())
            {
                peers.add_hub(&hub.cluster, local);
            } else {
                overview.capacity_incomplete = true;
            }
        }
        if scope.is_none() {
            overview.handoff = rpc(
                PENDING,
                serde_json::json!({"query":{"stateFilter":"pending","limit":500}}),
            )
            .and_then(|bytes| serde_json::from_slice::<PendingJobs>(&bytes).ok())
            .and_then(|jobs| jobs.handoff());
        }
        if let Ok(waits) = query::<Wait>(client, hub, auth, QUEUE) {
            overview.pending = overview::bands(&waits, scope, false);
            overview.recent = overview::bands(&waits, scope, true);
        }
        Self {
            at: Instant::now(),
            peers,
            overview,
        }
    }
}

#[derive(Default)]
struct Monitor {
    client: Option<Client>,
    summaries: Option<Summaries>,
    cached: Option<(Instant, Vec<Placement>)>,
}

pub struct Frame {
    pub overview: Overview,
    pub resources: resources::Frame,
    pub jobs: Vec<Job>,
    pub status: String,
}

impl Monitor {
    fn refresh(&mut self, hub: &Hub, cluster: Option<&str>) -> Result<Frame> {
        let auth = credentials(hub)?;
        if self.client.is_none() {
            self.client = Some(
                Client::builder()
                    .user_agent("iristop/0.1")
                    .redirect(Policy::none())
                    .connect_timeout(Duration::from_secs(8))
                    .timeout(Duration::from_secs(32))
                    .build()?,
            );
        }
        let client = self.client.as_ref().unwrap();
        if self
            .cached
            .as_ref()
            .is_none_or(|(at, _)| at.elapsed() >= Duration::from_secs(90))
        {
            let jobs = query(client, hub, &auth, INVENTORY).context("job inventory")?;
            self.cached = Some((Instant::now(), jobs));
        }
        if self
            .summaries
            .as_ref()
            .is_none_or(|s| s.at.elapsed() >= Duration::from_secs(60))
        {
            self.summaries = Some(Summaries::fetch(client, hub, &auth, cluster));
        }
        let (at, placements) = self.cached.as_ref().unwrap();
        let usage = query::<Sample>(client, hub, &auth, TASKS).context("task samples")?;
        let devices = query::<Telemetry>(client, hub, &auth, NODES).context("node samples")?;
        // Compare Finelog timestamps on the hub's clock. Local time only
        // affects elapsed times if neither metrics query returned any rows.
        let now = match devices
            .first()
            .and_then(Telemetry::time)
            .or_else(|| usage.first().and_then(|s| s.server_ms))
        {
            Some(ms) => ms,
            None => SystemTime::now().duration_since(UNIX_EPOCH)?.as_millis() as i64,
        };
        let mut hosts = vec![];
        let mut gpus = vec![];
        for row in devices {
            match row {
                Telemetry::Gpu(gpu) => gpus.push(gpu),
                Telemetry::Host(host) => hosts.push(host),
            }
        }
        let hardware = data::group_devices(gpus);
        let mut jobs = data::assemble(placements, &usage, &hardware, now);
        jobs.retain(|j| cluster.is_none_or(|s| s == j.cluster));
        let devices: u64 = jobs.iter().filter_map(|j| j.gpus).sum();
        let busy = data::fleet_sm(&hardware, cluster, now)
            .map(|(n, pct)| format!("SM {pct:.0}% across {n} reporting GPUs"))
            .unwrap_or_else(|| "SM unavailable".into());
        let status = format!(
            "LIVE  ·  {}  ·  {busy}  ·  {devices} allocated  ·  inventory age at poll {}s",
            cluster.unwrap_or("All clusters"),
            at.elapsed().as_secs()
        );
        let summaries = self.summaries.as_ref().unwrap();
        let mut overview = summaries.overview.clone();
        overview.fetched = Some(summaries.at);
        overview.capacity = summaries.peers.capacity(cluster, now);
        data::add_telemetry(&mut overview.capacity, &hardware, cluster, now);
        Ok(Frame {
            resources: resources::assemble(&jobs, cluster, hosts, &hardware),
            jobs,
            status,
            overview,
        })
    }
}

pub fn snapshot(hub: &Hub, cluster: Option<&str>) -> Result<Frame> {
    Monitor::default().refresh(hub, cluster)
}

pub struct Poller {
    pub frames: Receiver<Result<Frame>>,
    pub intervals: mpsc::Sender<Duration>,
}

fn poll_delay(interval: Duration, failures: u32) -> Duration {
    // The shortest live interval is 10s, so five doublings reach the cap.
    (interval * (1 << failures.min(5))).min(interval.max(Duration::from_secs(300)))
}

fn wait_for_poll(changes: &Receiver<Duration>, interval: &mut Duration, failures: u32) -> bool {
    // Recompute the deadline from the last poll, not from the keypress.
    let finished = Instant::now();
    loop {
        let remaining = poll_delay(*interval, failures).saturating_sub(finished.elapsed());
        match changes.recv_timeout(remaining) {
            Ok(next) => *interval = next,
            Err(mpsc::RecvTimeoutError::Timeout) => return true,
            Err(mpsc::RecvTimeoutError::Disconnected) => return false,
        }
    }
}

pub fn start(hub: Hub, cluster: Option<String>, mut interval: Duration) -> Poller {
    let (tx, frames) = mpsc::sync_channel(1);
    let (intervals, changes) = mpsc::channel();
    thread::spawn(move || {
        let mut monitor = Monitor::default();
        let mut failures = 0u32;
        loop {
            let update = monitor.refresh(&hub, cluster.as_deref());
            failures = if update.is_ok() {
                0
            } else {
                failures.saturating_add(1)
            };
            if tx.send(update).is_err() || !wait_for_poll(&changes, &mut interval, failures) {
                break;
            }
        }
    });
    Poller { frames, intervals }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rescheduling_preserves_backoff_and_respects_long_intervals() {
        let seconds = Duration::from_secs;
        assert_eq!(poll_delay(seconds(15), 0), seconds(15));
        assert_eq!(poll_delay(seconds(15), 2), seconds(60));
        assert_eq!(poll_delay(seconds(10), 100), seconds(300));
        assert_eq!(poll_delay(seconds(600), 1), seconds(600));
    }

    #[test]
    fn pending_timer_accepts_changes_and_stops_on_disconnect() {
        let (tx, rx) = mpsc::channel();
        let mut interval = Duration::from_millis(200);
        tx.send(Duration::from_millis(400)).unwrap();
        tx.send(Duration::from_millis(1)).unwrap();
        assert!(wait_for_poll(&rx, &mut interval, 0));
        assert_eq!(interval, Duration::from_millis(1));
        drop(tx);
        assert!(!wait_for_poll(&rx, &mut interval, 0));
    }

    #[test]
    fn hub_is_a_single_https_origin_with_a_safe_sql_label() {
        let hub = Hub::new("Dashboard.Example.org", "test_hub-1").unwrap();
        assert_eq!(hub.origin, "https://dashboard.example.org");
        for template in [INVENTORY, TASKS, NODES, QUEUE] {
            assert!(hub.sql(template).contains("'test_hub-1'"));
        }
        for invalid in [
            "",
            "https://example.org",
            "a.b:443",
            "a.b/x",
            "a@b.c",
            "a.b?x",
            "a.b#x",
            "127.0.0.1",
            "a..b",
            "a.b\n",
        ] {
            assert!(Hub::new(invalid, "demo").is_err());
        }
        for invalid in ["", "one'two", "a;b", "a b", "x\\y"] {
            assert!(Hub::new("dashboard.example.org", invalid).is_err());
        }
    }
}
