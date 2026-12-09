use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use serde::Serialize;

use crate::probe::Eligible;

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    Explicit,
    Incumbent,
    SystemResolver,
}

#[derive(Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    NoReference,
    ReferenceOnly,
    RetainReference,
    ConfirmedGain,
    ReferenceUnreliable,
}

#[derive(Serialize)]
pub struct Pair {
    pub reference_mbps: Option<f64>,
    pub challenger_mbps: Option<f64>,
}

#[derive(Serialize)]
pub struct Selection {
    pub reference_ip: Option<IpAddr>,
    pub reference_source: Option<ReferenceSource>,
    pub challenger_ip: Option<IpAddr>,
    pub min_gain_percent: u16,
    pub median_paired_gain_percent: Option<f64>,
    pub decision: Decision,
    pub pairs: Vec<Pair>,
}

impl Selection {
    pub fn confirm(&mut self) -> bool {
        let required = self.pairs.len() / 2 + 1;
        let wins = self
            .pairs
            .iter()
            .filter(|pair| pair.challenger_mbps.is_some())
            .count();
        let healthy = self
            .pairs
            .iter()
            .filter(|pair| pair.reference_mbps.is_some())
            .count();
        let mut gains: Vec<_> = self
            .pairs
            .iter()
            .filter_map(|pair| Some((pair.challenger_mbps? / pair.reference_mbps? - 1.0) * 100.0))
            .collect();
        self.median_paired_gain_percent = median(&mut gains);

        if wins >= required && healthy < required {
            self.decision = Decision::ReferenceUnreliable;
            return true;
        }
        if gains.len() >= required
            && wins >= healthy
            && self
                .median_paired_gain_percent
                .is_some_and(|gain| gain >= f64::from(self.min_gain_percent))
        {
            self.decision = Decision::ConfirmedGain;
            return true;
        }
        self.decision = Decision::RetainReference;
        false
    }
}

pub fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable_by(f64::total_cmp);
    Some((values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.0)
}

pub fn shortlist(eligible: &[Eligible], reference: Option<usize>, limit: usize) -> Vec<usize> {
    let mut chosen: Vec<_> = reference.into_iter().collect();
    let mut locations = HashSet::new();
    let mut networks = HashSet::new();
    if let Some(index) = reference {
        locations.extend(eligible[index].colo.as_deref());
        networks.insert(network(eligible[index].tcp.ip));
    }
    for (index, route) in eligible.iter().enumerate() {
        if chosen.len() == limit {
            return chosen;
        }
        if Some(index) != reference
            && route
                .colo
                .as_deref()
                .is_some_and(|colo| locations.insert(colo))
        {
            chosen.push(index);
            networks.insert(network(route.tcp.ip));
        }
    }
    for (index, route) in eligible.iter().enumerate() {
        if chosen.len() == limit {
            return chosen;
        }
        if networks.insert(network(route.tcp.ip)) {
            chosen.push(index);
        }
    }
    for index in 0..eligible.len() {
        if chosen.len() == limit {
            break;
        }
        if !chosen.contains(&index) {
            chosen.push(index);
        }
    }
    chosen
}

fn network(ip: IpAddr) -> IpAddr {
    match ip {
        IpAddr::V4(ip) => Ipv4Addr::from(u32::from(ip) & !0xff).into(),
        IpAddr::V6(ip) => Ipv6Addr::from(u128::from(ip) & (u128::MAX << 80)).into(),
    }
}
