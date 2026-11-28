// 备份与恢复：列清单、立即备份、用备份覆盖当前库、删除单份。

import { $, busy, clear, el, show } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { fmtBytes, fmtDateTime } from '../../core/format.js';
import { confirmAction } from '../../ui/dialog.js';
import { isUnauthorized, reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { closePanels, master, session } from './store.js';

export async function runBackup() {
    const { selected } = master.state;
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
        reportError(error, '备份失败');
    } finally {
        busy(button, false);
    }
}

/// 头部按钮：展开或收起备份面板；展开时读一次清单。
export function toggleBackups() {
    const panel = $('db-backups');
    if (!panel.hidden) {
        show(panel, false);
        return;
    }
    if (!master.state.selected) return;
    closePanels(['db-backups']);
    show(panel, true);
    loadBackups();
}

/// 读一次备份清单；期间切走了实例就不再覆盖当前视图。
async function loadBackups() {
    const { selected } = master.state;
    if (!selected) return;
    const name = selected;
    try {
        const listing = await api('GET', `/dbstack/${encodeURIComponent(name)}/backups`);
        if (name !== master.state.selected) return;
        session.backups = listing;
        renderBackups();
    } catch (error) {
        if (isUnauthorized(error)) return;
        session.backups = null;
        $('db-backups-meta').textContent = '';
        $('db-backups-hint').textContent = `读不到备份清单：${error.message}`;
        show($('db-backup-table'), false);
        show($('db-backup-empty'), false);
    }
}

function renderBackups() {
    const { backups } = session;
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
            disabled: !master.state.writable,
            title: master.state.writable ? '' : '删除需要 daemon.dbstack.write',
            onclick: () => deleteBackup(file),
        });
        body.append(el('tr', {}, [
            el('td', { class: 'mono db-backup-name', text: file.name }),
            el('td', { class: 'db-backup-size mono', text: fmtBytes(file.bytes) }),
            el('td', { class: 'db-backup-at mono', text: fmtDateTime(file.at) }),
            el('td', { class: 'db-backup-act' }, [restore, remove]),
        ]));
    }
    show($('db-backups'), true);
}

/// 恢复按钮不可用的原因；空串表示可恢复。
function restoreHintOf() {
    if (!master.state.writable) return '恢复需要 daemon.dbstack.write';
    if (master.state.detail?.engine === 'redis') return 'Redis 只在启动时读取 RDB：停库把备份覆盖成 dump.rdb，再启动服务';
    return '';
}

async function restoreBackup(file) {
    const { selected } = master.state;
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
        master.loadDetail(selected);
        await loadBackups();
    } catch (error) {
        reportError(error, '恢复失败');
    }
}

async function deleteBackup(file) {
    const { selected } = master.state;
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
        reportError(error, '删除备份失败');
    }
}
