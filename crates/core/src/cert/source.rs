//! 证书来源：Web 服务配置里直接引用的证书，加配置里显式登记的证书。
//!
//! 同一份证书可能被多个站点引用，按路径合并成一条，域名取并集。

use std::path::PathBuf;

use crate::webstack::WebStack;

use super::{CertConfig, Origin, Target};

/// 收集结果：待检目标与解析过程中的告警。
pub struct Sources {
    pub targets: Vec<Target>,
    pub warnings: Vec<String>,
}

/// 汇总两个来源。扫描失败只影响该实例，其余目标照常返回。
pub fn collect(stack: &WebStack, settings: &CertConfig) -> Sources {
    let mut targets: Vec<Target> = Vec::new();
    let mut warnings = Vec::new();

    for instance in stack.entries() {
        if instance.problem.is_some() {
            continue;
        }
        let parsed = match stack.sites(&instance.name) {
            Ok(parsed) => parsed,
            Err(error) => {
                warnings.push(format!("{} 的站点无法解析：{error}", instance.name));
                continue;
            }
        };
        for site in parsed.sites {
            for pair in site.certs {
                let name = site
                    .names
                    .first()
                    .cloned()
                    .unwrap_or_else(|| format!("{}:{}", site.file, site.line));
                let origin = format!(
                    "{} · {} · {}:{}",
                    instance.engine.as_str(),
                    instance.name,
                    site.file,
                    site.line
                );
                merge(
                    &mut targets,
                    Target {
                        name,
                        cert: PathBuf::from(pair.cert),
                        key: pair.key.map(PathBuf::from),
                        hosts: site.names.clone(),
                        origin,
                        source: Origin::Scan,
                    },
                );
            }
        }
    }

    for entry in &settings.entries {
        merge(
            &mut targets,
            Target {
                name: entry.name.clone(),
                cert: entry.cert.clone(),
                key: entry.key.clone(),
                hosts: entry.hosts.clone(),
                origin: "配置登记 · daemon.certs.entries".to_string(),
                source: Origin::Config,
            },
        );
    }

    targets.sort_by(|left, right| left.name.cmp(&right.name));
    Sources { targets, warnings }
}

/// 同一路径只留一条：登记项优先保留私钥与域名，扫描项补充站点来源。
fn merge(targets: &mut Vec<Target>, incoming: Target) {
    let Some(existing) = targets.iter_mut().find(|item| item.cert == incoming.cert) else {
        targets.push(incoming);
        return;
    };

    for host in incoming.hosts {
        if !existing.hosts.contains(&host) {
            existing.hosts.push(host);
        }
    }
    if existing.key.is_none() {
        existing.key = incoming.key;
    }
    if incoming.source == Origin::Config {
        existing.source = Origin::Config;
    }
    if !existing.origin.contains(&incoming.origin) {
        existing.origin.push('、');
        existing.origin.push_str(&incoming.origin);
    }
}
