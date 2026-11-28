//! 数据库实例（MySQL / MariaDB / PostgreSQL / Redis / SQLite）的巡检与管理。
//!
//! 与 [`crate::webstack`] 同构：实例来自 `daemon.dbstack`，未登记时按常见安装位置
//! 自动发现；配置写错只记录问题，不阻止守护进程启动。
//!
//! 只读能力（默认全部开放）：列实例、版本、端口与连接数、配置关键参数、静态检查、
//! 配置预览（口令脱敏）。写能力由 `daemon.dbstack.write` 统一开关：改配置、执行写语句、
//! 恢复备份。启停不在这里，交给进程管理，实例用 `process` 关联受管进程名。
//!
//! 子模块分工：
//! - [`parse`]：三种配置文法的词法层（ini、`key = value`、空格分隔）
//! - [`mysql`] / [`postgres`] / [`redis`] / [`sqlite`]：各引擎的关键参数与静态检查
//! - [`probe`]：候选路径、版本、PID 与监听端口
//! - [`redact`]：配置预览的口令遮盖

mod backup;
mod mysql;
mod parse;
mod postgres;
mod probe;
mod query;
mod redact;
mod redis;
mod sqlite;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::config;

/// 版本探测结果的缓存时长：二进制不变，反复列实例时不必反复起进程。
const VERSION_TTL: Duration = Duration::from_secs(60);
/// 单个配置文件的预览上限。
const MAX_CONFIG: u64 = 2 * 1024 * 1024;

/// 支持的引擎。
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Engine {
    Mysql,
    MariaDb,
    Postgres,
    Redis,
    Sqlite,
}

impl Engine {
    /// 解析配置里的 `kind`，大小写与首尾空白都不计较。
    #[must_use]
    pub fn parse(token: &str) -> Option<Self> {
        match token.trim().to_ascii_lowercase().as_str() {
            "mysql" => Some(Self::Mysql),
            "mariadb" | "maria" => Some(Self::MariaDb),
            "postgres" | "postgresql" | "pg" => Some(Self::Postgres),
            "redis" => Some(Self::Redis),
            "sqlite" | "sqlite3" => Some(Self::Sqlite),
            _ => None,
        }
    }

    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Mysql => "mysql",
            Self::MariaDb => "mariadb",
            Self::Postgres => "postgres",
            Self::Redis => "redis",
            Self::Sqlite => "sqlite",
        }
    }

    /// MySQL 与 MariaDB 共用 my.cnf 文法与客户端。
    #[must_use]
    pub fn is_mysql_family(self) -> bool {
        matches!(self, Self::Mysql | Self::MariaDb)
    }

    /// 是否有独立服务端进程；SQLite 是文件型，没有。
    #[must_use]
    pub fn has_server(self) -> bool {
        !matches!(self, Self::Sqlite)
    }

    #[must_use]
    pub fn default_port(self) -> Option<u16> {
        match self {
            Self::Mysql | Self::MariaDb => Some(3306),
            Self::Postgres => Some(5432),
            Self::Redis => Some(6379),
            Self::Sqlite => None,
        }
    }

    /// 未显式指定配置时，按安装惯例猜的文件名。
    #[must_use]
    pub fn config_name(self) -> Option<&'static str> {
        match self {
            Self::Mysql | Self::MariaDb => Some("my.cnf"),
            Self::Postgres => Some("postgresql.conf"),
            Self::Redis => Some("redis.conf"),
            Self::Sqlite => None,
        }
    }

    /// 服务端程序名；SQLite 没有。
    #[must_use]
    pub fn server_program(self) -> Option<&'static str> {
        match self {
            Self::Mysql => Some("mysqld"),
            Self::MariaDb => Some("mariadbd"),
            Self::Postgres => Some("postgres"),
            Self::Redis => Some("redis-server"),
            Self::Sqlite => None,
        }
    }

    /// 命令行客户端名：版本探测、查询控制台与导出都靠它。
    #[must_use]
    pub fn client_program(self) -> &'static str {
        match self {
            Self::Mysql | Self::MariaDb => "mysql",
            Self::Postgres => "psql",
            Self::Redis => "redis-cli",
            Self::Sqlite => "sqlite3",
        }
    }
}

/// `daemon.dbstack` 配置段。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DbStackConfig {
    /// 是否允许改配置、执行写语句与恢复备份。默认关闭：巡检与只读查询始终可用。
    #[serde(default)]
    pub write: bool,
    /// 备份落盘目录；相对路径以配置文件所在目录为基准，缺省为配置目录下的 `backups/db`。
    #[serde(default)]
    pub backup_dir: Option<PathBuf>,
    /// 每个实例保留的备份份数，超出时删最旧的。
    #[serde(default = "default_keep")]
    pub keep: usize,
    /// 显式登记的实例。为空时按常见安装位置自动发现。
    #[serde(default)]
    pub instances: Vec<InstanceConfig>,
}

fn default_keep() -> usize {
    7
}

impl Default for DbStackConfig {
    fn default() -> Self {
        Self {
            write: false,
            backup_dir: None,
            keep: default_keep(),
            instances: Vec::new(),
        }
    }
}

/// 配置文件里登记的一个实例。
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct InstanceConfig {
    /// 展示名与接口路径里的标识，必须唯一。
    pub name: String,
    /// `mysql` / `mariadb` / `postgres` / `redis` / `sqlite`；留空时按二进制或配置文件名判断。
    #[serde(default)]
    pub kind: Option<String>,
    /// 服务端可执行文件；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub binary: Option<PathBuf>,
    /// 主配置；相对路径以配置文件所在目录为基准。
    #[serde(default)]
    pub config: Option<PathBuf>,
    /// 数据目录；用于判断 PID 与磁盘占用。
    #[serde(default)]
    pub datadir: Option<PathBuf>,
    /// 监听端口；缺省取配置里的值，再退回引擎默认端口。
    #[serde(default)]
    pub port: Option<u16>,
    /// Unix 套接字路径；只用于展示与查询连接参数。
    #[serde(default)]
    pub socket: Option<String>,
    /// 连接主机，缺省 127.0.0.1。
    #[serde(default)]
    pub host: Option<String>,
    /// 连接用户。
    #[serde(default)]
    pub user: Option<String>,
    /// 口令所在环境变量的名字。口令本身不写进配置，也不回显。
    #[serde(default)]
    pub password_env: Option<String>,
    /// 默认库：MySQL / PostgreSQL 的库名；SQLite 是数据库文件路径。
    #[serde(default)]
    pub database: Option<String>,
    /// 关联的受管进程名，用于面板上的启停按钮。
    #[serde(default)]
    pub process: Option<String>,
}

/// 运行期实例：配置项补齐与归一化之后的结果。
#[derive(Debug, Clone)]
pub struct Instance {
    pub name: String,
    pub engine: Engine,
    pub binary: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub datadir: Option<PathBuf>,
    pub port: Option<u16>,
    pub socket: Option<String>,
    pub host: Option<String>,
    pub user: Option<String>,
    pub password_env: Option<String>,
    pub database: Option<String>,
    pub process: Option<String>,
    /// 来自配置还是自动发现。
    pub configured: bool,
    /// 配置项本身的问题（无法判断引擎、配置与库文件都缺、文件不存在）。
    pub problem: Option<String>,
}

/// 从配置里读出的一个关键参数。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Setting {
    pub key: String,
    pub value: String,
    /// 配置里的行号；SQLite 的文件头字段没有行号，记 0。
    pub line: usize,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub section: Option<String>,
}

impl Setting {
    /// 从词法层的一条键值生成展示用参数。
    fn from_entry(entry: &parse::Entry, section: Option<&str>) -> Self {
        Self {
            key: entry.key.clone(),
            value: entry.value.clone(),
            line: entry.line,
            section: section.map(str::to_string),
        }
    }
}

/// 检查项的级别。
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    Info,
    Warn,
    Error,
}

/// 一条检查结论。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Finding {
    pub level: Level,
    /// 稳定的机器可读标识，前端按它分组，不随文案变化。
    pub code: String,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub line: Option<usize>,
}

impl Finding {
    #[must_use]
    pub fn new(level: Level, code: &str, message: impl Into<String>) -> Self {
        Self {
            level,
            code: code.to_string(),
            message: message.into(),
            line: None,
        }
    }

    #[must_use]
    pub fn at(mut self, line: usize) -> Self {
        self.line = Some(line);
        self
    }

    /// 行号可能不适用（例如 Redis 的 bind 未写时仍要提示）：保持 None。
    #[must_use]
    pub fn at_opt(mut self, line: Option<usize>) -> Self {
        self.line = line;
        self
    }
}

/// 实例的对外视图。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceView {
    pub name: String,
    pub engine: String,
    pub binary: Option<String>,
    pub config: Option<String>,
    pub datadir: Option<String>,
    pub host: Option<String>,
    pub port: Option<u16>,
    pub socket: Option<String>,
    pub database: Option<String>,
    pub process: Option<String>,
    pub configured: bool,
    pub version: Option<String>,
    pub running: bool,
    pub pid: Option<u32>,
    pub listening: Vec<u16>,
    /// 监听端口上的已建立连接数：不用连库、不需要凭据。
    pub connections: u32,
    pub config_error: Option<String>,
    pub problem: Option<String>,
}

/// 实例详情：视图加关键参数与检查结论。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct InstanceDetail {
    #[serde(flatten)]
    pub view: InstanceView,
    pub settings: Vec<Setting>,
    pub findings: Vec<Finding>,
}

pub use backup::{BackupFile, BackupOutcome};
pub use query::{QueryRequest, QueryResult};

/// 一次校验的结果。
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CheckReport {
    pub ok: bool,
    pub engine: String,
    pub findings: Vec<Finding>,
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
    /// 是否有口令被遮盖。
    pub redacted: bool,
}

/// 纳管的全部实例。放在 `AppState` 里只读共享；版本缓存用互斥量保护。
pub struct DbStack {
    write: bool,
    backup_dir: PathBuf,
    keep: usize,
    instances: Vec<Instance>,
    problems: Vec<String>,
    versions: Mutex<HashMap<String, (Instant, Option<String>)>>,
}

impl DbStack {
    /// 按配置构建实例表；未登记实例时按常见安装位置自动发现。
    ///
    /// 配置项的问题只做记录，不阻止守护进程启动：一条写错的实例不该让整台机器
    /// 的巡检停摆，面板里会把它连同原因一起列出来。
    #[must_use]
    pub fn new(settings: &DbStackConfig) -> Self {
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
                                "daemon.dbstack.instances 第 {} 项的 name「{}」与前面的条目重复，已忽略",
                                index + 1,
                                instance.name
                            ));
                            continue;
                        }
                        instances.push(instance);
                    }
                    Err(reason) => problems.push(format!(
                        "daemon.dbstack.instances 第 {} 项：{reason}",
                        index + 1
                    )),
                }
            }
        }
        Self {
            write: settings.write,
            backup_dir: settings
                .backup_dir
                .clone()
                .unwrap_or_else(|| PathBuf::from("backups").join("db")),
            keep: settings.keep.clamp(1, 100),
            instances,
            problems,
            versions: Mutex::new(HashMap::new()),
        }
    }

    /// 是否允许改配置、写语句与恢复备份。
    #[must_use]
    pub fn write(&self) -> bool {
        self.write
    }

    /// 备份落盘目录。
    #[must_use]
    pub fn backup_dir(&self) -> &Path {
        &self.backup_dir
    }

    /// 每个实例保留的备份份数。
    #[must_use]
    pub fn keep(&self) -> usize {
        self.keep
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

    /// 单个实例的详情：视图 + 关键参数 + 检查结论。
    ///
    /// # Errors
    /// 实例不存在时返回 [`crate::GuguError::NotFound`]；配置读不到时返回
    /// [`crate::GuguError::ConfigInvalid`]。
    pub fn detail(&self, name: &str) -> crate::Result<InstanceDetail> {
        let instance = self.find(name)?;
        let view = self.view_of(instance);
        let (settings, findings) = self.inspect(instance)?;
        Ok(InstanceDetail {
            view,
            settings,
            findings,
        })
    }

    /// 重新校验：与详情同一套检查，只保留结论与耗时。
    ///
    /// # Errors
    /// 同 [`Self::detail`]。
    pub fn check(&self, name: &str) -> crate::Result<CheckReport> {
        let instance = self.find(name)?;
        let started = Instant::now();
        let (_, mut findings) = self.inspect(instance)?;
        if instance.engine == Engine::Sqlite {
            if let Some(finding) = sqlite::integrity(instance) {
                findings.push(finding);
            }
        }
        let ok = !findings.iter().any(|item| item.level == Level::Error);
        Ok(CheckReport {
            ok,
            engine: instance.engine.as_str().to_string(),
            findings,
            elapsed_ms: u64::try_from(started.elapsed().as_millis()).unwrap_or(u64::MAX),
        })
    }

    /// 配置预览：口令类键遮盖后再返回。
    ///
    /// `path` 为空时读实例主配置；给了路径时只允许落在主配置所在目录之内。
    ///
    /// # Errors
    /// 实例不存在、配置路径缺失或读不到时返回原因；SQLite 的库文件是二进制，拒绝预览；
    /// 预览路径越出配置目录时返回 [`crate::GuguError::DbPathDenied`]。
    pub fn read_config(&self, name: &str, path: Option<&str>) -> crate::Result<ConfigFile> {
        let instance = self.find(name)?;
        if instance.engine == Engine::Sqlite {
            return Err(crate::GuguError::BadRequest(
                "SQLite 是二进制数据库文件，不支持文本预览；用查询控制台查看结构".to_string(),
            ));
        }
        let config_path = instance.config.as_deref().ok_or_else(|| {
            crate::GuguError::ConfigInvalid(format!("实例「{name}」没有配置路径"))
        })?;
        let target = match path {
            Some(requested) => {
                let base = Path::new(config_path)
                    .parent()
                    .unwrap_or_else(|| Path::new("."));
                let candidate = Path::new(requested);
                let target = if candidate.is_absolute() {
                    candidate.to_path_buf()
                } else {
                    base.join(candidate)
                };
                confined(config_path, &target)?;
                target
            }
            None => PathBuf::from(config_path),
        };
        let (content, truncated, bytes) = read_head(&target, MAX_CONFIG)?;
        let (content, redacted) = redact::mask(&content, instance.engine);
        Ok(ConfigFile {
            path: config::path_to_forward_slashes(&target),
            content,
            truncated,
            bytes,
            redacted,
        })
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
            "没有自动发现到实例，可在 daemon.dbstack.instances 里登记".to_string()
        } else {
            format!("已登记：{}", known.join("、"))
        };
        Err(crate::GuguError::NotFound(format!(
            "没有名为 {name} 的数据库实例；{known}"
        )))
    }

    /// 在实例上执行一条语句：只读语句始终可用，写语句要 `daemon.dbstack.write` 打开。
    ///
    /// # Errors
    /// 实例不存在、语句为空或多条、写开关关闭、客户端缺失或执行失败时返回原因。
    pub fn query(
        &self,
        name: &str,
        request: &query::QueryRequest,
    ) -> crate::Result<query::QueryResult> {
        let instance = self.find(name)?;
        query::run(instance, request, self.write)
    }

    /// 导出一份备份；超出保留份数时顺带删掉最旧的。
    ///
    /// 备份只读数据、只写文件，因此不受 `daemon.dbstack.write` 限制：只读模式下
    /// 仍然可以为实例留一份快照。
    ///
    /// # Errors
    /// 实例不存在、导出工具缺失、导出失败或备份目录不可写时返回原因。
    pub fn backup(&self, name: &str) -> crate::Result<backup::BackupOutcome> {
        let instance = self.find(name)?;
        backup::create(instance, &self.backup_dir, self.keep)
    }

    /// 列出实例已有的备份。
    ///
    /// # Errors
    /// 实例不存在或备份目录读不了时返回原因。
    pub fn backups(&self, name: &str) -> crate::Result<Vec<backup::BackupFile>> {
        let instance = self.find(name)?;
        backup::list(instance, &self.backup_dir)
    }

    /// 用备份覆盖实例当前数据。写操作，受 `daemon.dbstack.write` 限制。
    ///
    /// # Errors
    /// 写开关关闭时返回 [`crate::GuguError::DbReadOnly`]；备份不属于该实例、
    /// 恢复失败或引擎不支持在线恢复时返回原因。
    pub fn restore(&self, name: &str, file: &str) -> crate::Result<String> {
        if !self.write {
            return Err(crate::GuguError::DbReadOnly);
        }
        let instance = self.find(name)?;
        backup::restore(instance, &self.backup_dir, file)
    }

    /// 删除一份备份。写操作，受 `daemon.dbstack.write` 限制。
    ///
    /// # Errors
    /// 写开关关闭时返回 [`crate::GuguError::DbReadOnly`]；文件名不属于该实例
    /// 或删除失败时返回原因。
    pub fn remove_backup(&self, name: &str, file: &str) -> crate::Result<()> {
        if !self.write {
            return Err(crate::GuguError::DbReadOnly);
        }
        let instance = self.find(name)?;
        backup::remove(instance, &self.backup_dir, file)
    }

    /// 版本探测带缓存：同一个二进制 60 秒内只起一次进程。
    fn version_of(&self, instance: &Instance) -> Option<String> {
        let key = instance
            .binary
            .as_ref()
            .map(|path| path.to_string_lossy().to_string())
            .unwrap_or_else(|| format!("client:{}", instance.engine.client_program()));
        if let Ok(cache) = self.versions.lock() {
            if let Some((at, value)) = cache.get(&key) {
                if at.elapsed() < VERSION_TTL {
                    return value.clone();
                }
            }
        }
        let value = probe::version(instance);
        if let Ok(mut cache) = self.versions.lock() {
            cache.insert(key, (Instant::now(), value.clone()));
        }
        value
    }

    fn view_of(&self, instance: &Instance) -> InstanceView {
        // 解析一次同时喂给端口判定与 config_error，列表不做重复读盘。
        let inspected = if instance.problem.is_some() {
            None
        } else {
            Some(self.inspect(instance))
        };
        let config_error = match &inspected {
            Some(Err(error)) => Some(error.to_string()),
            _ => None,
        };
        let ports = inspected
            .as_ref()
            .and_then(|outcome| outcome.as_ref().ok())
            .map(|(settings, _)| config_ports(settings))
            .unwrap_or_default();
        let (version, status) = if instance.problem.is_some() {
            (None, probe::Status::default())
        } else {
            (self.version_of(instance), probe::status(instance, &ports))
        };
        InstanceView {
            name: instance.name.clone(),
            engine: instance.engine.as_str().to_string(),
            binary: instance
                .binary
                .as_ref()
                .map(|path| config::path_to_forward_slashes(path)),
            config: instance
                .config
                .as_ref()
                .map(|path| config::path_to_forward_slashes(path)),
            datadir: instance
                .datadir
                .as_ref()
                .map(|path| config::path_to_forward_slashes(path)),
            host: instance.host.clone(),
            port: explicit_port(instance),
            socket: instance.socket.clone(),
            database: instance.database.clone(),
            process: instance.process.clone(),
            configured: instance.configured,
            version,
            running: status.running,
            pid: status.pid,
            listening: status.listening,
            connections: status.connections,
            config_error,
            problem: instance.problem.clone(),
        }
    }

    /// 解析配置并给出关键参数与检查结论。
    fn inspect(&self, instance: &Instance) -> crate::Result<(Vec<Setting>, Vec<Finding>)> {
        if let Some(problem) = &instance.problem {
            return Err(crate::GuguError::ConfigInvalid(problem.clone()));
        }
        let outcome = match instance.engine {
            Engine::Mysql | Engine::MariaDb => mysql::inspect(instance),
            Engine::Postgres => postgres::inspect(instance),
            Engine::Redis => redis::inspect(instance),
            Engine::Sqlite => sqlite::inspect(instance),
        };
        outcome.map_err(|reason| {
            crate::GuguError::ConfigInvalid(match instance.config.as_deref() {
                Some(path) => format!(
                    "解析 {} 失败: {reason}",
                    config::path_to_forward_slashes(path)
                ),
                None => reason,
            })
        })
    }
}

/// 对外声明的端口：配置项优先，其次配置里的值，最后引擎默认值。
fn explicit_port(instance: &Instance) -> Option<u16> {
    instance.port.or_else(|| instance.engine.default_port())
}

/// 配置里声明的监听端口，用于核对「端口是否真的在这个进程手里」。
fn config_ports(settings: &[Setting]) -> Vec<u16> {
    let mut ports = Vec::new();
    for setting in settings {
        if !parse::key_eq(&setting.key, "port") {
            continue;
        }
        if let Ok(port) = setting.value.trim().parse::<u16>() {
            if port != 0 && !ports.contains(&port) {
                ports.push(port);
            }
        }
    }
    ports
}

/// 定位一个客户端程序：实例 `binary` 的同目录优先，其次 PATH。
///
/// MySQL、PostgreSQL 的安装目录里服务端与客户端并列，因此同级目录能找到
/// `mysqldump` / `pg_dump`；找不到再退回 PATH。
pub(super) fn client_of(instance: &Instance, program: &str) -> crate::Result<PathBuf> {
    if let Some(binary) = &instance.binary {
        // 直接登记成客户端本身：文件名与客户端同名，或带 `-` 前缀的同族工具。
        let stem = binary
            .file_stem()
            .map(|stem| stem.to_string_lossy().to_ascii_lowercase())
            .unwrap_or_default();
        if stem == program || stem.starts_with(&format!("{program}-")) {
            return Ok(binary.clone());
        }
        // 服务端与客户端并列安装：在 binary 同目录里找客户端。
        if let Some(dir) = binary.parent() {
            for candidate in [dir.join(program), dir.join(format!("{program}.exe"))] {
                if candidate.is_file() {
                    return Ok(candidate);
                }
            }
        }
    }
    crate::exec::find_in_path(program).ok_or_else(|| {
        crate::GuguError::DbUnavailable(format!(
            "本机没有 {program}：装好 {program}，或把它的路径写进实例「{}」的 binary",
            instance.name
        ))
    })
}

/// 口令来自实例指定的环境变量；没有登记 `password_env` 时按无口令连接处理。
pub(super) fn password_of(instance: &Instance) -> crate::Result<Option<String>> {
    let Some(name) = instance.password_env.as_deref() else {
        return Ok(None);
    };
    let value = std::env::var(name).map_err(|_| {
        crate::GuguError::DbUnavailable(format!(
            "实例「{}」的 password_env 指向环境变量 {name}，但该变量没有值",
            instance.name
        ))
    })?;
    if value.is_empty() {
        return Err(crate::GuguError::DbUnavailable(format!(
            "环境变量 {name} 是空的"
        )));
    }
    Ok(Some(value))
}

/// 配置里的相对路径按配置文件所在目录解析；绝对路径原样返回。
pub(super) fn resolve_relative(config: &Path, value: &str) -> PathBuf {
    let path = Path::new(value);
    if path.is_absolute() {
        return path.to_path_buf();
    }
    config
        .parent()
        .map(|dir| dir.join(path))
        .unwrap_or_else(|| path.to_path_buf())
}

/// 预览范围限于主配置所在目录：相对路径指到目录外时拒绝。
fn confined(config: &Path, target: &Path) -> crate::Result<()> {
    let root = config.parent().unwrap_or_else(|| Path::new("."));
    if normalize(target).starts_with(normalize(root)) {
        return Ok(());
    }
    Err(crate::GuguError::DbPathDenied(target.display().to_string()))
}

/// 规范化路径：目标不存在时逐级向上找到存在的祖先，避免因 `canonicalize` 失败而误判。
fn normalize(path: &Path) -> PathBuf {
    if let Ok(real) = std::fs::canonicalize(path) {
        return real;
    }
    match (path.parent(), path.file_name()) {
        (Some(parent), Some(name)) => normalize(parent).join(name),
        _ => path.to_path_buf(),
    }
}

#[cfg(test)]
impl Instance {
    /// 测试用最小实例：只带引擎与配置路径，其余字段留空。
    pub(super) fn for_test(engine: Engine, config: PathBuf) -> Self {
        Self {
            name: "test".to_string(),
            engine,
            binary: None,
            config: Some(config),
            datadir: None,
            port: None,
            socket: None,
            host: None,
            user: None,
            password_env: None,
            database: None,
            process: None,
            configured: true,
            problem: None,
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

    let config = clean_path(item.config.as_ref());
    let binary = clean_path(item.binary.as_ref());
    let datadir = clean_path(item.datadir.as_ref());
    let engine = match item
        .kind
        .as_deref()
        .map(str::trim)
        .filter(|kind| !kind.is_empty())
    {
        Some(kind) => Engine::parse(kind).ok_or_else(|| {
            format!(
                "实例「{name}」的 kind「{kind}」无法识别，只能是 mysql / mariadb / postgres / redis / sqlite"
            )
        })?,
        None => guess_engine(binary.as_deref(), config.as_deref()).ok_or_else(|| {
            format!("实例「{name}」未写 kind，也无法从 binary 或 config 判断引擎")
        })?,
    };

    let database = clean_text(item.database.as_deref());
    let mut problem = None;
    if engine == Engine::Sqlite {
        if database.is_none() {
            problem = Some(format!(
                "实例「{name}」是 SQLite，必须在 database 里写数据库文件路径"
            ));
        }
    } else if config.is_none() {
        problem = Some(format!("实例「{name}」缺少 config"));
    } else if config.as_deref().is_some_and(|path| !path.is_file()) {
        problem = Some(format!(
            "找不到配置文件 {}",
            config
                .as_ref()
                .map(|p| p.display().to_string())
                .unwrap_or_default()
        ));
    }

    Ok(Instance {
        name: name.to_string(),
        engine,
        binary,
        config,
        datadir,
        port: item.port,
        socket: clean_text(item.socket.as_deref()),
        host: clean_text(item.host.as_deref()),
        user: clean_text(item.user.as_deref()),
        password_env: clean_text(item.password_env.as_deref()),
        database,
        process: clean_text(item.process.as_deref()),
        configured: true,
        problem,
    })
}

fn clean_path(path: Option<&PathBuf>) -> Option<PathBuf> {
    path.filter(|path| !path.as_os_str().is_empty()).cloned()
}

fn clean_text(value: Option<&str>) -> Option<String> {
    value
        .map(str::trim)
        .filter(|text| !text.is_empty())
        .map(str::to_string)
}

/// 没写 `kind` 时按二进制或配置文件名判断。
fn guess_engine(binary: Option<&Path>, config: Option<&Path>) -> Option<Engine> {
    let from_text = |text: &str| -> Option<Engine> {
        let lower = text.to_ascii_lowercase();
        if lower.contains("mariadb") {
            Some(Engine::MariaDb)
        } else if lower.contains("mysqld") || lower.ends_with("my.cnf") || lower.ends_with("my.ini")
        {
            Some(Engine::Mysql)
        } else if lower.contains("postgres") {
            Some(Engine::Postgres)
        } else if lower.contains("redis") {
            Some(Engine::Redis)
        } else if lower.contains("sqlite") {
            Some(Engine::Sqlite)
        } else {
            None
        }
    };
    binary
        .and_then(|path| from_text(&path.to_string_lossy()))
        .or_else(|| config.and_then(|path| from_text(&path.to_string_lossy())))
}

/// 读文件开头一段：上限之外只标记截断，不把整份配置读进内存。
fn read_head(path: &Path, limit: u64) -> crate::Result<(String, bool, u64)> {
    let mut file = std::fs::File::open(path)?;
    let bytes = file.metadata().map(|meta| meta.len()).unwrap_or(0);
    let mut buffer = Vec::new();
    file.by_ref().take(limit).read_to_end(&mut buffer)?;
    let truncated = bytes > limit;
    Ok((
        String::from_utf8_lossy(&buffer).to_string(),
        truncated,
        bytes,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn entry(name: &str, kind: &str, config: &str) -> InstanceConfig {
        InstanceConfig {
            name: name.to_string(),
            kind: Some(kind.to_string()),
            config: Some(PathBuf::from(config)),
            ..InstanceConfig::default()
        }
    }

    #[test]
    fn engine_names_are_forgiving_about_spelling() {
        assert_eq!(Engine::parse(" MariaDB "), Some(Engine::MariaDb));
        assert_eq!(Engine::parse("PostgreSQL"), Some(Engine::Postgres));
        assert_eq!(Engine::parse("pg"), Some(Engine::Postgres));
        assert_eq!(Engine::parse("sqlite3"), Some(Engine::Sqlite));
        assert_eq!(Engine::parse("oracle"), None);
    }

    #[test]
    fn engines_carry_their_own_defaults() {
        assert_eq!(Engine::Mysql.default_port(), Some(3306));
        assert_eq!(Engine::Postgres.default_port(), Some(5432));
        assert_eq!(Engine::Redis.default_port(), Some(6379));
        assert_eq!(Engine::Sqlite.default_port(), None);
        assert!(!Engine::Sqlite.has_server());
        assert_eq!(Engine::Mysql.client_program(), "mysql");
        assert_eq!(Engine::Redis.config_name(), Some("redis.conf"));
    }

    #[test]
    fn a_missing_config_is_reported_without_dropping_the_entry() {
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![entry("main", "mysql", "/nonexistent/my.cnf")],
            ..DbStackConfig::default()
        });
        assert_eq!(stack.entries().len(), 1);
        let view = &stack.list()[0];
        assert!(view
            .problem
            .as_deref()
            .is_some_and(|text| text.contains("找不到配置文件")));
        assert!(!view.running);
    }

    #[test]
    fn duplicated_names_keep_the_first_and_report_the_rest() {
        let item = entry("main", "redis", "/nonexistent/redis.conf");
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![item.clone(), item],
            ..DbStackConfig::default()
        });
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
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![entry("main", "redis", "/nonexistent/redis.conf")],
            ..DbStackConfig::default()
        });
        let error = stack.find("ghost").expect_err("不存在的实例应报错");
        assert!(error.to_string().contains("main"), "{error}");
    }

    #[test]
    fn sqlite_requires_a_database_file() {
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![InstanceConfig {
                name: "local".to_string(),
                kind: Some("sqlite".to_string()),
                ..InstanceConfig::default()
            }],
            ..DbStackConfig::default()
        });
        let view = &stack.list()[0];
        assert!(view
            .problem
            .as_deref()
            .is_some_and(|text| text.contains("database")));
    }

    #[test]
    fn engine_can_be_guessed_from_paths() {
        assert_eq!(
            guess_engine(Some(Path::new("/usr/sbin/mariadbd")), None),
            Some(Engine::MariaDb)
        );
        assert_eq!(
            guess_engine(
                None,
                Some(Path::new("/etc/postgresql/16/main/postgresql.conf"))
            ),
            Some(Engine::Postgres)
        );
        assert_eq!(
            guess_engine(Some(Path::new("/usr/bin/redis-server")), None),
            Some(Engine::Redis)
        );
        assert_eq!(guess_engine(Some(Path::new("/opt/app")), None), None);
    }

    #[test]
    fn config_preview_masks_secrets_and_stays_inside_the_config_dir() {
        let dir = crate::tests::support::tempdir();
        let conf_dir = dir.path().join("conf");
        std::fs::create_dir_all(&conf_dir).expect("建目录");
        let config = conf_dir.join("redis.conf");
        std::fs::write(&config, "port 6379\nrequirepass s3cret\n").expect("写配置");
        std::fs::write(dir.path().join("secret.txt"), "top-secret").expect("写外部文件");
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![entry("cache", "redis", &config.to_string_lossy())],
            ..DbStackConfig::default()
        });

        let file = stack.read_config("cache", None).expect("应能预览主配置");
        assert!(
            file.content.contains("requirepass ******"),
            "{}",
            file.content
        );
        assert!(file.redacted);
        assert!(!file.content.contains("s3cret"));

        let denied = stack
            .read_config("cache", Some("../secret.txt"))
            .expect_err("配置目录之外的文件应被拒");
        assert!(
            matches!(denied, crate::GuguError::DbPathDenied(_)),
            "{denied}"
        );
    }

    #[test]
    fn sqlite_preview_is_refused() {
        let dir = crate::tests::support::tempdir();
        let database = dir.path().join("app.db");
        std::fs::write(&database, vec![0_u8; 4096]).expect("写库文件");
        let stack = DbStack::new(&DbStackConfig {
            instances: vec![InstanceConfig {
                name: "local".to_string(),
                kind: Some("sqlite".to_string()),
                database: Some(database.to_string_lossy().to_string()),
                ..InstanceConfig::default()
            }],
            ..DbStackConfig::default()
        });
        let error = stack
            .read_config("local", None)
            .expect_err("二进制库文件不应预览");
        assert!(error.to_string().contains("SQLite"), "{error}");
    }

    #[test]
    fn names_reject_paths_and_control_characters() {
        let mut item = entry("bad/name", "redis", "/nonexistent/redis.conf");
        let error = DbStack::new(&DbStackConfig {
            instances: vec![item.clone()],
            ..DbStackConfig::default()
        });
        assert_eq!(error.entries().len(), 0);
        assert_eq!(error.problems().len(), 1);
        item.name = "legit".to_string();
        assert!(build(&item).is_ok());
    }
}
