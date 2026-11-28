// 查询控制台：一条语句一次请求，结果按表格或纯文本呈现。

import { $, busy, clear, el, show } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { isUnauthorized } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { FILE_ENGINE, closePanels, master } from './store.js';

export function toggleConsole() {
    if (!$('db-console').hidden) {
        show($('db-console'), false);
        return;
    }
    if (!master.state.selected) return;
    closePanels(['db-console']);
    renderConsoleMode();
    show($('db-console'), true);
    $('db-console-input').focus();
}

/// 只读模式下提示哪些语句可用，避免用户先写一条再被拒绝。
function renderConsoleMode() {
    const { writable, detail } = master.state;
    const mode = $('db-console-mode');
    if (writable) {
        mode.textContent = '写语句已开启';
        mode.dataset.state = 'on';
    } else {
        mode.textContent = '只读：写语句需 daemon.dbstack.write';
        mode.dataset.state = 'off';
    }
    $('db-console-input').placeholder = detail?.engine === FILE_ENGINE
        ? 'SELECT name FROM sqlite_master WHERE type = \'table\';'
        : detail?.engine === 'redis'
            ? 'INFO memory'
            : 'SELECT * FROM notes LIMIT 10;';
}

export async function runQuery() {
    const { selected } = master.state;
    if (!selected) return;
    const input = $('db-console-input');
    const statement = input.value.trim();
    if (!statement) {
        toast('先写一条语句', 'error');
        input.focus();
        return;
    }
    const button = $('db-console-run');
    const limit = Number($('db-console-limit').value) || 200;
    busy(button, true);
    try {
        const result = await api('POST', `/dbstack/${encodeURIComponent(selected)}/query`, {
            statement,
            limit,
        });
        renderQuery(result);
    } catch (error) {
        if (isUnauthorized(error)) return;
        renderConsoleFailure(error.message);
    } finally {
        busy(button, false);
    }
}

function renderQuery(result) {
    if (!result.ok) {
        // 客户端非正常退出：原话就是最准确的失败原因。
        renderConsoleFailure((result.output || '').trim() || '语句执行失败');
        return;
    }
    const head = $('db-console-head');
    const body = $('db-console-body');
    clear(head);
    clear(body);
    const columns = result.columns || [];
    const rows = result.rows || [];
    const notes = [
        result.read_only ? '只读' : '写',
        `${result.elapsed_ms} ms`,
    ];
    if (columns.length) {
        notes.unshift(`${rows.length} 行${result.truncated ? '（已截断）' : ''}`);
    }

    if (!columns.length) {
        // Redis 与不带结果集的语句只有文本，直接给客户端原话。
        show($('db-console-result'), false);
        const text = $('db-console-text');
        text.textContent = (result.output || '').trim() || '（没有输出）';
        show(text, true);
        renderConsoleSummary(notes.join(' · '));
        return;
    }

    show($('db-console-text'), false);
    head.append(el('tr', {}, columns.map((name) => el('th', { text: name }))));
    for (const row of rows) {
        body.append(el('tr', {}, row.map((cell) => el('td', { class: 'mono', text: cell ?? '' }))));
    }
    if (!rows.length) {
        body.append(el('tr', {}, [
            el('td', { class: 'db-console-empty', colspan: String(columns.length), text: '没有数据行' }),
        ]));
    }
    show($('db-console-result'), true);
    renderConsoleSummary(notes.join(' · '));
}

function renderConsoleSummary(summary) {
    $('db-console-meta').textContent = summary;
    const hint = $('db-console-hint');
    hint.removeAttribute('data-state');
    show(hint, false);
}

function renderConsoleFailure(message) {
    show($('db-console-result'), false);
    show($('db-console-text'), false);
    $('db-console-meta').textContent = '';
    const hint = $('db-console-hint');
    hint.dataset.state = 'error';
    hint.textContent = message;
    show(hint, true);
}

/// 切换实例时清掉上一条结果，避免把 A 库的输出当成 B 库的。
export function clearConsoleResult() {
    clear($('db-console-head'));
    clear($('db-console-body'));
    show($('db-console-result'), false);
    show($('db-console-text'), false);
    show($('db-console-hint'), false);
    $('db-console-meta').textContent = '';
}
