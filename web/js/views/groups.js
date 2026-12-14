// 分组条：按分组筛选，并在分组上直接批量启停。
// 分组来自进程列表本身，没有独立配置；条本身可折叠，刷新沿用进程列表的刷新动作。

import { $, busy, clear, el } from '../ui/dom.js';
import { api } from '../core/api.js';
import { setGroupFilter, state, subscribe } from '../core/state.js';
import { icon } from '../ui/icons.js';
import { toast } from '../ui/toast.js';

let hooks = { onRefresh: async () => {} };
let collapsed = false;
let signature = '';

/// 分组批量操作沿用进程行的图标，避免用「▶ ■ ↻」这种在不同字体下大小不一的字符。
const ACTION_ICONS = { start: 'play', stop: 'stop', restart: 'restart' };

export function initGroups(config = {}) {
    hooks = { ...hooks, ...config };
    subscribe((reason) => {
        if (reason === 'processes') renderGroups();
        else if (reason === 'filters') syncSelection();
    });
    renderGroups();
}

function groupCounts() {
    const map = new Map();
    for (const process of state.processes) {
        if (!process.group) continue;
        map.set(process.group, (map.get(process.group) || 0) + 1);
    }
    return [...map.entries()].sort((a, b) => a[0].localeCompare(b[0]));
}

function renderGroups() {
    const bar = $('groups');
    const groups = groupCounts();
    if (!groups.length) {
        bar.hidden = true;
        signature = '';
        return;
    }
    bar.hidden = false;

    const nextSignature = groups.map(([name, count]) => `${name}\u0000${count}`).join('\u0001');
    if (nextSignature === signature) {
        syncSelection();
        return;
    }
    signature = nextSignature;
    clear(bar);
    bar.append(
        el('div', { class: 'groups-head' }, [
            el('span', { class: 'groups-title' }, [
                el('span', { class: 'groups-title-icon', html: icon('layers', 15) }),
                el('span', { text: '分组' }),
            ]),
            el('span', { class: 'groups-summary', id: 'groups-summary' }),
            el('span', { class: 'groups-tools' }, [
                el('button', {
                    type: 'button',
                    class: 'btn btn-sm groups-toggle',
                    'aria-expanded': String(!collapsed),
                    'aria-controls': 'groups-list',
                    title: collapsed ? '展开分组列表' : '收起分组列表',
                    onclick: toggleCollapse,
                }, [
                    el('span', { class: 'groups-caret', html: icon('chevron', 13) }),
                    el('span', { class: 'groups-toggle-text', text: collapsed ? '展开' : '收起' }),
                ]),
                el('button', {
                    type: 'button',
                    class: 'btn btn-sm groups-refresh',
                    title: '刷新进程状态',
                    onclick: refreshGroups,
                }, [
                    el('span', { class: 'groups-refresh-icon', html: icon('refresh', 14) }),
                    el('span', { text: '刷新' }),
                ]),
            ]),
        ]),
        el('div', {
            class: 'groups-list',
            id: 'groups-list',
            role: 'group',
            'aria-label': '按分组筛选进程',
            hidden: collapsed,
        }, [
            filterButton('', '全部', state.processes.length),
            ...groups.map(([name, count]) => el('div', {
                class: 'group-card',
                role: 'group',
                'aria-label': `${name} 分组，${count} 个进程`,
            }, [
                filterButton(name, name, count),
                el('span', { class: 'group-actions' }, [
                    actionButton('start', name),
                    actionButton('stop', name),
                    actionButton('restart', name),
                ]),
            ])),
        ]),
    );
    syncSelection();
}

function filterButton(value, label, count) {
    return el('button', {
        type: 'button',
        class: 'group-pill',
        'data-group': value,
        'aria-pressed': String((state.groupFilter || '') === value),
        onclick: () => setGroupFilter(value || null),
    }, [
        el('span', { class: 'group-pill-name', text: label }),
        el('span', { class: 'group-pill-count', text: String(count) }),
    ]);
}

function actionButton(act, group) {
    return el('button', {
        type: 'button',
        class: 'group-act',
        'data-act': act,
        title: `${act === 'start' ? '启动' : act === 'stop' ? '停止' : '重启'} ${group} 分组的进程`,
        'aria-label': `${act === 'start' ? '启动' : act === 'stop' ? '停止' : '重启'} ${group} 分组`,
        onclick: (event) => {
            event.stopPropagation();
            runGroupAction(act, group, event.currentTarget);
        },
    }, [
        el('span', { class: 'group-act-icon', html: icon(ACTION_ICONS[act], 12) }),
        el('span', { text: act === 'start' ? '启动' : act === 'stop' ? '停止' : '重启' }),
    ]);
}

/// 选中态与统计卡片同一套语义：`aria-pressed` 为真时使用强调色描边与浅底。
function syncSelection() {
    const bar = $('groups');
    if (bar.hidden) return;
    const active = state.groupFilter || '';
    for (const button of bar.querySelectorAll('.group-pill')) {
        button.setAttribute('aria-pressed', String(button.dataset.group === active));
    }
    const summary = bar.querySelector('.groups-summary');
    if (!summary) return;
    if (state.groupFilter) {
        const count = state.processes.filter((process) => process.group === state.groupFilter).length;
        summary.textContent = `筛选：${state.groupFilter} · ${count} 个进程`;
    } else {
        summary.textContent = `全部进程 · ${state.processes.length} 个`;
    }
}

function toggleCollapse() {
    collapsed = !collapsed;
    const bar = $('groups');
    const list = bar.querySelector('.groups-list');
    const button = bar.querySelector('.groups-toggle');
    if (list) list.hidden = collapsed;
    if (button) {
        button.setAttribute('aria-expanded', String(!collapsed));
        button.title = collapsed ? '展开分组列表' : '收起分组列表';
        const text = button.querySelector('.groups-toggle-text');
        if (text) text.textContent = collapsed ? '展开' : '收起';
    }
}

async function refreshGroups(event) {
    const button = event.currentTarget;
    busy(button, true);
    try {
        const ok = await hooks.onRefresh();
        if (ok !== false) toast('进程状态已刷新', 'success');
    } catch (error) {
        toast(error.message || '刷新进程状态失败', 'error');
    } finally {
        busy(button, false);
    }
}

async function runGroupAction(act, group, button) {
    busy(button, true);
    try {
        const result = await api('POST', `/groups/${encodeURIComponent(group)}/${act}`);
        toast(result?.message || '操作完成', result?.failed > 0 ? 'error' : 'success');
    } catch (error) {
        toast(error.message || '分组操作失败', 'error');
    } finally {
        busy(button, false);
    }
}
