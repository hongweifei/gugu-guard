use thiserror::Error;

#[derive(Error, Debug)]
pub enum GuguError {
    #[error("进程 '{0}' 未找到")]
    ProcessNotFound(String),
    #[error("进程 '{0}' 已在运行")]
    AlreadyRunning(String),
    #[error("进程 '{0}' 未运行")]
    NotRunning(String),
    #[error("启动进程 '{0}' 失败: {1}")]
    StartFailed(String, String),
    #[error("配置错误: {0}")]
    ConfigError(String),
    #[error("IO 错误: {0}")]
    Io(#[from] std::io::Error),
    #[error("未授权: 无效或缺失 API Key")]
    Unauthorized,
    #[error("路径不在 daemon.web.fs_roots 允许的范围内: {0}")]
    PathDenied(String),
    /// 远端节点已经给出的完整拒绝文案：中心节点原样转发，不再套本地前缀。
    #[error("{0}")]
    PathRefused(String),
    #[error("{0}")]
    NotFound(String),
    #[error("{0}")]
    InvalidPath(String),
    /// 请求参数不合法：正文说明哪个参数不行。用来把参数校验的字符串错误并进同一套出口。
    #[error("{0}")]
    BadRequest(String),
    /// 服务端自身状态不满足请求：与请求内容无关，修好服务端才能成功。
    #[error("{0}")]
    Internal(String),
    /// 请求体总量超过配置的上传上限：服务端在写盘前或写盘中放弃这次上传。
    #[error("{0}")]
    TooLarge(String),
    #[error("文件管理处于只读模式：在 gugu.toml 里把 daemon.web.fs_write 设为 true 才能修改文件")]
    ReadOnly,
    /// 设置页保存被拒：正文说明是哪一条门槛没过。
    #[error("配置保存被拒：{0}")]
    ConfigReadOnly(String),
    /// Web 服务器实例的配置或重载被拒：写开关关闭。
    #[error("Web 服务器管理处于只读模式：在 gugu.toml 里把 daemon.webstack.write 设为 true 才能重载或修改配置")]
    WebReadOnly,
    /// 目标文件落在实例配置目录之外。
    #[error("路径不在 Web 服务器配置目录之内: {0}")]
    WebPathDenied(String),
    /// 校验或重载失败：正文是工具原话，便于直接贴进工单。
    #[error("{0}")]
    WebFailed(String),
    /// 数据库管理处于只读模式：写配置、恢复备份与写语句都被拒。
    #[error("数据库管理处于只读模式：在 gugu.toml 里把 daemon.dbstack.write 设为 true 才能改配置、恢复备份或执行写语句")]
    DbReadOnly,
    /// 目标文件落在实例配置目录或备份目录之外。
    #[error("路径不在数据库实例的允许范围内: {0}")]
    DbPathDenied(String),
    /// 客户端命令或备份流程失败：正文是工具原话。
    #[error("{0}")]
    DbFailed(String),
    /// 本机缺少调用数据库所需的客户端或环境变量：装好或补齐配置就能恢复。
    #[error("{0}")]
    DbUnavailable(String),
    /// 配置语法或内容不合法：写入后校验失败也走这里。
    #[error("{0}")]
    ConfigInvalid(String),
    #[error("循环依赖检测: {0}")]
    CyclicDependency(String),
}

pub type Result<T> = std::result::Result<T, GuguError>;
