// Web 服务视图：列出纳管的 nginx / OpenResty / Caddy 实例，展开站点明细，
// 执行配置校验与重载，并在面板里读写配置文件。
// 只读能力（看实例、看站点）零配置可用；重载与写配置要守护进程打开 webstack.write。

import { $, busy, clear, el, show } from '../ui/dom.js';
import { api } from '../core/api.js';
import { confirmAction } from '../ui/dialog.js';
import { toast } from '../ui/toast.js';

/// 实例列表、是否可写与配置项自身的问题都来自一次列表请求。
let instances = [];
let writable = false;
let loaded = false;
let selected = null;
let detail = null;
/// 当前编辑器针对的实例与已载入的文件路径。
let editing = null;

/// 站点表的两种空态：还没选实例与实例确实没有站点。
const SITES_EMPTY = {
    none: ['尚未选择实例', '在左侧选择一个实例，查看它的站点与来源文件。'],
    empty: ['没有解析到站点', '配置里没有 server 块或站点块，或解析过程给出了告警。'],
};

export function initWebstack() {
    $('web-refresh').addEventListener('click', () => reload(true));
    $('web-test').addEventListener('click', () => runCheck('test'));
    $('web-reload').addEventListener('click', () => runCheck('reload'));
    $('web-edit').addEventListener('click', () => toggleEditor());
    $('web-report-close').addEventListener('click', () => show($('web-report'), false));
    $('web-editor-close').addEventListener('click', () => closeEditor());
    $('web-editor-load').addEventListener('click', () => loadConfig());
    $('web-editor-save').addEventListener('click', () => saveConfig());
    $('web-editor-path').addEventListener('keydown', (event) => {
        if (event.key === 'Enter') loadConfig();
    });
}

export function webstackActivate() {
    if (!loaded) reload(false);
}

export function webstackReset() {
    loaded = false;
    instances = [];
    selected = null;
    detail = null;
    closeEditor();
    renderList();
    renderDetail();
}

async function reload(announce) {
    const button = $('web-refresh');
    if (announce) busy(button, true);
    try {
        const data = await api('GET', '/webstack');
        instances = data?.instances || [];
        writable = Boolean(data?.write);
        loaded = true;
        renderMode(data?.problems || []);
        renderList();
        const keep = instances.some((item) => item.name === selected);
        if (!keep) {
            selected = instances.length ? instances[0].name : null;
            detail = null;
        }
        if (selected) await loadDetail(selected);
        else renderDetail();
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        loaded = false;
        $('web-mode').textContent = `读不到实例列表：${error.message}`;
        instances = [];
        selected = null;
        detail = null;
        renderList();
        renderDetail();
    } finally {
        if (announce) busy(button, false);
    }
}

function renderMode(problems) {
    const mode = $('web-mode');
    if (problems.length) {
        mode.textContent = `发现 ${instances.length} 个实例；配置项有 ${problems.length} 处问题：${problems.join('；')}`;
    } else if (!instances.length) {
        mode.textContent = '没有发现实例：在 daemon.webstack.instances 里登记，或把 nginx / caddy 放到常见安装位置';
    } else if (writable) {
        mode.textContent = `发现 ${instances.length} 个实例；可校验、重载与改配置`;
    } else {
        mode.textContent = `发现 ${instances.length} 个实例；只读模式（daemon.webstack.write 未开启，校验可用）`;
    }
    show($('web-list-empty'), !instances.length);
}

function renderList() {
    const list = $('web-list');
    clear(list);
    for (const item of instances) {
        const node = el('button', {
            type: 'button',
            class: 'web-item',
            'aria-pressed': String(item.name === selected),
            onclick: () => pick(item.name),
        }, [
            el('span', { class: 'web-item-top' }, [
                el('span', { class: 'dot', dataset: { state: item.running ? 'running' : 'stopped' } }),
                el('span', { class: 'web-item-name', text: item.name }),
                el('span', { class: `badge ${item.running ? 'badge-ok' : 'badge-idle'}`, text: item.running ? '运行中' : '未运行' }),
            ]),
            el('span', { class: 'web-item-meta mono', text: label(item) }),
            el('span', {
                class: 'web-item-sub',
                text: [
                    item.listening?.length ? `端口 ${item.listening.join('、')}` : '未探到监听端口',
                    `${item.site_count} 个站点`,
                ].join(' · '),
            }),
            item.problem || item.config_error
                ? el('span', { class: 'web-item-bad', text: item.problem || item.config_error })
                : null,
        ]);
        list.append(node);
    }
}

function label(item) {
    return item.version ? `${item.engine} ${item.version}` : item.engine;
}

async function pick(name) {
    if (name === selected) return;
    selected = name;
    detail = null;
    closeEditor();
    renderList();
    renderDetail();
    await loadDetail(name);
}

async function loadDetail(name) {
    try {
        const data = await api('GET', `/webstack/${encodeURIComponent(name)}`);
        // 期间又切走了就不再覆盖当前视图。
        if (data?.name === selected) {
            detail = data;
            renderList();
            renderDetail();
        }
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(`读不到「${name}」的详情：${error.message}`, 'error');
    }
}

function renderDetail() {
    const has = Boolean(detail);
    show($('web-test'), has);
    show($('web-reload'), has);
    show($('web-edit'), has);
    $('web-test').disabled = !has;
    $('web-reload').disabled = !has || !writable;
    $('web-reload').title = writable ? '' : 'daemon.webstack.write 未开启';
    $('web-edit').disabled = !has;
    $('web-edit').title = writable ? '' : '只读模式下可以查看配置文件，保存需要 daemon.webstack.write';

    const tbody = $('wtable-body');
    clear(tbody);

    if (!has) {
        $('web-name').textContent = '未选择实例';
        $('web-dot').dataset.state = 'stopped';
        clear($('web-badges'));
        $('web-paths').textContent = '';
        show($('web-warn'), false);
        setSitesEmpty('none');
        return;
    }

    $('web-name').textContent = detail.name;
    $('web-dot').dataset.state = detail.running ? 'running' : 'stopped';
    $('web-paths').textContent = `${detail.binary}  ·  ${detail.config}`;

    const badges = $('web-badges');
    clear(badges);
    badges.append(el('span', { class: 'badge badge-info', text: label(detail) }));
    badges.append(el('span', {
        class: `badge ${detail.running ? 'badge-ok' : 'badge-idle'}`,
        text: detail.running ? (detail.pid ? `运行中 · PID ${detail.pid}` : '运行中') : '未运行',
    }));
    if (detail.listening?.length) {
        badges.append(el('span', { class: 'badge badge-idle', text: `监听 ${detail.listening.join('、')}` }));
    }
    badges.append(el('span', {
        class: 'badge badge-idle',
        text: detail.configured ? '配置登记' : '自动发现',
    }));

    const notes = [];
    if (detail.problem) notes.push(`配置项问题：${detail.problem}`);
    if (detail.config_error) notes.push(`读取配置失败：${detail.config_error}`);
    for (const warning of detail.warnings || []) notes.push(`解析告警：${warning}`);
    show($('web-warn'), notes.length > 0);
    $('web-warn').textContent = notes.join('\n');

    const sites = detail.sites || [];
    setSitesEmpty(sites.length ? null : 'empty');
    for (const site of sites) {
        const file = el('button', {
            type: 'button',
            class: 'web-file-link mono',
            title: '打开这份配置文件',
            text: `${shortPath(site.file)}:${site.line}`,
            onclick: () => openFile(site.file),
        });
        tbody.append(el('tr', {}, [
            el('td', { class: 'wt-names' }, site.names?.length
                ? site.names.map((name) => el('span', { class: 'web-domain', text: name }))
                : [el('span', { class: 'td-muted', text: '—' })]),
            el('td', { class: 'wt-listen mono', text: site.listen?.join(' ') || '—' }),
            el('td', { class: 'wt-root mono', text: site.root || '—' }),
            el('td', { class: 'wt-upstream mono', text: site.upstream || '—' }),
            el('td', { class: 'wt-tls' }, [
                el('span', { class: `badge ${site.ssl ? 'badge-ok' : 'badge-idle'}`, text: site.ssl ? 'TLS' : '明文' }),
            ]),
            el('td', { class: 'wt-file' }, [file]),
        ]));
    }
}

/// 站点表里的来源只显示配置目录之后的部分，长路径不占满一列。
function shortPath(path) {
    if (!path) return '—';
    const parts = path.split(/[\\/]/);
    return parts.length >= 3 ? `…/${parts.slice(-2).join('/')}` : path;
}

/// 按状态切换站点表空态；传 null 表示有站点，整块隐藏。
function setSitesEmpty(kind) {
    show($('web-sites-empty'), Boolean(kind));
    if (!kind) return;
    const [title, note] = SITES_EMPTY[kind];
    $('web-sites-empty-title').textContent = title;
    $('web-sites-empty-note').textContent = note;
}

// ── 校验与重载 ────────────────────────────────────────────

async function runCheck(kind) {
    if (!selected) return;
    const button = $(kind === 'test' ? 'web-test' : 'web-reload');
    busy(button, true);
    try {
        const report = await api('POST', `/webstack/${encodeURIComponent(selected)}/${kind}`);
        renderReport(kind === 'test' ? '校验结果' : '重载结果', report);
        toast(kind === 'test'
            ? (report.ok ? '配置校验通过' : '配置校验未通过')
            : '已让实例重新加载配置', report.ok ? 'success' : 'error');
        if (kind === 'reload') loadDetail(selected);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        renderReport(kind === 'test' ? '校验失败' : '重载失败', null, error.message);
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

function renderReport(title, report, failure) {
    $('web-report-title').textContent = title;
    const meta = $('web-report-meta');
    if (report) {
        meta.textContent = [
            report.ok ? '通过' : '未通过',
            `${report.elapsed_ms} ms`,
            report.command,
        ].join(' · ');
        $('web-report-out').textContent = report.output || '（命令没有输出）';
    } else {
        meta.textContent = '';
        $('web-report-out').textContent = failure || '';
    }
    show($('web-report'), true);
}

// ── 配置读写 ──────────────────────────────────────────────

function toggleEditor() {
    if (!$('web-editor').hidden) {
        closeEditor();
        return;
    }
    editing = selected;
    $('web-editor-path').value = detail?.config || '';
    $('web-editor-text').value = '';
    $('web-editor-hint').textContent = '保存前会先备份，写入后自动校验；校验不通过就写回原内容。';
    show($('web-editor'), true);
    loadConfig();
}

function closeEditor() {
    show($('web-editor'), false);
    editing = null;
}

/// 从站点表点进来：切到该文件并载入内容。
function openFile(path) {
    if (!selected) return;
    editing = selected;
    show($('web-editor'), true);
    $('web-editor-path').value = path;
    loadConfig();
}

async function loadConfig() {
    if (!editing) return;
    const path = $('web-editor-path').value.trim();
    const button = $('web-editor-load');
    busy(button, true);
    try {
        const query = path ? `?path=${encodeURIComponent(path)}` : '';
        const file = await api('GET', `/webstack/${encodeURIComponent(editing)}/config${query}`);
        $('web-editor-path').value = file.path;
        $('web-editor-text').value = file.content;
        $('web-editor-hint').textContent = file.truncated
            ? `文件共 ${file.bytes} 字节，只载入了开头一段；保存会覆盖整份文件，请谨慎。`
            : `${file.path} · ${file.bytes} 字节`;
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

async function saveConfig() {
    if (!editing) return;
    const path = $('web-editor-path').value.trim();
    const content = $('web-editor-text').value;
    if (!path) {
        toast('先填配置文件路径', 'info');
        return;
    }
    const ok = await confirmAction({
        title: '保存配置',
        text: `写入 ${path}？写入前会备份原文件，写入后自动执行校验；校验不通过会立刻回滚，实例不受影响。`,
        okText: '保存',
    });
    if (!ok) return;

    const button = $('web-editor-save');
    busy(button, true);
    try {
        const saved = await api('PUT', `/webstack/${encodeURIComponent(editing)}/config`, { path, content });
        $('web-editor-hint').textContent = `已保存 ${saved.path}；备份 ${saved.backup}`;
        renderReport('保存后的校验', saved.check);
        toast('配置已保存并通过校验', 'success');
        loadDetail(editing);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        renderReport('保存失败', null, error.message);
        toast('保存未通过，文件已回滚', 'error');
    } finally {
        busy(button, false);
    }
}
