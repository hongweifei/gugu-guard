// 设置视图：读配置、分区编辑、校验与保存。
//
// 两条保存路径共用同一份校验：结构化表单按字段写回（保留注释的合并），
// 原始编辑器直接落盘文本。保存后服务端尽量热重载，并交回仍需重启的段。

import { $, busy, clear, el, show } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { SECTIONS, pick, put, renderFields } from './fields.js';
import { renderAgents } from './rows.js';
import { renderCards } from './cards.js';

const store = {
    data: null,
    draft: null,
    section: 'daemon',
    dirty: false,
    loaded: false,
    /// 磁盘上的原文。
    raw: '',
    /// 原文编辑器里的草稿，切分区不丢。
    rawEdit: '',
};

export function initSettings() {
    $('settings-refresh').addEventListener('click', () => load(true));
    $('settings-check').addEventListener('click', check);
    $('settings-save').addEventListener('click', save);
    $('settings-raw-save').addEventListener('click', saveRaw);
    $('settings-raw-body').addEventListener('input', () => {
        store.rawEdit = $('settings-raw-body').value;
    });
    $('settings-raw-reset').addEventListener('click', () => {
        store.rawEdit = store.raw;
        $('settings-raw-body').value = store.raw;
        toast('已丢弃原文改动');
    });
}

export function settingsActivate() {
    if (!store.loaded) load(false);
}

export function settingsReset() {
    store.data = null;
    store.draft = null;
    store.dirty = false;
    store.loaded = false;
    store.raw = '';
    clear($('settings-form'));
    clear($('settings-nav'));
    show($('settings-report'), false);
    show($('settings-readonly'), false);
    $('settings-mode').textContent = '读取中…';
    $('settings-save').disabled = true;
}

async function load(announce) {
    const button = $('settings-refresh');
    if (announce) busy(button, true);
    try {
        const data = await api('GET', '/config');
        store.data = data;
        store.draft = clone(data.config || {});
        store.raw = data.raw || '';
        store.rawEdit = store.raw;
        store.dirty = false;
        store.loaded = true;
        renderNav();
        renderMode();
        renderSection();
        renderProblems(data.problems || [], data.restart || []);
    } catch (error) {
        if (error.status === 401) return;
        store.loaded = false;
        $('settings-mode').textContent = `读不到配置：${error.message}`;
        clear($('settings-form'));
        clear($('settings-nav'));
    } finally {
        if (announce) busy(button, false);
    }
}

function renderNav() {
    const nav = $('settings-nav');
    clear(nav);
    for (const section of SECTIONS) {
        nav.append(el('button', {
            type: 'button',
            class: 'settings-nav-item',
            'aria-pressed': String(section.key === store.section),
            onclick: () => pickSection(section.key),
        }, [
            el('span', { class: 'settings-nav-title', text: section.title }),
            el('span', { class: 'settings-nav-sub', text: section.sub }),
        ]));
    }
    const path = store.data?.path;
    $('settings-path').textContent = path || '当前进程没有绑定配置文件';
}

function pickSection(key) {
    store.section = key;
    renderNav();
    renderSection();
    updateSaveButton();
}

function renderMode() {
    const data = store.data;
    const mode = $('settings-mode');
    const notice = $('settings-readonly');
    if (!data) {
        mode.textContent = '';
        show(notice, false);
        return;
    }
    if (!data.path) {
        mode.textContent = '当前进程没有绑定配置文件：设置以启动参数为准，面板只能查看默认值';
    } else if (!data.writable) {
        mode.textContent = '只读：这个面板现在不能保存配置';
    } else if (data.problems?.length) {
        mode.textContent = `配置有 ${data.problems.length} 处问题，修好后再保存`;
    } else {
        mode.textContent = '保存后立即热重载进程表与通知目标；监听、认证与各子系统改动需要重启';
    }
    const reason = data.writable ? '' : (data.readonly_reason || '保存配置的开关没有打开');
    notice.textContent = reason ? `只读原因：${reason}` : '';
    show(notice, Boolean(reason));
    updateSaveButton();
}

function renderSection() {
    const section = SECTIONS.find((item) => item.key === store.section) || SECTIONS[0];
    const form = $('settings-form');
    const rawBox = $('settings-raw');
    const isRaw = Boolean(section.raw);
    show(rawBox, isRaw);
    show(form, !isRaw);
    if (isRaw) {
        const body = $('settings-raw-body');
        if (document.activeElement !== body) body.value = store.rawEdit;
        return;
    }
    clear(form);
    form.append(
        el('h2', { class: 'settings-title', text: section.title }),
        el('p', { class: 'settings-sub', text: section.sub }),
    );
    const grid = el('div', { class: 'settings-grid settings-grid-form' });
    renderFields(grid, section.fields || [], store.draft, markDirty);
    form.append(grid);
    if (section.key === 'agent') {
        const box = el('div', { class: 'settings-agents' });
        renderAgents(box, store.draft, markDirty);
        form.append(box);
    }
    // 对象数组（从节点、实例、证书、订单）各自一张卡片，字段表由分区声明。
    for (const list of section.cards || []) {
        const box = el('div', { class: 'settings-cards-box' });
        renderCards(box, list, store.draft, markDirty);
        form.append(box);
    }
}

function markDirty() {
    store.dirty = true;
    updateSaveButton();
    // 只读时顶栏留给渲染阶段的说明，改动不该把「为什么存不了」盖掉。
    if (canWrite()) $('settings-mode').textContent = '有未保存的改动';
}

function updateSaveButton() {
    const button = $('settings-save');
    const blocked = blockedHint();
    if (store.section === 'raw') {
        // 原文分区没有「改动」信号（textarea 的 input 只更新草稿），
        // 顶栏保存直接按原文提交，省得在两个按钮之间找。
        button.disabled = !canWrite();
        button.title = blocked || '保存原始 TOML';
        return;
    }
    button.disabled = !canWrite() || !store.dirty;
    button.title = blocked || '';
}

/// 按钮为什么按不动：把服务端给的只读原因原样挂在 title 上。
function blockedHint() {
    if (canWrite()) return '';
    return store.data?.readonly_reason || '设置页当前只读';
}

function canWrite() {
    return Boolean(store.data?.path && store.data?.writable);
}

/// 提交体只带设置页管理的两段：进程表以磁盘为准，不在这里覆盖。
function payload() {
    const daemon = clone(store.draft.daemon || {});
    cleanList(daemon, 'web.cors_origins');
    cleanList(daemon, 'web.fs_roots');
    // 卡片里的列表是逐行输入的，空行在提交时去掉。
    cleanEntries(daemon, 'certs.entries', 'hosts');
    cleanEntries(daemon, 'certs.acme.orders', 'domains');
    const agents = pick(daemon, 'agent.agents');
    if (Array.isArray(agents)) {
        put(daemon, 'agent.agents', agents.map((entry) => ({
            ...entry,
            args: (entry.args || []).map((arg) => String(arg).trim()).filter(Boolean),
            env: Object.fromEntries(
                Object.entries(entry.env || {})
                    .map(([key, value]) => [key.trim(), value])
                    .filter(([key]) => Boolean(key)),
            ),
        })));
    }
    return { daemon, nodes: clone(store.draft.nodes || []) };
}

function cleanList(daemon, path) {
    const values = pick(daemon, path);
    if (!Array.isArray(values)) return;
    put(daemon, path, values.map((item) => String(item).trim()).filter(Boolean));
}

/// 对象数组里的一列字符串：去空白、丢空行。
function cleanEntries(daemon, path, field) {
    const entries = pick(daemon, path);
    if (!Array.isArray(entries)) return;
    put(daemon, path, entries.map((entry) => ({
        ...entry,
        [field]: (entry[field] || []).map((value) => String(value).trim()).filter(Boolean),
    })));
}

async function check() {
    if (!store.draft) return;
    const button = $('settings-check');
    busy(button, true);
    try {
        const result = await api('POST', '/config/validate', payload());
        const problems = result.problems || [];
        renderProblems(problems, []);
        if (problems.length) toast(`发现 ${problems.length} 处问题`, 'error');
        else toast('校验通过，可以保存', 'success');
    } catch (error) {
        reportError(error, '校验失败');
    } finally {
        busy(button, false);
    }
}

async function save() {
    if (store.section === 'raw') return saveRaw($('settings-save'));
    const button = $('settings-save');
    if (!canWrite()) {
        toast(blockedHint(), 'error');
        return;
    }
    busy(button, true);
    try {
        const result = await api('PUT', '/config', payload());
        toast('配置已保存', 'success');
        store.dirty = false;
        await load(false);
        renderApply(result);
    } catch (error) {
        reportError(error, '保存配置失败');
        renderProblems([error.message], []);
    } finally {
        busy(button, false);
        // busy 会无条件启用按钮，保存成功后要按「有没有改动」重新落定。
        updateSaveButton();
    }
}

async function saveRaw(button = $('settings-raw-save')) {
    if (!canWrite()) {
        toast(blockedHint(), 'error');
        return;
    }
    const raw = $('settings-raw-body').value;
    if (raw === store.raw) {
        toast('内容没有变化');
        return;
    }
    busy(button, true);
    try {
        const result = await api('PUT', '/config/raw', { raw });
        toast('配置已保存', 'success');
        await load(false);
        renderApply(result);
    } catch (error) {
        reportError(error, '保存配置失败');
        renderProblems([error.message], []);
    } finally {
        busy(button, false);
    }
}

/// 保存后的结论：热重载是否成功、哪些段要重启、还有哪些提示。
function renderApply(result) {
    const items = [];
    if (result.reloaded) items.push({ tone: 'ok', text: '进程表与通知目标已热重载' });
    else items.push({ tone: 'bad', text: `热重载失败：${result.reload_error || '未知原因'}，请重启守护进程` });
    for (const entry of result.restart || []) {
        items.push({ tone: 'warn', text: `重启后生效：${entry.label}（${entry.scope}）` });
    }
    for (const problem of result.problems || []) {
        items.push({ tone: 'warn', text: problem });
    }
    renderReport(items);
}

function renderProblems(problems, restart) {
    const items = problems.map((text) => ({ tone: 'bad', text }));
    for (const entry of restart) items.push({ tone: 'warn', text: `重启后生效：${entry.label}（${entry.scope}）` });
    renderReport(items);
}

/// 报告底部固定给一条重启指引：设置页只管写文件，拉起进程交给外部服务管理。
function restartHint() {
    return el('li', {
        class: 'settings-report-item settings-restart-hint',
        text: '重启方式：gugu daemon stop 后再 gugu daemon start；已注册开机自启的机器直接重启对应服务或系统。',
    });
}

function renderReport(items) {
    const list = $('settings-report');
    clear(list);
    if (!items.length) {
        show(list, false);
        return;
    }
    for (const item of items) {
        list.append(el('li', { class: `settings-report-item settings-report-${item.tone}`, text: item.text }));
    }
    if (items.some((item) => item.tone === 'warn')) list.append(restartHint());
    show(list, true);
}

function clone(value) {
    return JSON.parse(JSON.stringify(value));
}
