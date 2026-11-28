// 实例卡片的四段内容：状态点、徽章、参数行与副标题。

import { FILE_ENGINE } from './store.js';

export function describe(item) {
    const state = stateOf(item);
    return {
        state,
        badge: badgeText(item),
        tone: state === 'running' ? 'badge-ok' : 'badge-idle',
        meta: label(item),
        sub: subtitle(item),
        problem: item.problem || item.config_error || null,
    };
}

export function label(item) {
    return item.version ? `${item.engine} ${item.version}` : item.engine;
}

function subtitle(item) {
    const parts = [];
    const endpoint = endpointOf(item);
    if (endpoint) parts.push(endpoint);
    if (item.engine !== FILE_ENGINE) parts.push(`${item.connections ?? 0} 个连接`);
    if (item.database && item.engine === FILE_ENGINE) parts.push('库文件已登记');
    return parts.join(' · ') || '未见监听端点';
}

/// 端点：主机加端口优先，其次端口，最后退到套接字。
export function endpointOf(item) {
    if (item.host && item.port) return `${item.host}:${item.port}`;
    if (item.port) return `端口 ${item.port}`;
    return item.socket || '';
}

/// SQLite 以库文件是否可读作为状态；其余引擎看进程是否在跑。
function stateOf(item) {
    if (item.problem) return 'stopped';
    if (item.engine === FILE_ENGINE) return item.config_error ? 'stopped' : 'running';
    return item.running ? 'running' : 'stopped';
}

function badgeText(item) {
    if (item.problem) return '不可用';
    if (item.engine === FILE_ENGINE) return item.config_error ? '文件不可读' : '库文件';
    return item.running ? '运行中' : '已停止';
}
