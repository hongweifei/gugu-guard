// 数据库视图：列出纳管的 MySQL / MariaDB / PostgreSQL / Redis / SQLite 实例，
// 查看关键参数与巡检结论，预览配置文件。
// 本视图全程只读：巡检读配置与库文件头，不连库、不发 SQL。

import { $, busy, clear, el, show } from '../ui/dom.js';
import { api } from '../core/api.js';
import { fmtDateTime } from '../core/format.js';
import { toast } from '../ui/toast.js';
import { confirmAction } from '../ui/dialog.js';

/// 实例列表、是否可写与配置项自身的问题都来自一次列表请求。
let instances = [];
let writable = false;
let loaded = false;
let selected = null;
let detail = null;
/// 最近一次读取的备份清单；`null` 表示还没读过。
let backups = null;

/// SQLite 没有服务端进程：状态文案与徽章都按库文件表达。
const FILE_ENGINE = 'sqlite';

export function initDbstack() {
    $('db-refresh').addEventListener('click', () => reload(true));
    $('db-check').addEventListener('click', () => runCheck());
    $('db-backup').addEventListener('click', () => toggleBackups());
    $('db-backup-run').addEventListener('click', () => runBackup());
    $('db-query').addEventListener('click', () => toggleConsole());
    $('db-preview').addEventListener('click', () => toggleConfig());
    $('db-report-close').addEventListener('click', () => show($('db-report'), false));
    $('db-config-close').addEventListener('click', () => show($('db-config'), false));
    $('db-console-close').addEventListener('click', () => show($('db-console'), false));
    $('db-console-run').addEventListener('click', () => runQuery());
    $('db-console-input').addEventListener('keydown', (event) => {
        // Ctrl / ⌘ + Enter 执行；输入框里换行留给语句本身。
        if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            runQuery();
        }
    });
    $('db-backups-close').addEventListener('click', () => show($('db-backups'), false));
}

export function dbstackActivate() {
    if (!loaded) reload(false);
}

export function dbstackReset() {
    loaded = false;
    instances = [];
    selected = null;
    detail = null;
    backups = null;
    show($('db-config'), false);
    show($('db-report'), false);
    show($('db-console'), false);
    show($('db-backups'), false);
    renderList();
    renderDetail();
}

async function reload(announce) {
    const button = $('db-refresh');
    if (announce) busy(button, true);
    try {
        const data = await api('GET', '/dbstack');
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
        instances = [];
        selected = null;
        detail = null;
        $('db-mode').textContent = `读不到实例列表：${error.message}`;
        renderList();
        renderDetail();
    } finally {
        if (announce) busy(button, false);
    }
}

function renderMode(problems) {
    const mode = $('db-mode');
    if (problems.length) {
        mode.textContent = `发现 ${instances.length} 个实例；配置项有 ${problems.length} 处问题：${problems.join('；')}`;
    } else if (!instances.length) {
        mode.textContent = '没有发现实例：在 daemon.dbstack.instances 里登记，或把数据库装到常见安装位置';
    } else if (writable) {
        mode.textContent = `发现 ${instances.length} 个实例；可巡检、查配置与执行写操作`;
    } else {
        mode.textContent = `发现 ${instances.length} 个实例；只读模式（daemon.dbstack.write 未开启，巡检与查询可用）`;
    }
    show($('db-list-empty'), !instances.length);
}

function renderList() {
    const list = $('db-list');
    clear(list);
    for (const item of instances) {
        const node = el('button', {
            type: 'button',
            class: 'web-item',
            'aria-pressed': String(item.name === selected),
            onclick: () => pick(item.name),
        }, [
            el('span', { class: 'web-item-top' }, [
                el('span', { class: 'dot', dataset: { state: stateOf(item) } }),
                el('span', { class: 'web-item-name', text: item.name }),
                el('span', { class: `badge ${badgeClass(item)}`, text: badgeText(item) }),
            ]),
            el('span', { class: 'web-item-meta mono', text: label(item) }),
            el('span', { class: 'web-item-sub', text: subtitle(item) }),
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

function subtitle(item) {
    const parts = [];
    const endpoint = endpointOf(item);
    if (endpoint) parts.push(endpoint);
    if (item.engine !== FILE_ENGINE) parts.push(`${item.connections ?? 0} 个连接`);
    if (item.database && item.engine === FILE_ENGINE) parts.push('库文件已登记');
    return parts.join(' · ') || '未见监听端点';
}

/// 端点：主机加端口优先，其次端口，最后退到套接字。
function endpointOf(item) {
    if (item.host && item.port) return `${item.host}:${item.port}`;
    if (item.port) return `端口 ${item.port}`;
    return item.socket || '';
}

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

function badgeClass(item) {
    return stateOf(item) === 'running' ? 'badge-ok' : 'badge-idle';
}

async function pick(name) {
    if (name === selected) return;
    selected = name;
    detail = null;
    backups = null;
    show($('db-config'), false);
    show($('db-report'), false);
    show($('db-backups'), false);
    clearConsoleResult();
    renderList();
    renderDetail();
    await loadDetail(name);
}

async function loadDetail(name) {
    try {
        const data = await api('GET', `/dbstack/${encodeURIComponent(name)}`);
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
    show($('db-check'), has);
    show($('db-query'), has);
    show($('db-backup'), has);
    show($('db-config'), false);
    $('db-check').disabled = !has;
    $('db-query').disabled = !has;
    $('db-backup').disabled = !has;
    // SQLite 的库文件是二进制，配置预览对它没有意义。
    const previewable = has && detail.engine !== FILE_ENGINE;
    $('db-preview').disabled = !previewable;
    $('db-preview').title = previewable ? '' : 'SQLite 是二进制库文件，没有可预览的文本配置';

    const tbody = $('dtable-body');
    clear(tbody);

    if (!has) {
        $('db-name').textContent = '未选择实例';
        $('db-dot').dataset.state = 'stopped';
        clear($('db-badges'));
        $('db-paths').textContent = '';
        show($('db-warn'), false);
        show($('db-console'), false);
        show($('db-backups'), false);
        show($('db-settings-empty'), true);
        return;
    }

    $('db-name').textContent = detail.name;
    $('db-dot').dataset.state = stateOf(detail);
    $('db-paths').textContent = [detail.binary, detail.config, detail.datadir]
        .filter(Boolean)
        .join('  ·  ');

    const badges = $('db-badges');
    clear(badges);
    badges.append(el('span', { class: 'badge badge-info', text: label(detail) }));
    badges.append(el('span', { class: `badge ${badgeClass(detail)}`, text: badgeText(detail) }));
    if (detail.engine !== FILE_ENGINE) {
        const endpoint = endpointOf(detail);
        if (endpoint) badges.append(el('span', { class: 'badge badge-idle', text: endpoint }));
        badges.append(el('span', {
            class: 'badge badge-idle',
            text: `${detail.connections ?? 0} 个连接`,
        }));
    }
    if (detail.process) {
        badges.append(el('span', { class: 'badge badge-idle', text: `进程 ${detail.process}` }));
    }
    badges.append(el('span', {
        class: 'badge badge-idle',
        text: detail.configured ? '配置登记' : '自动发现',
    }));

    const notes = [];
    if (detail.problem) notes.push(`配置项问题：${detail.problem}`);
    if (detail.config_error) notes.push(`读取配置失败：${detail.config_error}`);
    const errors = (detail.findings || []).filter((item) => item.level === 'error');
    if (errors.length) notes.push(`巡检发现 ${errors.length} 个错误级问题，展开「巡检」查看。`);
    show($('db-warn'), notes.length > 0);
    $('db-warn').textContent = notes.join('\n');

    const settings = detail.settings || [];
    show($('db-settings-empty'), settings.length === 0);
    for (const setting of settings) {
        tbody.append(el('tr', {}, [
            el('td', { class: 'dbt-key mono', text: setting.key }),
            el('td', { class: 'dbt-value mono', text: setting.value }),
            el('td', { class: 'dbt-where', text: whereOf(setting) }),
        ]));
    }
}

/// 参数位置：段名与行号都在配置里，SQLite 的文件头字段没有行号。
function whereOf(setting) {
    const line = setting.line ? `第 ${setting.line} 行` : '';
    if (setting.section) return [setting.section, line].filter(Boolean).join(' · ');
    return line || '文件头';
}

// ── 巡检 ────────────────────────────────────────────────

async function runCheck() {
    if (!selected) return;
    const button = $('db-check');
    busy(button, true);
    try {
        const report = await api('POST', `/dbstack/${encodeURIComponent(selected)}/check`);
        renderReport('巡检结果', report);
        toast(report.ok ? '巡检通过' : '巡检发现错误级问题', report.ok ? 'success' : 'error');
        loadDetail(selected);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        renderReport('巡检失败', null, error.message);
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

function renderReport(title, report, failure) {
    $('db-report-title').textContent = title;
    const meta = $('db-report-meta');
    const list = $('db-report-list');
    clear(list);
    if (!report) {
        meta.textContent = '';
        list.append(el('li', { class: 'db-finding db-finding-error' }, [
            el('span', { class: 'db-finding-level', text: '失败' }),
            el('span', { class: 'db-finding-text', text: failure || '巡检没有返回结果' }),
        ]));
        show($('db-report'), true);
        return;
    }
    meta.textContent = [
        report.ok ? '通过' : '未通过',
        report.engine,
        `${report.elapsed_ms} ms`,
    ].join(' · ');
    const findings = report.findings || [];
    if (!findings.length) {
        list.append(el('li', { class: 'db-finding' }, [
            el('span', { class: 'db-finding-level', text: '提示' }),
            el('span', { class: 'db-finding-text', text: '没有发现问题' }),
        ]));
    }
    for (const finding of findings) {
        list.append(el('li', { class: `db-finding db-finding-${finding.level}` }, [
            el('span', { class: 'db-finding-level', text: levelText(finding.level) }),
            el('span', { class: 'db-finding-text' }, [
                el('span', { class: 'db-finding-code mono', text: finding.code }),
                el('span', { text: finding.message }),
                finding.line ? el('span', { class: 'db-finding-line mono', text: `第 ${finding.line} 行` }) : null,
            ]),
        ]));
    }
    show($('db-report'), true);
}

function levelText(level) {
    if (level === 'error') return '错误';
    if (level === 'warn') return '警告';
    return '提示';
}

// ── 配置预览 ──────────────────────────────────────────────

async function toggleConfig() {
    if (!$('db-config').hidden) {
        show($('db-config'), false);
        return;
    }
    if (!selected) return;
    const path = $('db-config-path');
    const button = $('db-preview');
    busy(button, true);
    try {
        const file = await api('GET', `/dbstack/${encodeURIComponent(selected)}/config`);
        $('db-config-title').textContent = file.path;
        $('db-config-hint').textContent = [
            file.truncated ? `文件共 ${file.bytes} 字节，只显示开头一段` : `${file.bytes} 字节`,
            file.redacted ? '口令值已遮盖' : '',
        ].filter(Boolean).join(' · ');
        path.textContent = file.content;
        show($('db-config'), true);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

// ── 查询控制台 ────────────────────────────────────────────

function toggleConsole() {
    if (!$('db-console').hidden) {
        show($('db-console'), false);
        return;
    }
    if (!selected) return;
    renderConsoleMode();
    show($('db-console'), true);
    $('db-console-input').focus();
}

/// 只读模式下提示哪些语句可用，避免用户先写一条再被拒绝。
function renderConsoleMode() {
    const mode = $('db-console-mode');
    if (writable) {
        mode.textContent = '写语句已开启';
        mode.dataset.state = 'on';
    } else {
        mode.textContent = '只读：写语句需 daemon.dbstack.write';
        mode.dataset.state = 'off';
    }
    const placeholder = detail?.engine === FILE_ENGINE
        ? 'SELECT name FROM sqlite_master WHERE type = \'table\';'
        : detail?.engine === 'redis'
            ? 'INFO memory'
            : 'SELECT * FROM notes LIMIT 10;';
    $('db-console-input').placeholder = placeholder;
}

async function runQuery() {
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
        if (error.message === 'Unauthorized') return;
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
function clearConsoleResult() {
    clear($('db-console-head'));
    clear($('db-console-body'));
    show($('db-console-result'), false);
    show($('db-console-text'), false);
    show($('db-console-hint'), false);
    $('db-console-meta').textContent = '';
}

// ── 备份与恢复 ────────────────────────────────────────────

async function runBackup() {
    if (!selected) return;
    const button = $('db-backup-run');
    busy(button, true);
    try {
        const outcome = await api('POST', `/dbstack/${encodeURIComponent(selected)}/backups`);
        const file = outcome?.file;
        toast(file ? `已备份 ${file.name}` : '备份完成', 'success');
        if (outcome?.pruned?.length) {
            toast(`按保留份数清理了 ${outcome.pruned.length} 份旧备份`);
        }
        await loadBackups();
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

/// 头部按钮：展开或收起备份面板；展开时读一次清单。
function toggleBackups() {
    const panel = $('db-backups');
    if (!panel.hidden) {
        show(panel, false);
        return;
    }
    if (!selected) return;
    show(panel, true);
    loadBackups();
}

/// 读一次备份清单；期间切走了实例就不再覆盖当前视图。
async function loadBackups() {
    if (!selected) return;
    const name = selected;
    try {
        const listing = await api('GET', `/dbstack/${encodeURIComponent(name)}/backups`);
        if (name !== selected) return;
        backups = listing;
        renderBackups();
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        backups = null;
        $('db-backups-meta').textContent = '';
        $('db-backups-hint').textContent = `读不到备份清单：${error.message}`;
        show($('db-backup-table'), false);
        show($('db-backup-empty'), false);
    }
}

function renderBackups() {
    const panel = $('db-backups');
    if (!backups) return;
    const files = backups.backups || [];
    $('db-backups-meta').textContent = `${files.length} 份 · 保留 ${backups.keep} 份`;
    $('db-backups-hint').textContent = `目录：${backups.dir}`;
    const body = $('db-backup-body');
    clear(body);
    show($('db-backup-table'), files.length > 0);
    show($('db-backup-empty'), files.length === 0);
    if (!files.length) return;

    for (const file of files) {
        const restoreHint = restoreHintOf();
        const restore = el('button', {
            type: 'button',
            class: 'btn btn-sm',
            text: '恢复',
            disabled: Boolean(restoreHint),
            title: restoreHint,
            onclick: () => restoreBackup(file),
        });
        const remove = el('button', {
            type: 'button',
            class: 'btn btn-sm btn-quiet btn-danger-text',
            text: '删除',
            disabled: !writable,
            title: writable ? '' : '删除需要 daemon.dbstack.write',
            onclick: () => deleteBackup(file),
        });
        body.append(el('tr', {}, [
            el('td', { class: 'mono db-backup-name', text: file.name }),
            el('td', { class: 'db-backup-size mono', text: bytesOf(file.bytes) }),
            el('td', { class: 'db-backup-at mono', text: fmtDateTime(file.at) }),
            el('td', { class: 'db-backup-act' }, [restore, remove]),
        ]));
    }
    show(panel, true);
}

/// 恢复按钮不可用的原因；空串表示可恢复。
function restoreHintOf() {
    if (!writable) return '恢复需要 daemon.dbstack.write';
    if (detail?.engine === 'redis') return 'Redis 只在启动时读取 RDB：停库把备份覆盖成 dump.rdb，再启动服务';
    return '';
}

async function restoreBackup(file) {
    const ok = await confirmAction({
        title: '用备份覆盖当前库',
        text: `${file.name}\n当前数据会被这份备份替换，恢复前的库文件保留为 .pre-restore-*。`,
        okText: '覆盖',
        danger: true,
    });
    if (!ok) return;
    try {
        const body = await api('POST', `/dbstack/${encodeURIComponent(selected)}/restore`, {
            file: file.name,
        });
        toast(body?.message || '恢复完成', 'success');
        loadDetail(selected);
        await loadBackups();
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    }
}

async function deleteBackup(file) {
    const ok = await confirmAction({
        title: '删除备份',
        text: file.name,
        okText: '删除',
        danger: true,
    });
    if (!ok) return;
    try {
        await api(
            'DELETE',
            `/dbstack/${encodeURIComponent(selected)}/backups/${encodeURIComponent(file.name)}`,
        );
        toast(`已删除 ${file.name}`, 'success');
        await loadBackups();
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    }
}

/// 备份大小：按 1024 进制给一位小数，与 CLI 的口径一致。
function bytesOf(bytes) {
    const value = Number(bytes) || 0;
    if (value < 1024) return `${value} B`;
    if (value < 1024 * 1024) return `${(value / 1024).toFixed(1)} KB`;
    return `${(value / (1024 * 1024)).toFixed(1)} MB`;
}
