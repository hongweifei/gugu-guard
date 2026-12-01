//! Web 服务器（nginx / OpenResty / Caddy）集成：看清配置、验证配置、让运行中的实例重载。
//!
//! 子模块分工：
//! - [`probe`]：二进制与配置文件的常见位置、版本、PID 与监听端口
//! - [`nginx`]：nginx 指令树（include 展开，保留来源文件与行号）与 server 块抽取
//! - [`caddy`]：Caddyfile 站点块解析
//! - [`edit`]：配置读取、备份、写入与校验失败回滚
//!
//! 命令执行走 [`crate::exec`]，与数据库管理共用同一套超时与输出截断。
//!
//! 启动与停止不在这里，那些交给进程管理。改配置与重载由 `daemon.webstack.write`
//! 统一开关：关闭时仍可列出实例、查看站点与校验配置。

mod caddy;
mod edit;
pub mod nginx;
mod probe;

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config;

/// 版本探测结果的缓存时长：二进制不变，重复列出实例时不必反复起进程。
const VERSION_TTL: Duration = Duration::from_secs(60);

/// 支持的引擎。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Nginx,
    OpenResty,
    Caddy,
}

impl Engine {
    /// 解析配置里的 `kind`，大小写与首尾空白都不计较。
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "nginx" => Some(Self::Nginx),
            "openresty" => Some(Self::OpenResty),
            "caddy" => Some(Self::Caddy),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Nginx => "nginx",
            Self::OpenResty => "openresty",
            Self::Caddy => "caddy",
        }
    }

    /// nginx 与 OpenResty 共用一套配置语法与命令行。
    #[must_use]
    pub fn is_nginx_family(self) -> bool {
        !matches!(self, Self::Caddy)
    }

    #[must_use]
    pub fn is_caddy(self) -> bool {
        matches!(self, Self::Caddy)
    }

    /// 未显式指定配置时，按安装惯例猜的配置文件名。
    #[must_use]
    pub fn default_config_name(self) -> &'static str {
        match self {
            Self::Caddy => "Caddyfile",
            Self::Nginx | Self::OpenResty => "conf/nginx.conf",
        }
    }
}

/// `daemon.webstack` 配置段。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct WebStackConfig {
    /// 是否允许重载与修改配置。默认关闭：列出实例、查看站点与校验始终可用。
    #[serde(default)]
    pub write: bool,
    /// 显式登记的实例。为空时按常见安装位置自动发现。
    #[serde(default)]
    pub instances: Vec<InstanceConfig>,
}

/// 配置文件里登记的一个实例。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceConfig {
    /// 展示名与接口路径里的标识，必须唯一。
    pub name: String,
    /// `nginx` / `openresty` / `caddy`；留空时按二进制文件名判断。
    #[serde(default)]
    pub kind: Option<String>,
    /// 可执行文件；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub binary: Option<PathBuf>,
    /// 主配置；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub config: Option<PathBuf>,
    /// Caddy 的管理接口地址，如 `http://127.0.0.1:2019`；缺省用 Caddy 的默认值。
    #[serde(default)]
    pub admin: Option<String>,
}

/// 运行期实例：配置项补齐路径之后的结果。
#[derive(Debug, Clone)]
pub struct Instance {
    pub name: String,
    pub engine: Engine,
    pub binary: PathBuf,
    pub config: PathBuf,
    pub admin: Option<String>,
    /// 来自配置还是自动发现。
    pub configured: bool,
    /// 配置项本身的问题（二进制或配置不存在、kind 无法识别）；有值时不做探测。
    pub problem: Option<String>,
}

/// 站点：nginx 的一个 `server` 块，或 Caddyfile 的一个站点块。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Site {
    pub names: Vec<String>,
    pub listen: Vec<String>,
    pub root: Option<String>,
    pub upstream: Option<String>,
    pub ssl: bool,
    /// 站点点名的证书与私钥，路径已按配置所在目录补全。
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub certs: Vec<SiteCert>,
    /// 来源文件：相对配置根（主配置所在目录），越界时用绝对路径。
    pub file: String,
    pub line: usize,
}

/// 站点直接引用的证书文件；私钥可能写在另一行，也可能交由全局配置。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SiteCert {
    pub cert: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
}

/// 把配置里写的路径补成绝对路径：跳过多带变量的写法，相对路径以配置目录为基准。
fn resolve_config_path(value: &str, root: &Path) -> Option<String> {
    let value = value.trim().trim_matches(['"', '\'']);
    if value.is_empty() || value.contains('$') {
        return None;
    }
    let path = Path::new(value);
    let full = if path.is_absolute() {
        path.to_path_buf()
    } else {
        root.join(path)
    };
    Some(config::path_to_forward_slashes(&full))
}

/// 一次解析的结果：站点加告警（include 缺失之类不致命的问题）。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Parse {
    pub sites: Vec<Site>,
    pub warnings: Vec<String>,
}

/// 实例的对外视图。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceView {
    pub name: String,
    pub engine: String,
    pub binary: String,
    pub config: String,
    pub configured: bool,
    pub version: Option<String>,
    pub running: bool,
    pub pid: Option<u32>,
    pub listening: Vec<u16>,
    /// 解析到的站点数。详情里同名字段 `sites` 是明细，两个层级不能重名。
    pub site_count: usize,
    /// 配置文件读不到或主配置语法配不上时给原因；有值时站点数不可信。
    pub config_error: Option<String>,
    /// 配置能解析但存在需要提醒的地方（某个 include 缺失、语法局部错误），取第一条。
    pub config_warning: Option<String>,
    pub problem: Option<String>,
}

/// 实例详情：视图加站点明细与解析告警。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceDetail {
    #[serde(flatten)]
    pub view: InstanceView,
    pub sites: Vec<Site>,
    pub warnings: Vec<String>,
}

/// 校验或重载的结果。两者都保留命令与输出，失败时正文就是工具原话。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckReport {
    pub ok: bool,
    pub command: String,
    pub output: String,
    pub elapsed_ms: u64,
}

/// 读到的配置文件。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigFile {
    pub path: String,
    pub content: String,
    /// 超过读取上限时为 true，`content` 只保留开头一段。
    pub truncated: bool,
    pub bytes: u64,
}

/// 写入配置文件的结果：备份路径与写入后的校验结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ConfigSaved {
    pub path: String,
    pub backup: String,
    pub check: CheckReport,
}

/// 纳管的全部实例。放在 `AppState` 里，只读共享；版本缓存用互斥量保护。
pub struct WebStack {
    write: bool,
    instances: Vec<Instance>,
    problems: Vec<String>,
    versions: Mutex<HashMap<PathBuf, (Instant, Option<String>)>>,
}

impl WebStack {
    /// 按配置构建实例表；未登记实例时按常见安装位置自动发现。
    ///
    /// 配置项的问题只做记录，不阻止守护进程启动：一条写错的实例不该让整台机器
    /// 的进程管理停摆，面板里会把它连同原因一起列出来。
    #[must_use]
    pub fn new(settings: &WebStackConfig) -> Self {
        let mut problems = Vec::new();
        let mut instances = Vec::new();
        if settings.instances.is_empty() {
            instances = probe::discover();
        } else {
            for (index, item) in settings.instances.iter().enumerate() {
                match build(item) {
                    Ok(instance) => {
                        if instances
                            .iter()
                            .any(|known: &Instance| known.name == instance.name)
                        {
                            problems.push(format!(
                                "daemon.webstack.instances 第 {} 项的 name「{}」与前面的条目重复，已忽略",
                                index + 1,
                                instance.name
                            ));
                            continue;
                        }
                        instances.push(instance);
                    }
                    Err(reason) => problems.push(format!(
                        "daemon.webstack.instances 第 {} 项：{reason}",
                        index + 1
                    )),
                }
            }
        }
        Self {
            write: settings.write,
            instances,
            problems,
            versions: Mutex::new(HashMap::new()),
        }
    }

    /// 是否允许重载与修改配置。
    #[must_use]
    pub fn write(&self) -> bool {
        self.write
    }

    #[must_use]
    pub fn entries(&self) -> &[Instance] {
        &self.instances
    }

    #[must_use]
    pub fn problems(&self) -> &[String] {
        &self.problems
    }

    /// 全部实例的实时视图。
    #[must_use]
    pub fn list(&self) -> Vec<InstanceView> {
        self.instances
            .iter()
            .map(|item| self.view_of(item))
            .collect()
    }

    /// 单个实例的详情。
    ///
    /// # Errors
    /// 实例不存在时返回 [`crate::GuguError::NotFound`]。
    pub fn detail(&self, name: &str) -> crate::Result<InstanceDetail> {
        let instance = self.find(name)?;
        let view = self.view_of(instance);
        match self.sites(name) {
            Ok(parsed) => Ok(InstanceDetail {
                view,
                sites: parsed.sites,
                warnings: parsed.warnings,
            }),
            Err(error) => Err(error),
        }
    }

    /// 站点列表。
    ///
    /// # Errors
    /// 实例不存在、配置文件读不到或语法无法解析时返回对应错误。
    pub fn sites(&self, name: &str) -> crate::Result<Parse> {
        let instance = self.find(name)?;
        parse(instance)
    }

    /// 按名字取实例。
    ///
    /// # Errors
    /// 名字不在实例表里时返回 [`crate::GuguError::NotFound`]，正文列出已有实例。
    pub fn find(&self, name: &str) -> crate::Result<&Instance> {
        if let Some(found) = self.instances.iter().find(|item| item.name == name) {
            return Ok(found);
        }
        let known: Vec<&str> = self
            .instances
            .iter()
            .map(|item| item.name.as_str())
            .collect();
        let known = if known.is_empty() {
            "没有自动发现到实例，可在 daemon.webstack.instances 里登记".to_string()
        } else {
            format!("已登记：{}", known.join("、"))
        };
        Err(crate::GuguError::NotFound(format!(
            "没有名为 {name} 的 Web 服务器实例；{known}"
        )))
    }

    /// 版本探测带缓存：同一个二进制 60 秒内只起一次进程。
    fn version_of(&self, instance: &Instance) -> Option<String> {
        if let Ok(cache) = self.versions.lock() {
            if let Some((at, value)) = cache.get(&instance.binary) {
                if at.elapsed() < VERSION_TTL {
                    return value.clone();
                }
            }
        }
        let value = probe::version(instance);
        if let Ok(mut cache) = self.versions.lock() {
            cache.insert(instance.binary.clone(), (Instant::now(), value.clone()));
        }
        value
    }

    fn view_of(&self, instance: &Instance) -> InstanceView {
        let (version, status) = if instance.problem.is_some() {
            (None, probe::Status::default())
        } else {
            (self.version_of(instance), probe::status(instance))
        };
        let (site_count, config_error, config_warning) = if instance.problem.is_some() {
            (0, None, None)
        } else {
            match parse(instance) {
                Ok(parsed) => (parsed.sites.len(), None, parsed.warnings.first().cloned()),
                Err(error) => (0, Some(error.to_string()), None),
            }
        };
        InstanceView {
            name: instance.name.clone(),
            engine: instance.engine.as_str().to_string(),
            binary: config::path_to_forward_slashes(&instance.binary),
            config: config::path_to_forward_slashes(&instance.config),
            configured: instance.configured,
            version,
            running: status.running,
            pid: status.pid,
            listening: status.listening,
            site_count,
            config_error,
            config_warning,
            problem: instance.problem.clone(),
        }
    }
}

/// 把一条配置补齐成运行期实例。
fn build(item: &InstanceConfig) -> std::result::Result<Instance, String> {
    let name = item.name.trim();
    if name.is_empty() {
        return Err("name 不能为空".to_string());
    }
    if name.contains(['/', '\\']) || name.chars().any(char::is_control) {
        return Err(format!("name「{name}」不能包含斜杠或控制字符"));
    }
    if name != item.name {
        return Err(format!("name「{}」首尾有空白", item.name));
    }
    let binary = item
        .binary
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| format!("实例「{name}」缺少 binary"))?;
    let config_path = item
        .config
        .as_ref()
        .filter(|path| !path.as_os_str().is_empty())
        .ok_or_else(|| format!("实例「{name}」缺少 config"))?;

    let engine = if let Some(kind) = item
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
    {
        Engine::parse(kind).ok_or_else(|| {
            format!("实例「{name}」的 kind「{kind}」无法识别，只能是 nginx / openresty / caddy")
        })?
    } else {
        guess_engine(binary)
    };

    let mut problem = None;
    if !binary.is_file() {
        problem = Some(format!("找不到可执行文件 {}", binary.display()));
    } else if !config_path.is_file() {
        problem = Some(format!("找不到配置文件 {}", config_path.display()));
    }

    Ok(Instance {
        name: name.to_string(),
        engine,
        binary: binary.clone(),
        config: config_path.clone(),
        admin: item
            .admin
            .as_deref()
            .map(str::trim)
            .filter(|admin| !admin.is_empty())
            .map(str::to_string),
        configured: true,
        problem,
    })
}

/// 没写 `kind` 时按二进制路径判断：caddy / openresty 有明确特征，其余按 nginx 处理。
fn guess_engine(binary: &Path) -> Engine {
    let name = binary.to_string_lossy().to_ascii_lowercase();
    if name.contains("caddy") {
        Engine::Caddy
    } else if name.contains("openresty") {
        Engine::OpenResty
    } else {
        Engine::Nginx
    }
}

/// 解析实例的主配置，引擎不同走不同解析器。
fn parse(instance: &Instance) -> crate::Result<Parse> {
    if let Some(problem) = &instance.problem {
        return Err(crate::GuguError::ConfigInvalid(problem.clone()));
    }
    let parsed = if instance.engine.is_caddy() {
        caddy::parse(&instance.config)
    } else {
        nginx::parse(&instance.config)
    };
    parsed.map_err(|reason| {
        crate::GuguError::ConfigInvalid(format!(
            "解析 {} 失败: {reason}",
            config::path_to_forward_slashes(&instance.config)
        ))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings(entries: Vec<InstanceConfig>) -> WebStackConfig {
        WebStackConfig {
            write: false,
            instances: entries,
        }
    }

    #[test]
    fn names_are_forgiving_about_case_but_strict_about_shape() {
        assert_eq!(Engine::parse(" Nginx "), Some(Engine::Nginx));
        assert_eq!(Engine::parse("OpenResty"), Some(Engine::OpenResty));
        assert_eq!(Engine::parse("apache"), None);
        assert!(!Engine::Caddy.is_nginx_family());
        assert!(Engine::OpenResty.is_nginx_family());
    }

    #[test]
    fn a_missing_binary_is_reported_without_dropping_the_entry() {
        let stack = WebStack::new(&settings(vec![InstanceConfig {
            name: "main".to_string(),
            kind: Some("nginx".to_string()),
            binary: Some(PathBuf::from("/nonexistent/nginx")),
            config: Some(PathBuf::from("/nonexistent/nginx.conf")),
            admin: None,
        }]));
        assert_eq!(stack.entries().len(), 1);
        let view = &stack.list()[0];
        assert!(view
            .problem
            .as_deref()
            .is_some_and(|text| text.contains("可执行文件")));
        assert!(!view.running);
        assert_eq!(view.site_count, 0);
    }

    #[test]
    fn duplicated_names_keep_the_first_and_report_the_rest() {
        let entry = InstanceConfig {
            name: "main".to_string(),
            kind: Some("caddy".to_string()),
            binary: Some(PathBuf::from("/nonexistent/caddy")),
            config: Some(PathBuf::from("/nonexistent/Caddyfile")),
            admin: None,
        };
        let stack = WebStack::new(&settings(vec![entry.clone(), entry]));
        assert_eq!(stack.entries().len(), 1);
        assert_eq!(stack.problems().len(), 1);
        assert!(
            stack.problems()[0].contains("重复"),
            "{:?}",
            stack.problems()
        );
    }

    #[test]
    fn unknown_instances_list_what_is_available() {
        let stack = WebStack::new(&settings(vec![InstanceConfig {
            name: "main".to_string(),
            kind: Some("caddy".to_string()),
            binary: Some(PathBuf::from("/nonexistent/caddy")),
            config: Some(PathBuf::from("/nonexistent/Caddyfile")),
            admin: None,
        }]));
        let error = stack.find("ghost").expect_err("不存在的实例应报错");
        assert!(error.to_string().contains("main"), "{error}");
    }

    #[test]
    fn kind_can_be_inferred_from_the_binary_name() {
        assert_eq!(guess_engine(Path::new("/usr/bin/caddy")), Engine::Caddy);
        assert_eq!(
            guess_engine(Path::new("/usr/local/openresty/nginx/sbin/nginx")),
            Engine::OpenResty
        );
        assert_eq!(guess_engine(Path::new("nginx.exe")), Engine::Nginx);
    }
}
