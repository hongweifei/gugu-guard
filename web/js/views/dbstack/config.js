// 配置预览与编辑：读文件、遮盖口令、保存后跑一次解析检查。

import { $, busy, clear, el, show } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { closePanels, master, session } from './store.js';
import { levelText } from './check.js';
import { renderReloadState } from './control.js';

export async function toggleConfig() {
    if (!$('db-config').hidden) {
        show($('db-config'), false);
        return;
    }
    if (!master.state.selected) return;
    closePanels(['db-config']);
    await loadConfig();
}

async function loadConfig() {
    const { selected, writable } = master.state;
    const button = $('db-preview');
    busy(button, true);
    try {
        const file = await api('GET', `/dbstack/${encodeURIComponent(selected)}/config`);
        session.configContent = file.content;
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
        reportError(error, '读取配置失败');
    } finally {
        busy(button, false);
    }
}

function editHint(file) {
    if (!master.state.writable) return '编辑配置需要 daemon.dbstack.write';
    if (file.redacted) return '文件里有口令，遮盖后的内容不能直接保存';
    if (file.truncated) return '文件太大，面板不提供编辑';
    return '';
}

export function startEditConfig() {
    const body = $('db-config-body');
    body.value = session.configContent;
    show($('db-config-path'), false);
    show(body, true);
    show($('db-config-edit'), false);
    show($('db-config-save'), true);
    $('db-config-meta').textContent = '编辑中';
    body.focus();
}

export async function saveConfig() {
    const { selected } = master.state;
    if (!selected) return;
    const button = $('db-config-save');
    const content = $('db-config-body').value;
    if (content === session.configContent) {
        toast('内容没有变化');
        return;
    }
    busy(button, true);
    try {
        const saved = await api('PUT', `/dbstack/${encodeURIComponent(selected)}/config`, {
            content,
        });
        session.configContent = content;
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
        master.loadDetail(selected);
    } catch (error) {
        reportError(error, '保存配置失败');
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
