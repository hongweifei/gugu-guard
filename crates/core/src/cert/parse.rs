// PEM 与 X.509 解析：把证书文件读成可比较的字段，不做业务判断。
//
// 一个文件里可以有多张证书（叶证书在前，中间证书随后），解析时按出现顺序保留。

use chrono::{DateTime, SecondsFormat, TimeZone, Utc};
use x509_parser::prelude::*;

use super::{Certificate, Chain, Finding, Level};

/// 解析一个证书文件的全部证书块。`now` 决定剩余天数的计算基准。
pub fn parse_chain(path: &str, bytes: &[u8], now: DateTime<Utc>) -> Chain {
    let mut chain = Chain {
        path: path.to_string(),
        certificates: Vec::new(),
        findings: Vec::new(),
    };

    let blocks = pem_blocks(bytes);
    let mut broken = 0usize;
    for (label, contents) in blocks {
        if !is_certificate(&label) {
            continue;
        }
        match X509Certificate::from_der(&contents) {
            Ok((_, cert)) => match describe(&cert, now) {
                Ok(info) => chain.certificates.push(info),
                Err(message) => {
                    broken += 1;
                    chain
                        .findings
                        .push(Finding::error("cert.parse", format!("{path}：{message}")));
                }
            },
            Err(error) => {
                broken += 1;
                chain.findings.push(Finding::error(
                    "cert.parse",
                    format!("{path} 里的证书无法解析：{error}"),
                ));
            }
        }
    }

    if chain.certificates.is_empty() && broken == 0 {
        chain.findings.push(Finding::error(
            "cert.parse",
            format!("{path} 里没有证书块，确认路径指向的是证书文件"),
        ));
    }
    chain
}

/// 按出现顺序取出文件里的全部 PEM 块。标签与正文都保留，私钥解析复用同一入口。
pub fn pem_blocks(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let mut blocks = Vec::new();
    let mut rest = bytes;
    while let Some(start) = find(rest, b"-----BEGIN ") {
        match parse_x509_pem(&rest[start..]) {
            Ok((next, block)) => {
                rest = next;
                blocks.push((block.label, block.contents));
            }
            Err(_) => break,
        }
    }
    blocks
}

fn is_certificate(label: &str) -> bool {
    label.eq_ignore_ascii_case("CERTIFICATE") || label.eq_ignore_ascii_case("TRUSTED CERTIFICATE")
}

/// 取出一张证书的可展示字段。时间统一转成 UTC，避免把解析库的类型带到外层。
fn describe(cert: &X509Certificate<'_>, now: DateTime<Utc>) -> Result<Certificate, String> {
    let not_before =
        to_utc(cert.validity().not_before.timestamp()).ok_or("生效时间超出可表示范围")?;
    let not_after =
        to_utc(cert.validity().not_after.timestamp()).ok_or("失效时间超出可表示范围")?;
    let remaining = not_after - now;
    let subject = cert.subject().to_string();
    let issuer = cert.issuer().to_string();
    let (key_algorithm, key_bits) = key_algorithm(cert);

    Ok(Certificate {
        subject: subject.clone(),
        issuer: issuer.clone(),
        serial: cert.raw_serial_as_string(),
        not_before: stamp(not_before),
        not_after: stamp(not_after),
        days_left: remaining.num_days(),
        seconds_left: remaining.num_seconds(),
        san: subject_names(cert),
        key_algorithm,
        key_bits,
        signature_algorithm: cert.signature_algorithm.algorithm.to_id_string(),
        self_signed: subject == issuer,
        ca: cert
            .basic_constraints()
            .ok()
            .flatten()
            .is_some_and(|extension| extension.value.ca),
        spki: cert.public_key().raw.to_vec(),
    })
}

/// SAN 取全部条目：域名参与覆盖判断，IP 与邮箱只做展示。
fn subject_names(cert: &X509Certificate<'_>) -> Vec<String> {
    let Ok(Some(extension)) = cert.subject_alternative_name() else {
        return Vec::new();
    };
    extension
        .value
        .general_names
        .iter()
        .map(|name| match name {
            GeneralName::DNSName(host) => (*host).to_string(),
            GeneralName::IPAddress(raw) => format!("IP:{}", format_ip(raw)),
            GeneralName::RFC822Name(mail) => format!("mailto:{mail}"),
            other => format!("{other:?}"),
        })
        .collect()
}

/// 公钥算法名与位长。曲线名从 OID 反查，方便直接展示。
fn key_algorithm(cert: &X509Certificate<'_>) -> (String, Option<usize>) {
    let bits = match cert.public_key().parsed() {
        Ok(key) => key.key_size(),
        Err(_) => 0,
    };
    let bits = (bits > 0).then_some(bits);

    let oid = cert.public_key().algorithm.algorithm.to_id_string();
    let name = match oid.as_str() {
        "1.2.840.113549.1.1.1" => "RSA".to_string(),
        "1.2.840.10045.2.1" => format!("EC {}", curve_name(&curve_oid(cert))),
        "1.3.101.112" => "Ed25519".to_string(),
        "1.2.840.10040.4.1" => "DSA".to_string(),
        other => other.to_string(),
    };
    (name, bits)
}

/// 曲线 OID 在 SubjectPublicKeyInfo 的算法参数里。
fn curve_oid(cert: &X509Certificate<'_>) -> String {
    let parameters = &cert.public_key().algorithm.parameters;
    match parameters {
        Some(params) => params
            .as_oid()
            .map(|oid| oid.to_id_string())
            .unwrap_or_else(|_| "未知曲线".to_string()),
        None => "未知曲线".to_string(),
    }
}

fn curve_name(oid: &str) -> String {
    match oid {
        "1.2.840.10045.3.1.7" => "P-256",
        "1.3.132.0.34" => "P-384",
        "1.3.132.0.35" => "P-521",
        its => its,
    }
    .to_string()
}

fn format_ip(raw: &[u8]) -> String {
    match raw.len() {
        4 => std::net::Ipv4Addr::new(raw[0], raw[1], raw[2], raw[3]).to_string(),
        16 => {
            let mut octets = [0u8; 16];
            octets.copy_from_slice(raw);
            std::net::Ipv6Addr::from(octets).to_string()
        }
        _ => raw.iter().map(|byte| format!("{byte:02x}")).collect(),
    }
}

fn to_utc(seconds: i64) -> Option<DateTime<Utc>> {
    Utc.timestamp_opt(seconds, 0).single()
}

fn stamp(at: DateTime<Utc>) -> String {
    at.to_rfc3339_opts(SecondsFormat::Secs, true)
}

fn find(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    haystack
        .windows(needle.len())
        .position(|window| window == needle)
}

/// 解析失败时的占位链，避免调用方区分「空」与「错」。
pub fn failed(path: &str, message: impl Into<String>) -> Chain {
    Chain {
        path: path.to_string(),
        certificates: Vec::new(),
        findings: vec![Finding {
            level: Level::Error,
            code: "cert.parse".to_string(),
            message: message.into(),
        }],
    }
}
