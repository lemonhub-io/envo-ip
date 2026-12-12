use std::{
    collections::{BTreeMap, HashMap, HashSet},
    fs::{self, File},
    io::{self, Read},
    net::{IpAddr, Ipv4Addr},
    path::{Path, PathBuf},
    time::Duration,
};

use anyhow::{Context, Result, ensure};
use serde::{Deserialize, Serialize};

use crate::{
    probe::{Eligible, TcpSample},
    region::Focus,
    report::{Screening, save_snapshot},
    sample::ipv4_subnet,
};

const FRESHNESS_SECS: u64 = 24 * 60 * 60;
const RETENTION_SECS: u64 = 7 * FRESHNESS_SECS;
const MAX_HISTORY_BYTES: u64 = 8 * 1024 * 1024;

pub struct History {
    path: PathBuf,
    state: Snapshot,
    dirty: bool,
}

#[derive(Deserialize, Serialize)]
struct Snapshot {
    version: u8,
    origin: String,
    subnets: BTreeMap<u32, Subnet>,
}

#[derive(Default, Deserialize, Serialize)]
struct Subnet {
    probed_at: u64,
    tcp: Health,
    https_at: u64,
    https: Health,
    #[serde(default)]
    verified_at: u64,
    verified_ip: Option<Ipv4Addr>,
    colo: Option<String>,
}

#[derive(Default, Deserialize, Serialize)]
struct Health {
    samples: u8,
    replies: u8,
    latency_us: u64,
}

impl Health {
    fn record(&mut self, reply: Option<Duration>) {
        let was_reachable = self.replies != 0;
        self.samples = self.samples.saturating_add(1).min(8);
        self.replies = (self.replies << 1) | u8::from(reply.is_some());
        if let Some(latency) = reply {
            let us = latency.as_micros() as u64;
            self.latency_us = if was_reachable {
                self.latency_us.saturating_mul(3).saturating_add(us) / 4
            } else {
                us
            };
        }
    }

    fn cost(&self) -> Option<f64> {
        let replies = self.replies.count_ones();
        (replies > 0).then(|| self.latency_us as f64 * f64::from(self.samples) / f64::from(replies))
    }
}

impl History {
    pub fn open(path: PathBuf, origin: &str, output: Option<&Path>) -> Result<Self> {
        if let Some(output) = output {
            ensure!(
                resolved_path(output)? != resolved_path(&path)?,
                "history and report must use different files"
            );
        }
        let read = || -> Result<Option<Snapshot>> {
            match fs::metadata(&path) {
                Ok(metadata) => ensure!(metadata.is_file(), "history must be a regular file"),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            }
            let mut file = match File::open(&path) {
                Ok(file) => file,
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(None),
                Err(error) => return Err(error.into()),
            };
            let mut contents = Vec::new();
            (&mut file)
                .take(MAX_HISTORY_BYTES + 1)
                .read_to_end(&mut contents)?;
            ensure!(
                contents.len() as u64 <= MAX_HISTORY_BYTES,
                "history snapshot is too large"
            );
            let snapshot: Snapshot = serde_json::from_slice(&contents)?;
            ensure!(snapshot.version == 1, "unsupported history version");
            Ok(Some(snapshot))
        };
        let state = read()
            .with_context(|| format!("reading route history {}", path.display()))?
            .filter(|snapshot| snapshot.origin == origin)
            .unwrap_or_else(|| Snapshot {
                version: 1,
                origin: origin.to_owned(),
                subnets: BTreeMap::new(),
            });
        Ok(Self {
            path,
            state,
            dirty: false,
        })
    }

    pub fn sidecar(output: &Path) -> PathBuf {
        let mut path = output.as_os_str().to_owned();
        path.push(".routes.json");
        path.into()
    }

    pub fn has_recent_routes(&self, now: u64) -> bool {
        self.state
            .subnets
            .values()
            .any(|subnet| fresh(subnet.probed_at, now) && subnet.tcp.replies != 0)
    }

    pub fn save(&mut self, now: u64) -> Result<()> {
        if self.dirty {
            self.state
                .subnets
                .retain(|_, subnet| now.saturating_sub(subnet.probed_at) <= RETENTION_SECS);
            save_snapshot(&self.path, |file| {
                Ok(serde_json::to_writer(file, &self.state)?)
            })?;
            self.dirty = false;
        }
        Ok(())
    }

    pub fn record_tcp(&mut self, ip: IpAddr, reply: Option<&TcpSample>, now: u64) {
        if let Some(key) = ipv4_subnet(ip) {
            let subnet = self.state.subnets.entry(key).or_default();
            if !fresh(subnet.probed_at, now) {
                subnet.tcp = Health::default();
            }
            subnet.probed_at = now;
            subnet.tcp.record(reply.map(|sample| sample.median));
            self.dirty = true;
        }
    }

    pub fn record_https(&mut self, ip: IpAddr, reply: Option<&Eligible>, now: u64) {
        if let IpAddr::V4(ipv4) = ip {
            let subnet = self.state.subnets.entry(u32::from(ipv4) >> 8).or_default();
            if !fresh(subnet.https_at, now) {
                subnet.https = Health::default();
                subnet.verified_ip = None;
                subnet.colo = None;
            }
            subnet.https_at = now;
            subnet.https.record(reply.map(|sample| sample.ttfb));
            if let Some(reply) = reply {
                subnet.verified_at = now;
                subnet.verified_ip = Some(ipv4);
                subnet.colo.clone_from(&reply.colo);
            } else if subnet.verified_ip == Some(ipv4) {
                subnet.verified_ip = None;
            }
            self.dirty = true;
        }
    }

    pub fn verified_recently(&self, ip: IpAddr, now: u64) -> bool {
        if let IpAddr::V4(ip) = ip
            && let Some(subnet) = self.state.subnets.get(&(u32::from(ip) >> 8))
        {
            subnet.verified_ip == Some(ip) && fresh(subnet.verified_at, now)
        } else {
            false
        }
    }

    pub fn prioritize(
        &self,
        ips: &[IpAddr],
        seeds: usize,
        budget: usize,
        now: u64,
        focus: Focus,
        in_scope: impl Fn(&IpAddr) -> bool,
    ) -> (Vec<IpAddr>, Screening) {
        let mut colo_costs: HashMap<&str, Vec<f64>> = HashMap::new();
        for subnet in self.state.subnets.values() {
            if let Some((colo, cost)) = subnet.colo.as_deref().zip(subnet.tcp.cost())
                && fresh(subnet.verified_at, now)
                && fresh(subnet.probed_at, now)
                && subnet.verified_ip.is_some()
            {
                colo_costs.entry(colo).or_default().push(cost);
            }
        }
        let colo_costs: HashMap<_, _> = colo_costs
            .into_iter()
            .filter_map(|(colo, mut costs)| Some((colo, crate::selection::median(&mut costs)?)))
            .collect();

        let budget = budget.min(ips.len());
        let seeds = seeds.min(budget);
        let mut ranks = Vec::new();
        for (index, &ip) in ips.iter().enumerate().skip(seeds) {
            let Some(subnet) = ipv4_subnet(ip).and_then(|key| self.state.subnets.get(&key)) else {
                continue;
            };
            if !fresh(subnet.probed_at, now) {
                continue;
            }
            if let Some(cost) = subnet.tcp.cost() {
                let verified = fresh(subnet.https_at, now);
                let observed = (fresh(subnet.verified_at, now) && subnet.verified_ip.is_some())
                    .then(|| subnet.colo.as_deref())
                    .flatten();
                let pop = observed.and_then(|colo| colo_costs.get(colo)).copied();
                let mut cost = (3.0 * cost + pop.unwrap_or(cost)) / 4.0;
                if verified && subnet.https.replies == 0 {
                    // A reachable socket is less useful when the target has repeatedly failed TLS or HTTP.
                    cost += f64::from(subnet.https.samples) * 100_000.0;
                }
                let representative = subnet
                    .verified_ip
                    .map(IpAddr::V4)
                    .filter(|previous| {
                        fresh(subnet.verified_at, now)
                            && ipv4_subnet(*previous) == ipv4_subnet(ip)
                            && in_scope(previous)
                    })
                    .unwrap_or(ip);
                ranks.push((index, representative, cost, focus.tier(observed)));
            }
        }
        ranks.sort_unstable_by(|a, b| {
            a.3.cmp(&b.3)
                .then_with(|| a.2.total_cmp(&b.2))
                .then_with(|| a.0.cmp(&b.0))
        });

        let open = budget - seeds;
        let priority_budget = open - open.div_ceil(4);
        let priority: Vec<_> = ranks.into_iter().take(priority_budget).collect();
        let used: HashSet<_> = priority.iter().map(|&(index, _, _, _)| index).collect();
        let mut chosen = ips[..seeds].to_vec();
        chosen.extend(
            priority
                .iter()
                .map(|&(_, representative, _, _)| representative),
        );
        let mut exploration: Vec<_> = ips
            .iter()
            .copied()
            .enumerate()
            .skip(seeds)
            .filter(|(index, _)| !used.contains(index))
            .collect();
        exploration.sort_by_key(|&(_, ip)| {
            ipv4_subnet(ip)
                .and_then(|key| self.state.subnets.get(&key))
                .map_or(0, |subnet| subnet.probed_at)
        });
        let explored = budget - chosen.len();
        chosen.extend(exploration.into_iter().take(explored).map(|(_, ip)| ip));
        let screening = Screening {
            mode: "history",
            available_subnets: ips
                .iter()
                .filter_map(|&ip| ipv4_subnet(ip))
                .collect::<HashSet<_>>()
                .len(),
            prioritized: priority.len(),
            explored,
            skipped: ips.len() - chosen.len(),
        };
        (chosen, screening)
    }
}

fn fresh(at: u64, now: u64) -> bool {
    at != 0 && at <= now && now - at <= FRESHNESS_SECS
}

fn resolved_path(path: &Path) -> Result<PathBuf> {
    if let Ok(path) = fs::canonicalize(path) {
        return Ok(path);
    }
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    Ok(fs::canonicalize(parent)?.join(path.file_name().context("missing snapshot filename")?))
}
