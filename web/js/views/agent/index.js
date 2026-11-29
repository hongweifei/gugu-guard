// agent 视图：会话列表 + 对话区。
//
// 会话由中心节点持有，agent 子进程跟着会话所属的节点跑，因此这里的请求
// 一律走中心节点（hubApi），不跟随侧栏选中的节点；节点在新建会话时选定。

import { $, busy, el, show } from '../../ui/dom.js';
import { hubApi } from '../../core/api.js';
import { state } from '../../core/state.js';
import { confirmAction } from '../../ui/dialog.js';
import { isUnauthorized, reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { renderSessions } from './list.js';
import { appendRecord, renderHead, renderHistory, resetLog, syncCompose } from './chat.js';
import { openStream } from './stream.js';

const store = {
    overview: null,
    sessions: [],
    selected: null,
    meta: null,
    running: false,
};

/// 正在看的会话的事件流关闭函数；切会话或离开视图时调用。
let closeStream = () => {};

export function initAgent() {
    $('agent-refresh').addEventListener('click', () => load(true));
    $('agent-new-open').addEventListener('click', () => toggleForm(true));
    $('agent-form-cancel').addEventListener('click', () => toggleForm(false));
    $('agent-form').addEventListener('submit', (event) => {
        event.preventDefault();
        createSession();
    });
    $('agent-send').addEventListener('click', send);
    $('agent-cancel').addEventListener('click', cancel);
    $('agent-close').addEventListener('click', closeSession);
    $('agent-resume').addEventListener('click', resumeSession);
    $('agent-remove').addEventListener('click', removeSession);
    $('agent-input').addEventListener('keydown', (event) => {
        if (event.key === 'Enter' && !event.shiftKey) {
            event.preventDefault();
            send();
        }
    });
    renderList();
    sync();
}

/// 进入视图：每次都读一遍列表，配置可能在面板外被改过。
export async function agentActivate() {
    await load(false);
}

/// 离开视图：断开事件流，保留已选会话，回来时重新订阅。
export function agentDeactivate() {
    closeStream();
    closeStream = () => {};
}

async function load(announce) {
    const button = $('agent-refresh');
    if (announce) busy(button, true);
    try {
        await loadOverview();
        await loadSessions();
        if (store.selected && store.sessions.some((item) => item.id === store.selected)) {
            await openSession(store.selected);
        } else {
            store.selected = null;
            store.meta = null;
            closeStream();
            closeStream = () => {};
            resetLog();
            renderHead(null);
            renderList();
            sync();
        }
    } finally {
        if (announce) busy(button, false);
    }
}

async function loadOverview() {
    try {
        store.overview = await hubApi('GET', '/agent');
    } catch (error) {
        if (isUnauthorized(error)) return;
        store.overview = null;
        $('agent-mode').textContent = `读不到 agent 配置：${error.message}`;
        return;
    }
    renderMode();
    fillForm();
}

function renderMode() {
    const overview = store.overview;
    const mode = $('agent-mode');
    if (!overview) {
        mode.textContent = 'agent 配置读取失败';
        return;
    }
    if (!overview.enabled) {
        mode.textContent = 'agent 功能未启用：把 daemon.agent.enabled 设为 true 并登记 agent';
        return;
    }
    if (!overview.agents.length) {
        mode.textContent = '没有可用的 agent：在 [[daemon.agent.agents]] 里登记命令与参数';
        return;
    }
    const name = overview.local_name || '本机';
    const policies = (overview.allow || []).join(' / ') || '无';
    mode.textContent = `${overview.agents.length} 个 agent 可用 · 档位 ${policies} · 同时最多 ${overview.max_sessions} 个会话 · 中心节点 ${name}`;
}

/// 新建表单的三组选项；节点表可能还没加载，回退到本机一项。
function fillForm() {
    const overview = store.overview;
    if (!overview) return;

    const agentSelect = $('agent-form-agent');
    agentSelect.replaceChildren(...overview.agents.map((agent) => el('option', {
        value: agent.name,
        text: agent.label && agent.label !== agent.name ? `${agent.label}（${agent.name}）` : agent.name,
    })));
    if (!overview.agents.length) {
        agentSelect.append(el('option', { value: '', text: '没有可用的 agent' }));
    }
    agentSelect.disabled = !overview.agents.length;

    const policySelect = $('agent-form-policy');
    policySelect.replaceChildren(...(overview.allow || []).map((policy) => el('option', {
        value: policy,
        text: policyLabel(policy),
    })));
    policySelect.disabled = !(overview.allow || []).length;

    const nodeSelect = $('agent-form-node');
    const nodes = state.nodes.length
        ? state.nodes
        : [{ id: 'local', name: '本机', local: true, online: true }];
    nodeSelect.replaceChildren(...nodes.map((node) => el('option', {
        value: node.id,
        text: node.local ? `${node.name}（本机）` : `${node.name}${node.online ? '' : '（离线）'}`,
    })));

    const disabled = !overview.enabled || !overview.agents.length;
    $('agent-form-ok').disabled = disabled;
    $('agent-new-open').disabled = disabled;
}

function policyLabel(policy) {
    switch (policy) {
        case 'read-only': return '只读（可读文件，不改动）';
        case 'workspace': return '工作区内（读写与命令限工作目录）';
        case 'full': return '完全允许（按节点开关放行）';
        default: return policy;
    }
}

function toggleForm(open) {
    const form = $('agent-form');
    const want = open ?? form.hidden;
    form.hidden = !want;
    if (want) {
        form.scrollIntoView({ block: 'nearest' });
        $('agent-form-title').focus({ preventScroll: true });
    }
}

async function loadSessions() {
    try {
        const body = await hubApi('GET', '/agent/sessions');
        store.sessions = body?.sessions || [];
    } catch (error) {
        if (isUnauthorized(error)) return;
        store.sessions = [];
        toast(`读不到会话列表：${error.message}`, 'error');
    }
    renderList();
}

function renderList() {
    renderSessions($('agent-list'), store.sessions, store.selected, pick);
    show($('agent-list-empty'), store.sessions.length === 0);
}

async function createSession() {
    const button = $('agent-form-ok');
    const agent = $('agent-form-agent').value;
    if (!agent) {
        toast('没有可用的 agent', 'info');
        return;
    }
    const cwd = $('agent-form-cwd').value.trim();
    const title = $('agent-form-title').value.trim();
    busy(button, true);
    try {
        const meta = await hubApi('POST', '/agent/sessions', {
            agent,
            policy: $('agent-form-policy').value,
            node: $('agent-form-node').value,
            cwd: cwd || null,
            title: title || null,
        });
        toast(`会话已创建：${meta.title || meta.id}`, 'success');
        toggleForm(false);
        $('agent-form-cwd').value = '';
        $('agent-form-title').value = '';
        await loadSessions();
        await pick(meta.id, true);
    } catch (error) {
        reportError(error, '创建会话失败');
    } finally {
        busy(button, false);
    }
}

async function pick(id, force = false) {
    if (id === store.selected && !force) return;
    store.selected = id;
    store.meta = null;
    store.running = false;
    closeStream();
    closeStream = () => {};
    resetLog();
    show($('agent-empty'), false);
    renderList();
    await openSession(id);
}

/// 读详情、铺历史，再订阅事件流。
async function openSession(id) {
    let detail;
    try {
        detail = await hubApi('GET', `/agent/sessions/${encodeURIComponent(id)}?limit=300`);
    } catch (error) {
        if (isUnauthorized(error)) return;
        reportError(error, '读不到会话详情');
        return;
    }
    if (store.selected !== id) return;
    store.meta = detail.meta;
    store.running = detail.meta.status === 'busy';
    renderHead(detail.meta);
    show($('agent-log'), true);
    renderHistory(detail.events || []);
    sync();

    closeStream();
    closeStream = openStream(id, {
        onSnapshot: (meta) => {
            if (store.selected !== id) return;
            store.meta = meta;
            if (meta.status !== 'busy') store.running = false;
            renderHead(meta);
            sync();
            loadSessions();
        },
        onEvent: (record) => {
            if (store.selected !== id) return;
            appendRecord(record);
            if (record.type === 'status') {
                // 只按事件锁住输入，状态与能力字段一律以重新读到的元信息为准，
                // 免得拿旧字段渲染出「未声明 session/load」这类中间态。
                store.running = record.state === 'busy';
                sync();
                refreshMeta(id);
                return;
            }
            if (record.type === 'stop') refreshMeta(id);
            sync();
        },
        onLagged: (skipped) => {
            if (store.selected !== id) return;
            toast(`事件流落后，跳过了 ${skipped} 条，详情以刷新后的记录为准`, 'info');
        },
        onClose: (reason) => {
            if (store.selected !== id) return;
            $('agent-input-hint').textContent = `${reason}，点「刷新」重新订阅`;
        },
    });
}

/// 只更新元信息：用于动作结束后刷新头部与列表，不重铺对话。
async function refreshMeta(id) {
    try {
        const detail = await hubApi('GET', `/agent/sessions/${encodeURIComponent(id)}?limit=1`);
        if (store.selected !== id) return;
        store.meta = detail.meta;
        store.running = detail.meta.status === 'busy';
        renderHead(detail.meta);
        sync();
    } catch (error) {
        if (isUnauthorized(error)) return;
    }
    await loadSessions();
}

async function send() {
    const input = $('agent-input');
    const text = input.value.trim();
    const id = store.selected;
    if (!id || !text) return;
    if (store.meta?.status !== 'ready') {
        toast('会话当前不能发提示，等它就绪或先续接', 'info');
        return;
    }
    store.running = true;
    sync();
    input.value = '';
    try {
        await hubApi('POST', `/agent/sessions/${encodeURIComponent(id)}/prompt`, { text });
    } catch (error) {
        if (!isUnauthorized(error)) reportError(error, '发送失败');
        input.value = text;
    } finally {
        store.running = false;
        if (store.selected === id) {
            sync();
            refreshMeta(id);
        }
    }
}

async function cancel() {
    const id = store.selected;
    if (!id) return;
    try {
        await hubApi('POST', `/agent/sessions/${encodeURIComponent(id)}/cancel`);
        toast('已请求取消，agent 会在下一个断点停下', 'info');
    } catch (error) {
        reportError(error, '取消失败');
    }
}

async function closeSession() {
    const id = store.selected;
    if (!id) return;
    const ok = await confirmAction({
        title: '关闭会话',
        text: '关闭会结束 agent 子进程并释放终端，历史记录保留。外部 agent 支持 session/load 时之后可以续接。',
        okText: '关闭',
    });
    if (!ok) return;
    try {
        const meta = await hubApi('POST', `/agent/sessions/${encodeURIComponent(id)}/close`);
        if (store.selected === id) {
            store.meta = meta;
            store.running = false;
            renderHead(meta);
            sync();
        }
        toast('会话已关闭', 'success');
        loadSessions();
    } catch (error) {
        reportError(error, '关闭失败');
    }
}

async function resumeSession() {
    const id = store.selected;
    if (!id) return;
    try {
        const meta = await hubApi('POST', `/agent/sessions/${encodeURIComponent(id)}/resume`);
        toast('会话已续接', 'success');
        if (store.selected === id) {
            await openSession(id);
            renderHead(meta);
        }
        loadSessions();
    } catch (error) {
        reportError(error, '续接失败');
    }
}

async function removeSession() {
    const id = store.selected;
    if (!id) return;
    const ok = await confirmAction({
        title: '删除会话记录',
        text: '删除会移除这台机器上保存的会话记录与事件日志，外部 agent 自己的会话不受影响。',
        okText: '删除',
        danger: true,
    });
    if (!ok) return;
    try {
        await hubApi('DELETE', `/agent/sessions/${encodeURIComponent(id)}`);
        toast('会话记录已删除', 'success');
        closeStream();
        closeStream = () => {};
        store.selected = null;
        store.meta = null;
        store.running = false;
        resetLog();
        renderHead(null);
        show($('agent-empty'), true);
        renderList();
        sync();
    } catch (error) {
        reportError(error, '删除失败');
    }
}

/// 输入区与操作按钮的可用性由会话状态决定。
function sync() {
    const meta = store.meta;
    if (!meta) {
        syncCompose({ meta: null, running: false, canSend: false, hint: '' });
        show($('agent-compose'), false);
        $('agent-close').disabled = true;
        $('agent-remove').disabled = true;
        show($('agent-resume'), false);
        show($('agent-empty'), !store.selected);
        return;
    }
    const live = meta.status === 'ready' || meta.status === 'busy';
    const canSend = meta.status === 'ready' && !store.running;
    let hint = '';
    if (store.running) hint = 'agent 正在跑这一轮，可以先取消';
    else if (meta.status === 'busy') hint = 'agent 正在跑这一轮，可以先取消';
    else if (meta.status === 'connecting') hint = '正在启动 agent 子进程并初始化';
    else if (meta.status === 'closed') hint = '会话已关闭，历史可查看；续接后才能继续对话';
    else if (meta.status === 'failed') hint = meta.note || '会话启动失败，检查 agent 命令与凭据';
    syncCompose({ meta, running: meta.status === 'busy' || store.running, canSend, hint });
    $('agent-close').disabled = !live;
    $('agent-remove').disabled = live && meta.status === 'busy';
    show($('agent-resume'), !live && meta.loadable);
    show($('agent-empty'), false);
}
