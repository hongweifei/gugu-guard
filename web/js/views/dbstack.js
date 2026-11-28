// 数据库视图：列出纳管的 MySQL / MariaDB / PostgreSQL / Redis / SQLite 实例，
// 查看关键参数与巡检结论，预览与修改配置文件。
// 启停不在这里实现进程生命周期：实例用 process 关联受管进程，按钮转给进程管理。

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
    $('db-start').addEventListener('click', () => control('start', '启动'));
    $('db-stop').addEventListener('click', () => control('stop', '停止'));
    $('db-restart').addEventListener('click', () => control('restart', '重启'));
    $('db-check').addEventListener('click', () => runCheck());
    $('db-backup').addEventListener('click', () => toggleBackups());
    $('db-backup-run').addEventListener('click', () => runBackup());
    $('db-query').addEventListener('click', () => toggleConsole());
    $('db-preview').addEventListener('click', () => toggleConfig());
    $('db-report-close').addEventListener('click', () => show($('db-report'), false));
    $('db-config-close').addEventListener('click', () => show($('db-config'), false));
    $('db-config-edit').addEventListener('click', () => startEditConfig());
    $('db-config-save').addEventListener('click', () => saveConfig());
    $('db-config-reload').addEventListener('click', () => control('reload', '重载'));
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
        mode.textContent = `发现 ${instances.length} 个实例；可巡检、查配置、备份、改配置与启停`;
    } else {
        mode.textContent = `发现 ${instances.length} 个实例；只读模式（daemon.dbstack.write 未开启，巡检、查询与备份可用）`;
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
    show($('db-start'), has);
    show($('db-stop'), has);
    show($('db-restart'), has);
    $('db-check').disabled = !has;
    $('db-query').disabled = !has;
    $('db-backup').disabled = !has;
    renderControls();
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

// ── 启停与重载 ────────────────────────────────────────────

/// 启停按钮不可用的原因：没有关联进程时说明该去哪里登记。
function controlHint(view) {
    if (!view) return '';
    if (view.problem) return `配置项有问题，先修正：${view.problem}`;
    return '实例没有登记 process：启停交给进程管理，在 daemon.dbstack.instances 里写 process = "<进程名>"';
}

/// 三个控制按钮的可用性：没有关联进程就没有可操作的对象，运行状态决定启动还是停止。
function renderControls() {
    const has = Boolean(detail);
    const controlled = has && Boolean(detail.process) && !detail.problem;
    const reason = controlled ? '' : controlHint(detail);
    for (const [id, disabled] of [
        ['db-start', !controlled || detail?.running],
        ['db-stop', !controlled || !detail?.running],
        ['db-restart', !controlled],
    ]) {
        const button = $(id);
        button.disabled = has ? disabled : true;
        button.title = reason;
    }
}

/// 重载按钮跟在配置面板里：只要求实例登记了 process，与写开关无关。
/// 重载的实现就是重启受管进程，而启停本身不需要写开关；用写开关挡它只会与启停按钮自相矛盾。
function renderReloadState() {
    const button = $('db-config-reload');
    const process = Boolean(detail?.process);
    button.disabled = !process;
    button.title = process ? '重启受管进程：新的监听地址、端口与数据目录随本次重启生效' : '实例没有登记 process，重载无从执行';
}

/// 四种动作共用一条路径：服务端把它转给进程管理，这里只负责提示与刷新。
async function control(action, label) {
    if (!selected) return;
    const name = selected;
    const button = $(`db-${action === 'reload' ? 'config-reload' : action}`);
    if (button.disabled) return;
    busy(button, true);
    let done = false;
    try {
        const body = await api('POST', `/dbstack/${encodeURIComponent(name)}/${action}`);
        toast(body?.message || `${label}完成`, 'success');
        done = true;
    } catch (error) {
        if (error.message !== 'Unauthorized') toast(error.message, 'error');
    }
    // 先解除忙碌再做业务渲染，否则 busy 的复位会把禁用态一起打开。
    busy(button, false);
    if (action === 'reload') renderReloadState();
    if (!done) return;
    // 进程起落需要一点时间，稍等再读详情，看到的才是新状态。
    await new Promise((resolve) => setTimeout(resolve, 800));
    if (name === selected) await loadDetail(name);
}

// ── 配置预览与编辑 ────────────────────────────────────────

/// 最近一次读到的配置原文：编辑框以它为起点。
let configContent = '';

async function toggleConfig() {
    if (!$('db-config').hidden) {
        show($('db-config'), false);
        return;
    }
    if (!selected) return;
    await loadConfig();
}

async function loadConfig() {
    const button = $('db-preview');
    busy(button, true);
    try {
        const file = await api('GET', `/dbstack/${encodeURIComponent(selected)}/config`);
        configContent = file.content;
        $('db-config-title').textContent = file.path;
        $('db-config-meta').textContent = [
            file.truncated ? `共 ${file.bytes} 字节，只显示开头一段` : `${file.bytes} 字节`,
            file.redacted ? '口令值已遮盖' : '',
        ].filter(Boolean).join(' · ');
        $('db-config-hint').textContent = file.redacted
            ? '预览里的口令已遮盖；要改口令请编辑对应的密钥文件或环境变量，不要写进配置'
            : '数据库在启动时读取配置：保存后要重载（重启进程）才生效';
        $('db-config-path').textContent = file.content;
        show($('db-config-path'), true);
        show($('db-config-body'), false);
        show($('db-config-save'), false);
        show($('db-config-edit'), true);
        // 遮盖过的内容不能拿去编辑，否则保存会把口令写成星号。
        $('db-config-edit').disabled = !writable || file.redacted || file.truncated;
        $('db-config-edit').title = editHint(file);
        renderReloadState();
        renderConfigFindings([]);
        show($('db-config'), true);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
    } finally {
        busy(button, false);
    }
}

function editHint(file) {
    if (!writable) return '编辑配置需要 daemon.dbstack.write';
    if (file.redacted) return '文件里有口令，遮盖后的内容不能直接保存';
    if (file.truncated) return '文件太大，面板不提供编辑';
    return '';
}

function startEditConfig() {
    const body = $('db-config-body');
    body.value = configContent;
    show($('db-config-path'), false);
    show(body, true);
    show($('db-config-edit'), false);
    show($('db-config-save'), true);
    $('db-config-meta').textContent = '编辑中';
    body.focus();
}

async function saveConfig() {
    if (!selected) return;
    const button = $('db-config-save');
    const content = $('db-config-body').value;
    if (content === configContent) {
        toast('内容没有变化');
        return;
    }
    busy(button, true);
    try {
        const saved = await api('PUT', `/dbstack/${encodeURIComponent(selected)}/config`, {
            content,
        });
        configContent = content;
        toast(`已保存 ${saved.path}`, 'success');
        renderConfigFindings(saved.findings || []);
        show($('db-config-path'), true);
        $('db-config-path').textContent = content;
        show($('db-config-body'), false);
        show($('db-config-save'), false);
        show($('db-config-edit'), true);
        $('db-config-meta').textContent = '已保存 · 重启后生效';
        if (saved.backup) {
            $('db-config-hint').textContent = `原文件留底：${saved.backup}`;
        }
        loadDetail(selected);
    } catch (error) {
        if (error.message === 'Unauthorized') return;
        toast(error.message, 'error');
        $('db-config-hint').textContent = error.message;
    } finally {
        busy(button, false);
    }
}

/// 保存后的巡检结论：新配置能解析，但可能有需要人确认的项。
function renderConfigFindings(findings) {
    const list = $('db-config-findings');
    clear(list);
    if (!findings.length) {
        show(list, false);
        return;
    }
    for (const finding of findings) {
        list.append(el('li', { class: `db-finding db-finding-${finding.level}` }, [
            el('span', { class: 'db-finding-level', text: levelText(finding.level) }),
            el('span', { class: 'db-finding-text', text: finding.message }),
        ]));
    }
    show(list, true);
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
