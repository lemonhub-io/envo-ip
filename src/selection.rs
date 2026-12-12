use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use serde::Serialize;

use crate::probe::{Eligible, TcpSample};

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ReferenceSource {
    Explicit,
    Incumbent,
    SystemResolver,
}

#[derive(Clone, Copy, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    NoReference,
    ReferenceOnly,
    RetainReference,
    ConfirmedGain,
    ReferenceUnreliable,
}

impl Decision {
    fn switches(self) -> bool {
        matches!(self, Self::ConfirmedGain | Self::ReferenceUnreliable)
    }
}

#[derive(Clone, Copy, Serialize)]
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
    pub comparisons: Vec<Comparison>,
}

impl Selection {
    pub fn choose(&mut self, comparisons: Vec<Comparison>) -> Option<IpAddr> {
        self.comparisons = comparisons;
        let best = self.comparisons.iter().max_by(|left, right| {
            left.decision
                .switches()
                .cmp(&right.decision.switches())
                .then_with(|| left.challenger_successes.cmp(&right.challenger_successes))
                .then_with(|| left.ranking_gain().total_cmp(&right.ranking_gain()))
                .then_with(|| {
                    left.median_challenger_mbps
                        .unwrap_or_default()
                        .total_cmp(&right.median_challenger_mbps.unwrap_or_default())
                })
        })?;
        self.challenger_ip = Some(best.challenger_ip);
        self.median_paired_gain_percent = best.median_paired_gain_percent;
        self.decision = best.decision;
        self.pairs.clone_from(&best.pairs);
        best.decision.switches().then_some(best.challenger_ip)
    }
}

#[derive(Serialize)]
pub struct Comparison {
    pub challenger_ip: IpAddr,
    pub reference_successes: usize,
    pub challenger_successes: usize,
    pub median_paired_gain_percent: Option<f64>,
    pub median_challenger_mbps: Option<f64>,
    pub decision: Decision,
    pub pairs: Vec<Pair>,
}

impl Comparison {
    fn ranking_gain(&self) -> f64 {
        if self.reference_successes > self.pairs.len() / 2 {
            self.median_paired_gain_percent.unwrap_or(f64::NEG_INFINITY)
        } else {
            0.0
        }
    }

    pub fn evaluate(challenger_ip: IpAddr, pairs: Vec<Pair>, min_gain_percent: u16) -> Self {
        let required = pairs.len() / 2 + 1;
        let mut challenger_rates: Vec<_> = pairs
            .iter()
            .filter_map(|pair| pair.challenger_mbps)
            .collect();
        let challenger_successes = challenger_rates.len();
        let reference_successes = pairs
            .iter()
            .filter(|pair| pair.reference_mbps.is_some())
            .count();
        let mut gains: Vec<_> = pairs
            .iter()
            .filter_map(|pair| Some((pair.challenger_mbps? / pair.reference_mbps? - 1.0) * 100.0))
            .collect();
        let median_paired_gain_percent = median(&mut gains);
        let decision = if challenger_successes >= required && reference_successes < required {
            Decision::ReferenceUnreliable
        } else if gains.len() >= required
            && challenger_successes >= reference_successes
            && median_paired_gain_percent.is_some_and(|gain| gain >= f64::from(min_gain_percent))
        {
            Decision::ConfirmedGain
        } else {
            Decision::RetainReference
        };
        Self {
            challenger_ip,
            reference_successes,
            challenger_successes,
            median_paired_gain_percent,
            median_challenger_mbps: median(&mut challenger_rates),
            decision,
            pairs,
        }
    }
}

pub fn median(values: &mut [f64]) -> Option<f64> {
    if values.is_empty() {
        return None;
    }
    values.sort_unstable_by(f64::total_cmp);
    Some((values[(values.len() - 1) / 2] + values[values.len() / 2]) / 2.0)
}

pub fn verification_order(tcp: &[TcpSample], seeds: &[IpAddr], limit: usize) -> Vec<usize> {
    let mut order = Vec::with_capacity(limit.min(tcp.len()));
    let mut chosen = vec![false; tcp.len()];
    let mut networks = HashSet::new();
    for ip in seeds {
        if order.len() == limit {
            return order;
        }
        if let Some(index) = tcp.iter().position(|route| route.ip == *ip) {
            chosen[index] = true;
            order.push(index);
            networks.insert(network(*ip, 16, 32));
        }
    }
    for (index, route) in tcp.iter().enumerate() {
        if order.len() == limit {
            return order;
        }
        if !chosen[index] && networks.insert(network(route.ip, 16, 32)) {
            chosen[index] = true;
            order.push(index);
        }
    }
    order.extend(
        chosen
            .iter()
            .enumerate()
            .filter_map(|(index, included)| (!included).then_some(index))
            .take(limit - order.len()),
    );
    order
}

pub fn shortlist(
    eligible: &[Eligible],
    reference: Option<usize>,
    limit: usize,
    prefer: impl Fn(Option<&str>) -> bool,
) -> Vec<usize> {
    let mut chosen: Vec<_> = reference.into_iter().collect();
    let mut locations = HashSet::new();
    let mut networks = HashSet::new();
    if let Some(index) = reference {
        locations.extend(eligible[index].colo.as_deref());
        networks.insert(network(eligible[index].tcp.ip, 24, 48));
    }
    let biased = eligible.iter().any(|route| prefer(route.colo.as_deref()));
    for (index, route) in eligible.iter().enumerate() {
        if chosen.len() == limit {
            return chosen;
        }
        let colo = route.colo.as_deref();
        if Some(index) != reference
            && (!biased || prefer(colo))
            && colo.is_some_and(|colo| locations.insert(colo))
        {
            chosen.push(index);
            networks.insert(network(route.tcp.ip, 24, 48));
        }
    }
    for (index, route) in eligible.iter().enumerate() {
        if chosen.len() == limit {
            return chosen;
        }
        if prefer(route.colo.as_deref()) && !chosen.contains(&index) {
            chosen.push(index);
        }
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
            networks.insert(network(route.tcp.ip, 24, 48));
        }
    }
    for (index, route) in eligible.iter().enumerate() {
        if chosen.len() == limit {
            return chosen;
        }
        if networks.insert(network(route.tcp.ip, 24, 48)) {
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

fn network(ip: IpAddr, ipv4_bits: u32, ipv6_bits: u32) -> IpAddr {
    match ip {
        IpAddr::V4(ip) => Ipv4Addr::from(u32::from(ip) & (u32::MAX << (32 - ipv4_bits))).into(),
        IpAddr::V6(ip) => Ipv6Addr::from(u128::from(ip) & (u128::MAX << (128 - ipv6_bits))).into(),
    }
}
