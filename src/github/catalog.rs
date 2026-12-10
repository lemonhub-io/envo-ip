use std::collections::{BTreeMap, HashSet};

use anyhow::{Result, ensure};
use clap::ValueEnum;
use ipnet::IpNet;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, ValueEnum, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Service {
    Web,
    Api,
    Git,
    Content,
    Releases,
    Lfs,
    Packages,
    Actions,
    Pages,
    Codespaces,
    Copilot,
}

#[derive(Clone, Copy)]
pub enum Source {
    Web,
    Api,
    Git,
    Content,
    Packages,
    Pages,
    Dns,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum ProbeKind {
    Http,
    Git,
    Download,
    Registry,
    Reachability,
    Release,
    Ssh,
}

#[derive(Clone)]
pub struct Target {
    pub domain: String,
    pub service: Service,
    pub source: Source,
    pub probe: ProbeKind,
    pub path: &'static str,
}

const DEFAULTS: &[(&str, Service, Source, ProbeKind, &str)] = &[
    (
        "github.com",
        Service::Web,
        Source::Web,
        ProbeKind::Git,
        "/octocat/Hello-World.git/info/refs?service=git-upload-pack",
    ),
    (
        "api.github.com",
        Service::Api,
        Source::Api,
        ProbeKind::Http,
        "/rate_limit",
    ),
    (
        "ssh.github.com",
        Service::Git,
        Source::Git,
        ProbeKind::Ssh,
        "",
    ),
    (
        "gist.github.com",
        Service::Content,
        Source::Web,
        ProbeKind::Http,
        "/",
    ),
    (
        "github.githubassets.com",
        Service::Content,
        Source::Content,
        ProbeKind::Http,
        "/favicons/favicon.svg",
    ),
    (
        "raw.githubusercontent.com",
        Service::Content,
        Source::Content,
        ProbeKind::Download,
        "/git/git/v2.49.0/po/zh_CN.po",
    ),
    (
        "gist.githubusercontent.com",
        Service::Content,
        Source::Content,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "avatars.githubusercontent.com",
        Service::Content,
        Source::Content,
        ProbeKind::Http,
        "/u/583231?v=4&s=64",
    ),
    (
        "user-images.githubusercontent.com",
        Service::Content,
        Source::Content,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "private-user-images.githubusercontent.com",
        Service::Content,
        Source::Content,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "media.githubusercontent.com",
        Service::Lfs,
        Source::Content,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "github-cloud.githubusercontent.com",
        Service::Lfs,
        Source::Content,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "github-cloud.s3.amazonaws.com",
        Service::Lfs,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "codeload.github.com",
        Service::Releases,
        Source::Web,
        ProbeKind::Download,
        "/git/git/tar.gz/refs/tags/v2.49.0",
    ),
    (
        "release-assets.githubusercontent.com",
        Service::Releases,
        Source::Dns,
        ProbeKind::Release,
        "/",
    ),
    (
        "objects.githubusercontent.com",
        Service::Releases,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "objects-origin.githubusercontent.com",
        Service::Releases,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "github-releases.githubusercontent.com",
        Service::Releases,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "github-registry-files.githubusercontent.com",
        Service::Packages,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "ghcr.io",
        Service::Packages,
        Source::Packages,
        ProbeKind::Registry,
        "/v2/",
    ),
    (
        "npm.pkg.github.com",
        Service::Packages,
        Source::Packages,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "maven.pkg.github.com",
        Service::Packages,
        Source::Packages,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "nuget.pkg.github.com",
        Service::Packages,
        Source::Packages,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "rubygems.pkg.github.com",
        Service::Packages,
        Source::Packages,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "pkg-containers.githubusercontent.com",
        Service::Packages,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "pipelines.actions.githubusercontent.com",
        Service::Actions,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "results-receiver.actions.githubusercontent.com",
        Service::Actions,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "dependabot-actions.githubapp.com",
        Service::Actions,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "github.dev",
        Service::Codespaces,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
    (
        "pages.github.com",
        Service::Pages,
        Source::Pages,
        ProbeKind::Http,
        "/",
    ),
    (
        "api.githubcopilot.com",
        Service::Copilot,
        Source::Dns,
        ProbeKind::Reachability,
        "/",
    ),
];

#[derive(Default, Deserialize)]
#[serde(default)]
pub struct Meta {
    pub web: Vec<IpNet>,
    pub api: Vec<IpNet>,
    pub git: Vec<IpNet>,
    pub packages: Vec<IpNet>,
    pub pages: Vec<IpNet>,
    pub ssh_keys: Vec<String>,
    pub domains: BTreeMap<String, serde_json::Value>,
}

impl Meta {
    pub fn ranges(&self, source: Source) -> &[IpNet] {
        match source {
            Source::Web => &self.web,
            Source::Api => &self.api,
            Source::Git => &self.git,
            Source::Packages => &self.packages,
            Source::Pages => &self.pages,
            Source::Content | Source::Dns => &[],
        }
    }
}

pub fn targets(services: &[Service], domains: &[String], meta: &Meta) -> Result<Vec<Target>> {
    let mut chosen = Vec::new();
    let mut seen = HashSet::new();
    for &(domain, service, source, probe, path) in DEFAULTS {
        if (services.is_empty() && domains.is_empty())
            || services.contains(&service)
            || (domain == "github.com" && services.contains(&Service::Git))
            || domains.iter().any(|value| value == domain)
        {
            chosen.push(Target {
                domain: domain.to_owned(),
                service,
                source,
                probe,
                path,
            });
            seen.insert(domain);
        }
    }
    for domain in domains.iter().filter(|domain| seen.insert(domain.as_str())) {
        let (service, source) = classify(domain, meta)
            .ok_or_else(|| anyhow::anyhow!("{domain} is outside GitHub service domains"))?;
        chosen.push(Target {
            domain: domain.clone(),
            service,
            source,
            probe: ProbeKind::Reachability,
            path: "/",
        });
    }
    ensure!(
        !chosen.is_empty(),
        "specify a concrete GitHub hostname with --domain"
    );
    Ok(chosen)
}

fn classify(domain: &str, meta: &Meta) -> Option<(Service, Source)> {
    let suffix = |suffix: &str| domain.ends_with(suffix);
    let listed = |group: &str| {
        meta.domains
            .get(group)
            .and_then(|value| {
                value
                    .as_array()
                    .or_else(|| value.get("full_domains")?.as_array())
            })
            .is_some_and(|list| list.iter().any(|entry| entry.as_str() == Some(domain)))
    };
    Some(if suffix(".github.io") {
        (Service::Pages, Source::Pages)
    } else if suffix(".pkg.github.com") || suffix(".ghcr.io") || listed("packages") {
        (Service::Packages, Source::Dns)
    } else if suffix(".actions.githubusercontent.com")
        || suffix(".githubapp.com")
        || listed("actions")
        || listed("actions_inbound")
    {
        (Service::Actions, Source::Dns)
    } else if suffix(".github.dev") || listed("codespaces") {
        (Service::Codespaces, Source::Dns)
    } else if suffix(".githubcopilot.com") || listed("copilot") {
        (Service::Copilot, Source::Dns)
    } else if suffix(".githubusercontent.com") || suffix(".githubassets.com") {
        (Service::Content, Source::Content)
    } else if suffix(".github.com") {
        (Service::Web, Source::Web)
    } else {
        return None;
    })
}
