// 视图注册表：导航顺序、标题文案、顶栏工具归属、生命周期与可用性都登记在这一份。
// 侧栏导航、标题栏与视图切换都读它；新增视图只改这里与 index.html 对应的 section。

import { agentActivate, agentDeactivate } from './agent/index.js';
import { auditActivate } from './audit.js';
import { dbstackActivate } from './dbstack/index.js';
import { filesActivate, filesDeactivate } from './files/index.js';
import { settingsActivate } from './settings/index.js';
import { terminalActivate, terminalDeactivate } from './terminal.js';
import { webstackActivate } from './webstack.js';

/// 顶栏里只对进程视图有意义的控件。
const PROCESS_TOOLS = ['search-box', 'btn-refresh', 'btn-add'];

export const VIEWS = {
    processes: {
        order: 1,
        dom: 'view-processes',
        title: '进程',
        sub: '受管进程的状态、资源与日志',
        tools: PROCESS_TOOLS,
        icon: '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path fill-rule="evenodd" d="M3 5a2 2 0 012-2h10a2 2 0 012 2v10a2 2 0 01-2 2H5a2 2 0 01-2-2V5zm3 2a1 1 0 000 2h8a1 1 0 100-2H6zm0 4a1 1 0 100 2h5a1 1 0 100-2H6z"/></svg>',
    },
    audit: {
        order: 2,
        dom: 'view-audit',
        title: '操作审计',
        sub: '谁在何时对哪个对象做了什么，写操作与管理动作都记录',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="currentColor" aria-hidden="true"><path fill-rule="evenodd" d="M6 2a1 1 0 00-1 1v1H4a2 2 0 00-2 2v10a2 2 0 002 2h12a2 2 0 002-2V6a2 2 0 00-2-2h-1V3a1 1 0 10-2 0v1H7V3a1 1 0 00-1-1zm-.5 9A1.5 1.5 0 017 9.5h.01a1.5 1.5 0 010 3H7a1.5 1.5 0 01-1.5-1.5zM11 9a1 1 0 100 2h3a1 1 0 100-2h-3zm-4.5 4a1.5 1.5 0 000 3h.01a1.5 1.5 0 000-3H6.5zM11 13a1 1 0 100 2h3a1 1 0 100-2h-3z"/></svg>',
        enter: auditActivate,
    },
    files: {
        order: 3,
        dom: 'view-files',
        title: '文件',
        sub: '白名单目录内的浏览、预览与上传下载',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><path d="M2.5 6.4a2 2 0 012-2h3l1.9 2h6.1a2 2 0 012 2v6.2a2 2 0 01-2 2h-11a2 2 0 01-2-2V6.4z"/></svg>',
        enter: filesActivate,
        leave: filesDeactivate,
    },
    web: {
        order: 4,
        dom: 'view-web',
        title: 'Web 服务',
        sub: 'nginx / OpenResty / Caddy 的实例、站点、校验与重载',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><circle cx="10" cy="10" r="7.5"/><path d="M2.5 10h15M10 2.5c2.2 2.3 3.3 4.8 3.3 7.5s-1.1 5.2-3.3 7.5C7.8 15.2 6.7 12.7 6.7 10S7.8 4.8 10 2.5z"/></svg>',
        enter: webstackActivate,
    },
    db: {
        order: 5,
        dom: 'view-db',
        title: '数据库',
        sub: 'MySQL / MariaDB / PostgreSQL / Redis / SQLite 的实例、参数、巡检、查询与备份',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><ellipse cx="10" cy="5" rx="6" ry="2.6"/><path d="M4 5v10c0 1.4 2.7 2.6 6 2.6s6-1.2 6-2.6V5M4 10c0 1.4 2.7 2.6 6 2.6s6-1.2 6-2.6"/></svg>',
        enter: dbstackActivate,
    },
    terminal: {
        order: 6,
        dom: 'view-terminal',
        title: '终端',
        sub: '本机 PTY 会话，关闭页面即结束',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><rect x="2" y="3.5" width="16" height="13" rx="2"/><path d="M6 8l2.4 2-2.4 2M11 12h3"/></svg>',
        enter: terminalActivate,
        leave: terminalDeactivate,
        available: (node) => node === 'local',
        blocked: '终端只在本机可用，切回本机后再打开',
    },
    agent: {
        order: 7,
        dom: 'view-agent',
        title: 'agent',
        sub: 'ACP agent 会话：驱动外部 agent，按档位决定它能做什么',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><rect x="2.5" y="5" width="15" height="11" rx="3"/><circle cx="7.5" cy="10.5" r="1.2" fill="currentColor" stroke="none"/><circle cx="12.5" cy="10.5" r="1.2" fill="currentColor" stroke="none"/><path d="M10 5V2.5"/></svg>',
        enter: agentActivate,
        leave: agentDeactivate,
    },
    settings: {
        order: 8,
        dom: 'view-settings',
        title: '设置',
        sub: '守护进程、访问控制、agent 与更新的配置都在这里管理',
        tools: [],
        icon: '<svg viewBox="0 0 20 20" fill="none" stroke="currentColor" stroke-width="1.6" aria-hidden="true"><circle cx="10" cy="10" r="2.6"/><path d="M10 2.5v2M10 15.5v2M2.5 10h2M15.5 10h2M4.7 4.7l1.4 1.4M13.9 13.9l1.4 1.4M15.3 4.7l-1.4 1.4M6.1 13.9l-1.4 1.4"/></svg>',
        enter: settingsActivate,
    },
};

/// 按导航顺序排列的 [key, meta]，侧栏与切换逻辑共用。
export function viewEntries() {
    return Object.entries(VIEWS).sort((a, b) => a[1].order - b[1].order);
}

/// 未知 key 一律按进程视图处理，避免标题栏空着。
export function viewMeta(key) {
    return VIEWS[key] || VIEWS.processes;
}

/// 视图在当前节点上是否可用：未声明 available 的视图一律可用。
export function viewAvailable(key, node) {
    const view = VIEWS[key];
    if (!view) return false;
    return view.available ? view.available(node) : true;
}
