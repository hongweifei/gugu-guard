//! ACME（RFC 8555）签发：HTTP-01 挑战，账户凭据落在状态目录。
//!
//! 挑战文件写进 `webroot/.well-known/acme-challenge/`，由 Web 服务器对外提供。
//! 这一步不碰证书与私钥的落盘位置，写盘与重载由调用方决定。

use std::path::{Path, PathBuf};

use instant_acme::{
    Account, AccountBuilder, AccountCredentials, ChallengeHandle, ChallengeType, Identifier,
    NewAccount, NewOrder, RetryPolicy,
};

use super::config::{AcmeConfig, AcmeOrder};

/// 账户凭据的文件名，放在状态目录下。
const ACCOUNT_FILE: &str = "account.json";

/// 一次签发的产物。
pub struct Issued {
    /// 证书链 PEM，叶证书在前。
    pub cert_pem: String,
    /// 私钥 PEM。
    pub key_pem: String,
    /// 清理挑战文件失败的路径；为空表示已清理干净。
    pub leftovers: Vec<String>,
}

/// 按订单申请一张证书。
///
/// # Errors
/// 账户注册、订单创建、挑战验证与证书下载任一环节失败时返回原因，正文保留 ACME 服务的原话。
pub async fn issue(
    settings: &AcmeConfig,
    order: &AcmeOrder,
    state_dir: &Path,
) -> Result<Issued, String> {
    let builder = Account::builder().map_err(|error| format!("初始化 ACME 客户端失败：{error}"))?;
    issue_with(settings, order, state_dir, builder).await
}

/// 用指定的账户构建器签发；`issue_with` 是给自定义网络栈与测试留的入口。
///
/// # Errors
/// 与 [`issue`] 相同。
pub async fn issue_with(
    settings: &AcmeConfig,
    order: &AcmeOrder,
    state_dir: &Path,
    builder: AccountBuilder,
) -> Result<Issued, String> {
    let webroot = order
        .webroot
        .clone()
        .or_else(|| settings.webroot.clone())
        .ok_or_else(|| {
            format!(
                "订单 {} 没有 webroot，无法放置 HTTP-01 挑战文件",
                order.name
            )
        })?;
    if !webroot.is_dir() {
        return Err(format!(
            "webroot {} 不存在或不是目录；HTTP-01 需要把挑战文件写进站点根目录",
            webroot.display()
        ));
    }

    let account = account(builder, settings, state_dir).await?;
    let identifiers: Vec<Identifier> = order
        .domains
        .iter()
        .map(|domain| Identifier::Dns(domain.clone()))
        .collect();

    let mut handle = account
        .new_order(&NewOrder::new(&identifiers))
        .await
        .map_err(|error| format!("创建 ACME 订单失败：{error}"))?;

    let mut files = ChallengeFiles::default();
    {
        let mut authorizations = handle.authorizations();
        while let Some(result) = authorizations.next().await {
            let mut authorization = result.map_err(|error| format!("读取授权信息失败：{error}"))?;
            let host = authorization.identifier().to_string();
            let mut challenge = authorization
                .challenge(ChallengeType::Http01)
                .ok_or_else(|| format!("{host} 没有 HTTP-01 挑战，这个域名只能走 DNS 验证"))?;
            files.write(&webroot, &challenge)?;
            challenge
                .set_ready()
                .await
                .map_err(|error| format!("提交 {host} 的挑战失败：{error}"))?;
        }
    }

    handle
        .poll_ready(&RetryPolicy::default())
        .await
        .map_err(|error| format!("等待授权通过失败：{error}"))?;
    let key_pem = handle
        .finalize()
        .await
        .map_err(|error| format!("提交 CSR 失败：{error}"))?;
    let cert_pem = handle
        .poll_certificate(&RetryPolicy::default())
        .await
        .map_err(|error| format!("下载证书失败：{error}"))?;

    Ok(Issued {
        cert_pem,
        key_pem,
        leftovers: files.cleanup(),
    })
}

/// 恢复已有账户，没有就注册一个并把凭据写进状态目录。
async fn account(
    builder: AccountBuilder,
    settings: &AcmeConfig,
    state_dir: &Path,
) -> Result<Account, String> {
    let path = state_dir.join(ACCOUNT_FILE);
    match std::fs::read_to_string(&path) {
        Ok(text) => {
            let credentials: AccountCredentials = serde_json::from_str(&text)
                .map_err(|error| format!("账户凭据 {} 无法解析：{error}", path.display()))?;
            return builder
                .from_credentials(credentials)
                .await
                .map_err(|error| format!("恢复 ACME 账户失败：{error}"));
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            // 读不到凭据不等于没有账户：接着注册会覆盖掉一份可能仍可用的凭据。
            return Err(format!("读取账户凭据 {} 失败：{error}", path.display()));
        }
    }

    let contacts: Vec<&str> = settings.contact.iter().map(String::as_str).collect();
    let (account, credentials) = builder
        .create(
            &NewAccount {
                contact: &contacts,
                terms_of_service_agreed: true,
                only_return_existing: false,
            },
            settings.directory.clone(),
            None,
        )
        .await
        .map_err(|error| format!("注册 ACME 账户失败：{error}"))?;

    std::fs::create_dir_all(state_dir)
        .map_err(|error| format!("创建状态目录 {} 失败：{error}", state_dir.display()))?;
    let body = serde_json::to_vec_pretty(&credentials)
        .map_err(|error| format!("序列化账户凭据失败：{error}"))?;
    crate::atomic::write_private(&path, &body)
        .map_err(|error| format!("写入账户凭据 {} 失败：{error}", path.display()))?;
    Ok(account)
}

/// 挑战文件的生命周期：写入时登记，签发结束统一删除。
#[derive(Default)]
struct ChallengeFiles {
    written: Vec<PathBuf>,
}

impl ChallengeFiles {
    fn write(&mut self, webroot: &Path, challenge: &ChallengeHandle<'_>) -> Result<(), String> {
        let token = challenge.token.to_string();
        // 文件名直接来自 ACME 服务端；只接受 base64url 字符，拒绝路径分隔符与 . ..
        if token.is_empty()
            || token.len() > 128
            || !token
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
        {
            return Err(format!("ACME 返回的挑战 token 不合法：{token:?}"));
        }
        let directory = webroot.join(".well-known").join("acme-challenge");
        std::fs::create_dir_all(&directory)
            .map_err(|error| format!("创建挑战目录 {} 失败：{error}", directory.display()))?;
        let path = directory.join(&token);
        std::fs::write(&path, challenge.key_authorization().as_str())
            .map_err(|error| format!("写入挑战文件 {} 失败：{error}", path.display()))?;
        self.written.push(path);
        Ok(())
    }

    /// 删除写过的文件；删不掉的留成告警，不让签发结果作废。
    fn cleanup(mut self) -> Vec<String> {
        let written = std::mem::take(&mut self.written);
        remove_challenges(written)
    }
}

impl Drop for ChallengeFiles {
    fn drop(&mut self) {
        // 签发中途任一 `?` 提前返回时也把挑战文件收掉，不在 webroot 里留垃圾。
        remove_challenges(std::mem::take(&mut self.written));
    }
}

fn remove_challenges(paths: Vec<PathBuf>) -> Vec<String> {
    let mut leftovers = Vec::new();
    for path in paths {
        if let Err(error) = std::fs::remove_file(&path) {
            if error.kind() != std::io::ErrorKind::NotFound {
                leftovers.push(format!("{}：{error}", path.display()));
            }
        }
    }
    leftovers
}
