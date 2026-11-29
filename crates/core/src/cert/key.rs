// 私钥读取与配对校验：把私钥推导出的公钥与证书里的公钥比对。
//
// 只比算法名不算配对——常见事故是路径指向了另一张证书的私钥，部署后握手直接失败。

use std::path::Path;

use p256::pkcs8::DecodePrivateKey;
use p256::pkcs8::EncodePublicKey;

use super::parse::pem_blocks;
use super::Chain;

/// 私钥与证书的比对结论。
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Check {
    Matched,
    Mismatched,
    /// 读不到或解不开私钥，附原因。
    Unreadable(String),
    /// 私钥格式认识但算法不在支持范围。
    Unsupported(String),
}

/// 用证书链的叶证书核对私钥。
pub fn check(path: &Path, chain: Option<&Chain>) -> Check {
    let Some(spki) = chain
        .and_then(|chain| chain.leaf())
        .map(|leaf| leaf.spki.as_slice())
    else {
        return Check::Unreadable("证书没有解析出公钥".to_string());
    };

    let Ok(bytes) = std::fs::read(path) else {
        return Check::Unreadable(format!("读不到私钥 {}", path.display()));
    };
    let blocks = pem_blocks(&bytes);
    let Some((label, der)) = blocks
        .into_iter()
        .find(|(label, _)| label.contains("PRIVATE KEY"))
    else {
        return Check::Unreadable(format!("{} 里没有私钥块", path.display()));
    };
    if label.starts_with("ENCRYPTED") {
        return Check::Unreadable(format!(
            "{} 的私钥有口令保护，先解密成 PEM 再交给守护进程",
            path.display()
        ));
    }

    let derived = match label.as_str() {
        "PRIVATE KEY" => from_pkcs8(&der),
        "RSA PRIVATE KEY" => from_pkcs1(&der),
        "EC PRIVATE KEY" => from_sec1(&der),
        other => return Check::Unsupported(format!("{other} 不在比对范围")),
    };

    match derived {
        Some(public) if public == spki => Check::Matched,
        Some(_) => Check::Mismatched,
        None => Check::Unsupported(format!("{label} 的算法或曲线不在比对范围")),
    }
}

/// PKCS#8 覆盖 RSA、P-256、P-384 与 Ed25519，按顺序试。
fn from_pkcs8(der: &[u8]) -> Option<Vec<u8>> {
    if let Ok(key) = rsa::RsaPrivateKey::from_pkcs8_der(der) {
        return key.to_public_key().to_public_key_der().ok().map(owned);
    }
    if let Ok(key) = p256::SecretKey::from_pkcs8_der(der) {
        return key.public_key().to_public_key_der().ok().map(owned);
    }
    if let Ok(key) = p384::SecretKey::from_pkcs8_der(der) {
        return key.public_key().to_public_key_der().ok().map(owned);
    }
    if let Ok(key) = ed25519_dalek::SigningKey::from_pkcs8_der(der) {
        return key.verifying_key().to_public_key_der().ok().map(owned);
    }
    None
}

/// OpenSSL 生成的 RSA 私钥常见 PKCS#1 格式。
fn from_pkcs1(der: &[u8]) -> Option<Vec<u8>> {
    use rsa::pkcs1::DecodeRsaPrivateKey;
    let key = rsa::RsaPrivateKey::from_pkcs1_der(der).ok()?;
    key.to_public_key().to_public_key_der().ok().map(owned)
}

/// OpenSSL 生成的 EC 私钥常见 SEC1 格式。
fn from_sec1(der: &[u8]) -> Option<Vec<u8>> {
    if let Ok(key) = p256::SecretKey::from_sec1_der(der) {
        return key.public_key().to_public_key_der().ok().map(owned);
    }
    if let Ok(key) = p384::SecretKey::from_sec1_der(der) {
        return key.public_key().to_public_key_der().ok().map(owned);
    }
    None
}

fn owned(document: p256::pkcs8::Document) -> Vec<u8> {
    document.as_bytes().to_vec()
}
