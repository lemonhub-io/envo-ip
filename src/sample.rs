use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

use ipnet::IpNet;
use rand::{Rng, SeedableRng, rngs::SmallRng, seq::SliceRandom};

pub fn candidates(ranges: &[IpNet], count: usize, previous: Option<IpAddr>) -> Vec<IpAddr> {
    let mut random = SmallRng::from_rng(&mut rand::rng());
    let mut pools: Vec<_> = ranges
        .iter()
        .map(|range| Pool::new(*range, &mut random))
        .collect();
    pools.shuffle(&mut random);
    let mut candidates = Vec::with_capacity(count);
    if let Some(previous) = previous {
        candidates.push(previous);
    }

    while candidates.len() < count && !pools.is_empty() {
        for pool in &mut pools {
            if let Some(ip) = pool.next().filter(|ip| Some(*ip) != previous) {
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
    start: u128,
    step: u128,
    next_host: Option<u128>,
}

impl Pool {
    fn new(range: IpNet, random: &mut SmallRng) -> Self {
        let host_mask = match range.hostmask() {
            IpAddr::V4(mask) => u128::from(u32::from(mask)),
            IpAddr::V6(mask) => u128::from(mask),
        };
        let start = random.random::<u128>() & host_mask;
        Self {
            network: range.network(),
            host_mask,
            start,
            step: random.random::<u128>() | 1,
            next_host: Some(start),
        }
    }

    fn next(&mut self) -> Option<IpAddr> {
        let host = self.next_host?;
        // An odd stride visits every offset once modulo a power of two.
        let next = host.wrapping_add(self.step) & self.host_mask;
        self.next_host = (next != self.start).then_some(next);
        Some(match self.network {
            IpAddr::V4(network) => Ipv4Addr::from(u32::from(network) | host as u32).into(),
            IpAddr::V6(network) => Ipv6Addr::from(u128::from(network) | host).into(),
        })
    }
}
