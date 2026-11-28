//! `gugu update`：检查、应用与等待新版本上线。
//!
//! 应用成功后守护进程会自行重启，因此这里并不返回业务结果，而是轮询到新版本
//! 上线为止；`--no-wait` 跳过这一步，供脚本自行控制。

use anyhow::{Context, Result};

use super::types;
use super::{api_error, output, print_api_response, ApiHelper};

pub(super) async fn run(
    api: &ApiHelper<'_>,
    check_only: bool,
    version: Option<&str>,
    no_wait: bool,
) -> Result<()> {
    let resp = api.post("/api/v1/update/check").send().await?;
    let status = resp.status();
    let text = resp.text().await.unwrap_or_default();
    if !status.is_success() {
        return Err(api_error(status, &text));
    }
    let snapshot: types::UpdateSnapshot =
        serde_json::from_str(&text).context("解析 /api/v1/update/check 的响应失败")?;
    output::print_update(&snapshot);
    if check_only || !snapshot.available {
        return Ok(());
    }
    if !snapshot.can_apply {
        anyhow::bail!("当前环境无法一键更新，请到发布页手动下载");
    }

    let target = version.map(str::to_string).or_else(|| {
        snapshot
            .latest
            .as_ref()
            .map(|release| release.version.clone())
    });
    let resp = api
        .post("/api/v1/update/apply")
        .json(&serde_json::json!({ "version": target }))
        .send()
        .await?;
    print_api_response(resp).await?;
    if no_wait {
        return Ok(());
    }
    wait_for_new_version(api, &snapshot.current, target.as_deref()).await
}

/// 更新后守护进程会自行重启：轮询到新版本上线，或一直连不上直到超时。
async fn wait_for_new_version(
    api: &ApiHelper<'_>,
    previous: &str,
    expected: Option<&str>,
) -> Result<()> {
    println!("正在等待守护进程重启...");
    for _ in 0..60 {
        tokio::time::sleep(std::time::Duration::from_secs(2)).await;
        let Ok(resp) = api.get("/api/v1/node").send().await else {
            continue;
        };
        if !resp.status().is_success() {
            continue;
        }
        let body: serde_json::Value = resp.json().await.unwrap_or_default();
        let version = body
            .get("version")
            .and_then(|version| version.as_str())
            .unwrap_or_default();
        let matched = match expected {
            Some(want) => version == want,
            None => !version.is_empty() && version != previous,
        };
        if matched {
            println!("更新完成，当前版本 {version}");
            return Ok(());
        }
    }
    anyhow::bail!(
        "等待超时：守护进程未在两分钟内以新版本上线，请查看 log_dir 与暂存目录的 apply.log"
    )
}
