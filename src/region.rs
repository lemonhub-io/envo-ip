use std::time::Duration;

use reqwest::{Client, redirect};
use serde::Serialize;

const TRACE_URLS: [&str; 2] = [
    "https://www.cloudflare.com/cdn-cgi/trace",
    "https://cp.cloudflare.com/cdn-cgi/trace",
];
const PREFERRED: [&str; 6] = ["HKG", "NRT", "KIX", "SIN", "ICN", "TPE"];

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Any,
    China,
}

impl Focus {
    /// Preferred edges rank ahead of unknown prefixes, which rank ahead of other regions.
    pub fn tier(self, colo: Option<&str>) -> u8 {
        match self {
            Self::Any => 0,
            Self::China => match colo {
                Some(colo) if preferred(colo) => 0,
                None => 1,
                Some(_) => 2,
            },
        }
    }

    pub fn prefers(self, colo: Option<&str>) -> bool {
        matches!(self, Self::China) && colo.is_some_and(preferred)
    }
}

#[derive(Clone, Serialize)]
pub struct Place {
    pub country: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub colo: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub optimization: Option<&'static str>,
}

impl Place {
    pub fn focus(&self) -> Focus {
        if self.optimization.is_some() {
            Focus::China
        } else {
            Focus::Any
        }
    }
}

pub fn preferred(colo: &str) -> bool {
    PREFERRED.iter().any(|code| code.eq_ignore_ascii_case(colo))
}

pub async fn detect() -> Option<Place> {
    let client = Client::builder()
        .no_proxy()
        .redirect(redirect::Policy::none())
        .timeout(Duration::from_secs(4))
        .build()
        .ok()?;
    for url in TRACE_URLS {
        if let Some(place) = trace(&client, url).await {
            return Some(place);
        }
    }
    None
}

async fn trace(client: &Client, url: &str) -> Option<Place> {
    let body = client.get(url).send().await.ok()?.text().await.ok()?;
    parse_trace(&body)
}

pub fn parse_trace(body: &str) -> Option<Place> {
    let mut country = None;
    let mut colo = None;
    for line in body.lines() {
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = value.trim();
        match key.trim() {
            "loc" if value.len() == 2 && value.bytes().all(|byte| byte.is_ascii_alphabetic()) => {
                country = Some(value.to_ascii_uppercase());
            }
            "colo"
                if value.len() == 3 && value.bytes().all(|byte| byte.is_ascii_alphanumeric()) =>
            {
                colo = Some(value.to_ascii_uppercase());
            }
            _ => {}
        }
    }
    let country = country?;
    Some(Place {
        optimization: (country == "CN").then_some("china"),
        country,
        colo,
    })
}
