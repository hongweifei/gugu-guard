// 巡检定级：把证书字段翻译成「能用 / 要换 / 出问题」三档结论。
//
// 判定口径与 Web 服务视图的 TLS 列一致：只有 error 会让整条巡检不通过。

use chrono::{DateTime, Utc};

use super::{covers, Chain, Finding, Inspection, Target};

/// 给一个目标的巡检结果补上结论。解析失败时链为空，由解析阶段留下的错误兜底。
pub fn judge(inspection: &mut Inspection, target: &Target, now: DateTime<Utc>, warn_days: i64) {
    let Some(chain) = inspection.chains.first() else {
        return;
    };
    let Some(leaf) = chain.leaf() else {
        return;
    };

    if leaf.seconds_left <= 0 {
        inspection.findings.push(Finding::error(
            "cert.expired",
            format!("证书在 {} 失效，已过期", leaf.not_after),
        ));
    } else if leaf.seconds_left <= warn_days * 86_400 {
        inspection.findings.push(Finding::warn(
            "cert.expiring",
            format!(
                "证书还有 {days} 天到期（{}），进入续期窗口",
                leaf.not_after,
                days = leaf.days_left
            ),
        ));
    }

    if let Some(not_before) = parse_stamp(&leaf.not_before) {
        if not_before > now {
            inspection.findings.push(Finding::error(
                "cert.not-yet-valid",
                format!("证书要到 {} 才生效，当前时间还不能用", leaf.not_before),
            ));
        }
    }

    if leaf.self_signed {
        inspection.findings.push(Finding::warn(
            "cert.self-signed",
            "自签证书，浏览器与命令行客户端默认不信任",
        ));
    }

    check_chain(chain, &mut inspection.findings);
    check_hosts(target, leaf.san.as_slice(), &mut inspection.findings);
}

/// 链完整性：非自签却只有一张，或缺中间证书，都会让部分客户端握手失败。
fn check_chain(chain: &Chain, findings: &mut Vec<Finding>) {
    let Some(leaf) = chain.leaf() else {
        return;
    };
    if chain.certificates.len() == 1 && !leaf.self_signed {
        findings.push(Finding::warn(
            "cert.chain-short",
            "文件里只有叶证书；部分客户端需要中间证书，建议把中间证书一并写入",
        ));
    }
    if leaf.ca && chain.certificates.len() > 1 {
        findings.push(Finding::warn(
            "cert.chain-order",
            "第一张证书带 CA 标记，叶证书应排在最前",
        ));
    }
}

/// 域名覆盖：通配符按单层匹配，任一期望域名不在 SAN 里就是错误。
fn check_hosts(target: &Target, san: &[String], findings: &mut Vec<Finding>) {
    let missing: Vec<&str> = target
        .hosts
        .iter()
        .map(String::as_str)
        .filter(|host| !covers(san, host))
        .collect();
    if !missing.is_empty() {
        findings.push(Finding::error(
            "cert.host-missing",
            format!(
                "证书不覆盖 {}；SAN 里是 {}",
                missing.join("、"),
                if san.is_empty() {
                    "（空）".to_string()
                } else {
                    san.join("、")
                }
            ),
        ));
    }
}

fn parse_stamp(text: &str) -> Option<DateTime<Utc>> {
    chrono::DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|at| at.with_timezone(&Utc))
}
