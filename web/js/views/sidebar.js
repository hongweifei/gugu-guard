// 侧栏：品牌、节点切换、视图导航与连接状态。

import { $, clear, el } from '../ui/dom.js';
import { hubApi } from '../core/api.js';
import { setNodes, state, subscribe } from '../core/state.js';
import { toast } from '../ui/toast.js';
import { viewAvailable, viewEntries, viewMeta } from './registry.js';

let hooks = { onNodeChange: () => {}, onNavigate: () => {} };
let activeView = 'processes';

export function initSidebar(config) {
    hooks = { ...hooks, ...config };

    renderNav();

    const button = $('node-button');
    button.addEventListener('click', () => {
        const menu = $('node-menu');
        const open = menu.hidden;
        menu.hidden = !open;
        button.setAttribute('aria-expanded', String(open));
    });

    document.addEventListener('click', (event) => {
        if (event.target.closest('.node-switch')) return;
        $('node-menu').hidden = true;
        $('node-button').setAttribute('aria-expanded', 'false');
    });

    subscribe((reason) => {
        if (reason === 'nodes' || reason === 'node' || reason === 'live') renderSidebar();
    });
    renderSidebar();
}

/// 导航项按注册表的顺序与图标生成，页面里只留一个空容器。
function renderNav() {
    const nav = document.querySelector('.nav');
    clear(nav);
    for (const [key, meta] of viewEntries()) {
        const button = el('button', {
            type: 'button',
            class: 'nav-item',
            'data-view': key,
            onclick: () => {
                if (button.disabled) return;
                hooks.onNavigate(key);
            },
        });
        button.insertAdjacentHTML('afterbegin', meta.icon);
        button.append(el('span', { text: meta.title }));
        nav.append(button);
    }
}

/// 节点表来自中心节点自身，与当前所选节点无关；取不到时保留本机一项。
export async function loadNodes() {
    try {
        const data = await hubApi('GET', '/nodes');
        setNodes(data?.nodes || []);
    } catch {
        // 认证失败由登录流程处理；网络抖动保留上一次的表。
    }
}

export function setActiveView(view) {
    activeView = view;
    renderNavState();
    const meta = viewMeta(view);
    $('view-title').textContent = meta.title;
    $('view-sub').textContent = meta.sub;
}

/// 导航项的选中态与可用性：节点不适合的视图直接禁用并给出原因。
function renderNavState() {
    for (const [key, meta] of viewEntries()) {
        const button = document.querySelector(`.nav-item[data-view="${key}"]`);
        if (!button) continue;
        if (key === activeView) button.setAttribute('aria-current', 'page');
        else button.removeAttribute('aria-current');
        const usable = viewAvailable(key, state.node);
        button.disabled = !usable;
        button.title = usable ? '' : (meta.blocked || '');
    }
}

function renderSidebar() {
    const current = state.nodes.find((node) => node.id === state.node);
    const local = state.nodes.find((node) => node.local);
    const name = current?.name || (state.node === 'local' ? local?.name || '本机' : state.node);
    $('node-name').textContent = name;

    const meta = $('node-meta');
    if (!current || current.local) {
        meta.textContent = current?.hostname || 'local';
    } else if (current.online) {
        meta.textContent = current.latency_ms != null ? `在线 · ${current.latency_ms} ms` : '在线';
    } else {
        meta.textContent = '离线';
    }

    const dot = $('node-dot');
    if (!current || current.local) dot.dataset.kind = 'local';
    else dot.dataset.kind = current.online ? 'online' : 'offline';

    renderNodeMenu();
    renderNavState();
    renderConnection();
}

function renderNodeMenu() {
    const menu = $('node-menu');
    const nodes = state.nodes.length
        ? state.nodes
        : [{ id: 'local', name: '本机', local: true, online: true }];
    clear(menu);
    for (const node of nodes) {
        const option = el('button', {
            type: 'button',
            class: 'node-option',
            role: 'option',
            'aria-selected': String(node.id === state.node),
            onclick: () => {
                menu.hidden = true;
                $('node-button').setAttribute('aria-expanded', 'false');
                if (node.id === state.node) return;
                hooks.onNodeChange(node.id);
            },
        }, [
            el('span', {
                class: 'dot',
                'data-kind': node.local ? 'local' : (node.online ? 'online' : 'offline'),
            }),
            el('span', { class: 'node-option-text' }, [
                el('span', { class: 'node-option-name', text: node.local ? `${node.name}（本机）` : node.name }),
                el('span', {
                    class: 'node-option-meta',
                    text: node.local
                        ? (node.hostname || 'local')
                        : (node.online
                            ? `在线${node.latency_ms != null ? ` · ${node.latency_ms} ms` : ''}`
                            : (node.last_error || '离线')),
                }),
            ]),
        ]);
        menu.append(option);
    }
}

function renderConnection() {
    const conn = $('conn-state');
    conn.dataset.state = state.live;
    $('conn-text').textContent = state.live === 'open'
        ? '实时连接'
        : (state.live === 'connecting' ? '连接中' : '连接断开');
    $('build-info').textContent = state.version ? `v${state.version}` : '';
}

export function notifyNodeUnreachable(node) {
    toast(`节点 ${node?.name || state.node} 暂时读不到进程列表`, 'error');
}
