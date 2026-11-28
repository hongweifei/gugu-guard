// 视图注册表：DOM 容器、侧栏导航与标题栏文案的唯一来源。
// 新增视图：这里加一项 → index.html 放对应 id 的 section → main.js 的 VIEW_HOOKS 挂生命周期。

export const VIEWS = {
    processes: {
        dom: 'view-processes',
        title: '进程',
        sub: '受管进程的状态、资源与日志',
    },
    files: {
        dom: 'view-files',
        title: '文件',
        sub: '白名单目录内的浏览、预览与上传下载',
    },
    web: {
        dom: 'view-web',
        title: 'Web 服务',
        sub: 'nginx / OpenResty / Caddy 的实例、站点、校验与重载',
    },
    db: {
        dom: 'view-db',
        title: '数据库',
        sub: 'MySQL / MariaDB / PostgreSQL / Redis / SQLite 的实例、参数与巡检',
    },
    audit: {
        dom: 'view-audit',
        title: '操作审计',
        sub: '谁在何时对哪个进程做了什么，写操作才记录',
    },
    terminal: {
        dom: 'view-terminal',
        title: '终端',
        sub: '本机 PTY 会话，关闭页面即结束',
    },
};

/// 视图 key，按侧栏展示顺序。
export const VIEW_KEYS = Object.keys(VIEWS);

/// 未知 key 一律按进程视图处理，避免标题栏空着。
export function viewMeta(key) {
    return VIEWS[key] || VIEWS.processes;
}
