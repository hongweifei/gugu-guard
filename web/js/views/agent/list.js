// 会话列表：左侧一列，一个会话一张卡片。
// 卡片四段与 Web 服务、数据库两个视图同构，样式复用 master-item。

import { clear, el } from '../../ui/dom.js';

/// 状态到状态点与徽章的映射；agent 侧的状态名与进程不完全一样。
const STATUS = {
    ready: { dot: 'running', badge: '就绪', tone: 'badge-ok' },
    busy: { dot: 'starting', badge: '运行中', tone: 'badge-info' },
    connecting: { dot: 'starting', badge: '连接中', tone: 'badge-warn' },
    closed: { dot: 'stopped', badge: '已关闭', tone: 'badge-idle' },
    failed: { dot: 'failed', badge: '失败', tone: 'badge-bad' },
};

function statusOf(meta) {
    return STATUS[meta.status] || { dot: 'stopped', badge: meta.status, tone: 'badge-idle' };
}

function shortId(id) {
    return id.length > 12 ? `${id.slice(0, 8)}…` : id;
}

export function renderSessions(list, sessions, selected, onPick) {
    clear(list);
    for (const meta of sessions) {
        const status = statusOf(meta);
        const title = meta.title || shortId(meta.id);
        list.append(el('button', {
            type: 'button',
            class: 'master-item',
            'aria-pressed': String(meta.id === selected),
            onclick: () => onPick(meta.id),
        }, [
            el('span', { class: 'master-item-top' }, [
                el('span', { class: 'dot', dataset: { state: status.dot } }),
                el('span', { class: 'master-item-name', text: title }),
                el('span', { class: `badge ${status.tone}`, text: status.badge }),
            ]),
            el('span', {
                class: 'master-item-meta mono',
                text: `${meta.agent_label || meta.agent} · ${meta.node_label || meta.node} · ${meta.policy}`,
            }),
            el('span', {
                class: 'master-item-sub',
                text: `${meta.turns} 轮 · ${stamp(meta.updated_at)}`,
            }),
            meta.note && meta.note !== status.badge
                ? el('span', { class: 'master-item-bad', text: meta.note })
                : null,
        ]));
    }
}

function stamp(at) {
    const time = new Date(at);
    if (Number.isNaN(time.getTime())) return '';
    const pad = (value) => String(value).padStart(2, '0');
    return `${pad(time.getMonth() + 1)}-${pad(time.getDate())} ${pad(time.getHours())}:${pad(time.getMinutes())}`;
}
