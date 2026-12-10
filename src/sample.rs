use std::{
    collections::HashSet,
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
};

use ipnet::IpNet;
use rand::{Rng, SeedableRng, rngs::SmallRng, seq::SliceRandom};

const DEFAULT_IPV6_SAMPLES: usize = 128;

pub fn default_count(ranges: &[IpNet], stratify_ipv4: bool) -> usize {
    if !stratify_ipv4 {
        return DEFAULT_IPV6_SAMPLES;
    }
    ipv4_subnet_count(ranges)
        + if ranges.iter().any(|range| matches!(range, IpNet::V6(_))) {
            DEFAULT_IPV6_SAMPLES
        } else {
            0
        }
}

pub fn ipv4_subnet_count(ranges: &[IpNet]) -> usize {
    ranges
        .iter()
        .map(|range| match range {
            IpNet::V4(net) => 1usize << 24u8.saturating_sub(net.prefix_len()),
            IpNet::V6(_) => 0,
        })
        .sum()
}

pub fn ipv4_subnet(ip: IpAddr) -> Option<u32> {
    if let IpAddr::V4(ip) = ip {
        Some(u32::from(ip) >> 8)
    } else {
        None
    }
}

pub fn candidates(
    ranges: &[IpNet],
    count: usize,
    seeds: &[IpAddr],
    stratify_ipv4: bool,
    cap_ipv6: bool,
) -> Vec<IpAddr> {
    let mut random = SmallRng::from_rng(&mut rand::rng());
    let mut pools: Vec<_> = ranges
        .iter()
        .map(|range| Pool::new(*range, stratify_ipv4, &mut random))
        .collect();
    pools.shuffle(&mut random);
    let mut candidates = Vec::with_capacity(count);
    candidates.extend_from_slice(seeds);
    let mut ipv4_subnets: HashSet<_> = seeds.iter().filter_map(|&ip| ipv4_subnet(ip)).collect();
    let mut ipv6_count = seeds.iter().filter(|ip| ip.is_ipv6()).count();

    while candidates.len() < count && !pools.is_empty() {
        for pool in &mut pools {
            if cap_ipv6 && pool.network.is_ipv6() && ipv6_count >= DEFAULT_IPV6_SAMPLES {
                pool.next_host = None;
            }
            if let Some(ip) = pool.next(&mut random).filter(|ip| !seeds.contains(ip)) {
                if stratify_ipv4
                    && ipv4_subnet(ip).is_some_and(|subnet| !ipv4_subnets.insert(subnet))
                {
                    continue;
                }
                if ip.is_ipv6() {
                    ipv6_count += 1;
                }
                candidates.push(ip);
                if candidates.len() == count {
                    break;
                }
            }
        }
        pools.retain(|pool| pool.next_host.is_some());
    }
    candidates
}

struct Pool {
    network: IpAddr,
    host_mask: u128,
    member_bits: u32,
    start: u128,
    step: u128,
    next_host: Option<u128>,
}

impl Pool {
    fn new(range: IpNet, stratify_ipv4: bool, random: &mut SmallRng) -> Self {
        let host_mask = match range.hostmask() {
            IpAddr::V4(mask) => u128::from(u32::from(mask)),
            IpAddr::V6(mask) => u128::from(mask),
        };
        let member_bits = if stratify_ipv4 && matches!(range, IpNet::V4(_)) {
            u32::from((32 - range.prefix_len()).min(8))
        } else {
            0
        };
        let host_mask = host_mask >> member_bits;
        let start = random.random::<u128>() & host_mask;
        Self {
            network: range.network(),
            host_mask,
            member_bits,
            start,
            step: random.random::<u128>() | 1,
            next_host: Some(start),
        }
    }

    fn next(&mut self, random: &mut SmallRng) -> Option<IpAddr> {
        let host = self.next_host?;
        // An odd stride visits every offset once modulo a power of two.
        let next = host.wrapping_add(self.step) & self.host_mask;
        self.next_host = (next != self.start).then_some(next);
        let member_mask = (1u128 << self.member_bits) - 1;
        let host = (host << self.member_bits) | (random.random::<u128>() & member_mask);
        Some(match self.network {
            IpAddr::V4(network) => Ipv4Addr::from(u32::from(network) | host as u32).into(),
            IpAddr::V6(network) => Ipv6Addr::from(u128::from(network) | host).into(),
        })
    }
}
