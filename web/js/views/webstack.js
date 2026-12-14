// Web 服务视图：列出纳管的 nginx / OpenResty / Caddy 实例，展开站点明细，
// 执行配置校验与重载，并在面板里读写配置文件。
// 只读能力（看实例、看站点）零配置可用；重载与写配置要守护进程打开 webstack.write。

import { $, busy, clear, el, show } from '../ui/dom.js';
import { api } from '../core/api.js';
import { confirmAction } from '../ui/dialog.js';
import { isUnauthorized, reportError } from '../ui/report.js';
import { toast } from '../ui/toast.js';
import { createMaster } from './master.js';

/// 站点表的两种空态：还没选实例与实例确实没有站点。
const SITES_EMPTY = {
    none: ['尚未选择实例', '从实例列表选择一个实例，查看它的站点与来源文件。'],
    empty: ['没有解析到站点', '配置里没有 server 块或站点块，或解析过程给出了告警。'],
};

/// 巡检结论的级别名：报告面板用中文，与命令行输出同一套说法。
const CERT_LEVEL = { error: '错误', warn: '警告', info: '提示' };

const master = createMaster({
    url: '/webstack',
    ids: {
        mode: 'web-mode',
        refresh: 'web-refresh',
        list: 'web-list',
        listEmpty: 'web-list-empty',
        report: 'web-report',
        reportTitle: 'web-report-title',
        reportMeta: 'web-report-meta',
    },
    texts: {
        problems: (count, problems) => `发现 ${count} 个实例；配置项有 ${problems.length} 处问题：${problems.join('；')}`,
        empty: '没有发现实例：在 daemon.webstack.instances 里登记，或把 nginx / caddy 放到常见安装位置',
        ready: (count) => `发现 ${count} 个实例；可校验、重载与改配置`,
        readOnly: (count) => `发现 ${count} 个实例；只读模式（daemon.webstack.write 未开启，校验可用）`,
    },
});

/// 当前编辑器针对的实例；为空表示编辑器未打开。
let editing = null;

/// 证书巡检结果按证书路径索引：站点表的 TLS 列据此显示到期与结论。
let certIndex = new Map();

export function initWebstack() {
    $('web-refresh').addEventListener('click', () => {
        master.load(true);
        refreshCerts();
    });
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

    master.configure({
        describe,
        renderDetail,
        onPicked: closeEditor,
        onReset: closeEditor,
    });
}

export function webstackActivate() {
    master.activate();
    refreshCerts();
}

export function webstackReset() {
    certIndex = new Map();
    master.reset();
}

function describe(item) {
    return {
        state: item.running ? 'running' : 'stopped',
        badge: item.running ? '运行中' : '未运行',
        tone: item.running ? 'badge-ok' : 'badge-idle',
        meta: label(item),
        sub: [
            item.listening?.length ? `端口 ${item.listening.join('、')}` : '未探到监听端口',
            `${item.site_count} 个站点`,
        ].join(' · '),
        problem: item.problem || item.config_error || item.config_warning || null,
    };
}

function label(item) {
    return item.version ? `${item.engine} ${item.version}` : item.engine;
}

function renderDetail() {
    const { detail, writable } = master.state;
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
            el('td', { class: 'wt-tls' }, tlsCell(site)),
            el('td', { class: 'wt-file' }, [file]),
        ]));
    }
}

// ── 证书 ──────────────────────────────────────────────────

/// 拉一次巡检结果，索引就绪后重绘站点表；失败时清空索引，TLS 列退回「未巡检」。
async function refreshCerts() {
    try {
        const report = await api('GET', '/certs');
        const index = new Map();
        for (const item of report?.inspections || []) {
            index.set(certKey(item.cert), item);
        }
        certIndex = index;
    } catch (error) {
        if (isUnauthorized(error)) return;
        certIndex = new Map();
    }
    master.renderDetail();
}

/// 路径比对前统一分隔符与大小写：Windows 的巡检结果与配置解析可能给出两种写法。
function certKey(path) {
    return String(path || '').replace(/\\/g, '/').toLowerCase();
}

/// TLS 列的单元格：一个站点可能引用多张证书，逐张给出剩余天数与到期日。
function tlsCell(site) {
    const certs = site.certs || [];
    if (!certs.length) {
        return [el('span', {
            class: `badge ${site.ssl ? 'badge-warn' : 'badge-idle'}`,
            text: site.ssl ? 'TLS · 路径未定位' : '明文',
            title: site.ssl ? '站点开了 TLS，但证书路径写成了变量或由全局配置提供，巡检不解析这一行' : '',
        })];
    }
    return certs.map((pair) => tlsItem(pair, certIndex.get(certKey(pair.cert))));
}

function tlsItem(pair, found) {
    const leaf = found?.chains?.[0]?.certificates?.[0];
    const tone = found
        ? (found.findings?.some((finding) => finding.level === 'error') ? 'badge-bad'
            : found.findings?.some((finding) => finding.level === 'warn') ? 'badge-warn' : 'badge-ok')
        : 'badge-idle';
    const head = !found ? 'TLS · 未巡检' : leaf ? `TLS · ${remaining(leaf.days_left)}` : 'TLS · 无法解析';
    return el('button', {
        type: 'button',
        class: 'web-tls-item',
        title: `${pair.cert}；点击看证书详情`,
        onclick: () => openCert(pair, found),
    }, [
        el('span', { class: `badge ${tone}`, text: head }),
        el('span', {
            class: 'web-tls-meta mono',
            text: leaf ? leaf.not_after.slice(0, 10) : shortPath(pair.cert),
        }),
    ]);
}

/// 剩余天数按天给，已过期说清过了几天。
function remaining(days) {
    if (typeof days !== 'number') return '天数未知';
    return days < 0 ? `过期 ${-days} 天` : `${days} 天`;
}

/// 证书详情放进校验报告面板：字段、全部结论与私钥配对情况。
function openCert(pair, found) {
    master.openReport('证书详情', found ? found.origin : pair.cert);
    const out = $('web-report-out');
    out.classList.add('cert-detail');
    out.textContent = describeCert(pair, found);
}

function describeCert(pair, found) {
    if (!found) {
        return [
            `证书文件 ${pair.cert}`,
            pair.key ? `私钥文件 ${pair.key}` : '私钥未写在站点配置里，可能由全局配置提供',
            '',
            '这次巡检没有覆盖这份证书：确认路径存在后点「刷新」重试。',
        ].join('\n');
    }
    const lines = [
        `名称 ${found.name}`,
        `来源 ${found.origin}`,
        `证书 ${found.cert}`,
    ];
    if (found.key) lines.push(`私钥 ${found.key}${keyState(found.key_matched)}`);
    for (const chain of found.chains || []) {
        chain.certificates.forEach((leaf, index) => {
            lines.push('', index === 0 ? '叶证书' : `链证书 ${index}`);
            lines.push(`  主体 ${leaf.subject}`);
            lines.push(`  签发者 ${leaf.issuer}`);
            lines.push(`  序列号 ${leaf.serial}`);
            lines.push(`  有效期 ${leaf.not_before} → ${leaf.not_after}（剩 ${remaining(leaf.days_left)}）`);
            lines.push(`  密钥 ${leaf.key_algorithm}${leaf.key_bits ? ` ${leaf.key_bits} 位` : ''}`);
            lines.push(`  签名 ${leaf.signature_algorithm}`);
            if (leaf.san?.length) lines.push(`  域名 ${leaf.san.join(', ')}`);
            if (leaf.self_signed) lines.push('  自签 是');
        });
    }
    const findings = found.findings || [];
    lines.push('', findings.length ? '结论：' : '结论：通过，没有发现问题');
    for (const finding of findings) {
        lines.push(`  [${CERT_LEVEL[finding.level] || finding.level}] ${finding.message}`);
    }
    return lines.join('\n');
}

function keyState(matched) {
    if (matched === true) return '（与叶证书配对）';
    if (matched === false) return '（与叶证书不配对）';
    return '（没有比对）';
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
    const { selected } = master.state;
    if (!selected) return;
    const button = $(kind === 'test' ? 'web-test' : 'web-reload');
    const title = kind === 'test' ? '校验' : '重载';
    busy(button, true);
    try {
        const report = await api('POST', `/webstack/${encodeURIComponent(selected)}/${kind}`);
        renderReport(`${title}结果`, report);
        toast(kind === 'test'
            ? (report.ok ? '配置校验通过' : '配置校验未通过')
            : '已让实例重新加载配置', report.ok ? 'success' : 'error');
        if (kind === 'reload') master.loadDetail(selected);
    } catch (error) {
        reportError(error, `${title}失败`);
        renderReport(`${title}失败`, null, error.message);
    } finally {
        busy(button, false);
    }
}

function renderReport(title, report, failure) {
    const out = $('web-report-out');
    out.classList.remove('cert-detail');
    if (!report) {
        master.openReport(title);
        out.textContent = failure || '';
        return;
    }
    master.openReport(title, [
        report.ok ? '通过' : '未通过',
        `${report.elapsed_ms} ms`,
        report.command,
    ].join(' · '));
    out.textContent = report.output || '（命令没有输出）';
}

// ── 配置读写 ──────────────────────────────────────────────

function toggleEditor() {
    if (!$('web-editor').hidden) {
        closeEditor();
        return;
    }
    editing = master.state.selected;
    $('web-editor-path').value = master.state.detail?.config || '';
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
    if (!master.state.selected) return;
    editing = master.state.selected;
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
        reportError(error, '读取配置失败');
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
        master.loadDetail(editing);
    } catch (error) {
        reportError(error, '保存未通过，文件已回滚');
        renderReport('保存失败', null, error.message);
    } finally {
        busy(button, false);
    }
}
