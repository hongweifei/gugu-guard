// 对话区：头部元信息、消息流与输入框。
// 流式片段按类型合并——同一段回复会分成多个 message 增量，界面要连成一条气泡。

import { $, clear, el, show } from '../../ui/dom.js';

const STATUS = {
    ready: { dot: 'running', text: '就绪', tone: 'badge-ok' },
    busy: { dot: 'starting', text: '运行中', tone: 'badge-info' },
    connecting: { dot: 'starting', text: '连接中', tone: 'badge-warn' },
    closed: { dot: 'stopped', text: '已关闭', tone: 'badge-idle' },
    failed: { dot: 'failed', text: '失败', tone: 'badge-bad' },
};

/// 最后一条可追加的节点，按类型分开记：message 与 thought 各自续写。
let tail = { message: null, thought: null };

export function resetLog() {
    tail = { message: null, thought: null };
    clear($('agent-log'));
}

/// 头部：标题、状态、agent、节点、档位、工作目录与续接能力。
export function renderHead(meta) {
    if (!meta) {
        show($('agent-head'), false);
        return;
    }
    show($('agent-head'), true);
    const status = STATUS[meta.status] || { dot: 'stopped', text: meta.status, tone: 'badge-idle' };
    $('agent-dot').dataset.state = status.dot;
    $('agent-title').textContent = meta.title || meta.id;
    const badges = $('agent-badges');
    badges.replaceChildren(
        ...[
            badge(status.text, status.tone),
            badge(meta.agent_label || meta.agent, 'badge-idle'),
            badge(meta.node_label || meta.node, 'badge-idle'),
            badge(meta.policy, meta.policy === 'full' ? 'badge-warn' : 'badge-idle'),
            meta.resumed ? badge('续接', 'badge-info') : null,
        ].filter(Boolean),
    );
    const parts = [`工作目录 ${meta.cwd}`, `${meta.turns} 轮`];
    if (meta.acp_session_id) parts.push(`外部会话 ${meta.acp_session_id}`);
    // 连接中还没协商能力，此时不判断能不能续接，避免误报。
    if (!meta.loadable && meta.status !== 'connecting') parts.push('外部 agent 未声明 session/load，历史只能查看');
    if (meta.note && meta.note !== status.text) parts.push(meta.note);
    $('agent-path').textContent = parts.join(' · ');
}

function badge(text, tone) {
    return el('span', { class: `badge ${tone}`, text });
}

/// 把落盘的历史事件铺满对话区；之后由事件流追加。
export function renderHistory(records) {
    resetLog();
    for (const record of records) appendRecord(record);
    scrollToEnd(true);
}

export function appendRecord(record) {
    const log = $('agent-log');
    if (!log) return;
    show(log, true);
    const atBottom = nearBottom(log);
    const node = build(record);
    if (node) log.append(node);
    if (atBottom) scrollToEnd(true);
}

/// 事件到 DOM 的映射；返回 null 表示这类事件不单独成行。
function build(record) {
    const time = record.at ? new Date(record.at) : null;
    const stamp = time && !Number.isNaN(time.getTime())
        ? `${String(time.getHours()).padStart(2, '0')}:${String(time.getMinutes()).padStart(2, '0')}`
        : '';

    switch (record.type) {
        case 'user_message':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line agent-line-user' }, [
                el('div', { class: 'agent-bubble agent-bubble-user', text: record.text }),
            ]);

        case 'message': {
            const reused = appendToTail('message', record.text);
            if (reused) return null;
            const node = el('div', { class: 'agent-line agent-line-agent' }, [
                el('div', { class: 'agent-bubble agent-bubble-agent mono', text: record.text }),
            ]);
            tail = { message: node.firstChild, thought: null };
            return node;
        }

        case 'thought': {
            const reused = appendToTail('thought', record.text);
            if (reused) return null;
            const node = el('div', { class: 'agent-line' }, [
                el('div', { class: 'agent-thought', text: record.text }),
            ]);
            tail = { message: null, thought: node.firstChild };
            return node;
        }

        case 'tool':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line' }, [
                el('div', { class: `agent-tool agent-tool-${record.status || 'pending'}` }, [
                    el('span', { class: 'agent-tool-kind', text: record.kind || '工具' }),
                    el('span', { text: record.title || '' }),
                ]),
            ]);

        case 'permission':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line' }, [
                el('div', { class: `agent-permission agent-permission-${record.decision}` }, [
                    el('span', { text: record.decision === 'allow' ? '已放行' : '已拒绝' }),
                    el('span', { class: 'mono', text: record.tool || '' }),
                    record.reason ? el('span', { class: 'agent-permission-reason', text: record.reason }) : null,
                ]),
            ]);

        case 'plan':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line' }, [
                el('ul', { class: 'agent-plan' }, (record.entries || []).map((entry) => el('li', { text: entry }))),
            ]);

        case 'status': {
            const label = STATUS[record.state]?.text || record.state;
            const text = record.note && record.note !== label ? `${label}：${record.note}` : label;
            return el('div', { class: 'agent-line' }, [
                el('div', { class: 'agent-status', text }),
            ]);
        }

        case 'stop':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line' }, [
                el('div', { class: 'agent-status', text: stamp ? `${stamp} 本轮结束（${record.reason}）` : `本轮结束（${record.reason}）` }),
            ]);

        case 'error':
            tail = { message: null, thought: null };
            return el('div', { class: 'agent-line' }, [
                el('div', { class: 'agent-error', text: record.message || '未知错误' }),
            ]);

        default:
            return null;
    }
}

function appendToTail(kind, text) {
    if (!tail[kind]) return false;
    tail[kind].append(text);
    return true;
}

function nearBottom(log) {
    return log.scrollHeight - log.scrollTop - log.clientHeight < 80;
}

function scrollToEnd(force) {
    const log = $('agent-log');
    if (!log) return;
    if (force) log.scrollTop = log.scrollHeight;
}

/// 输入框与按钮：运行中锁住发送、露出取消，状态不可用时给出原因。
export function syncCompose({ meta, running, canSend, hint }) {
    const compose = $('agent-compose');
    show(compose, Boolean(meta));
    if (!meta) return;
    $('agent-send').disabled = !canSend || running;
    show($('agent-cancel'), running);
    $('agent-input-hint').textContent = hint;
    $('agent-input').disabled = !canSend;
}
