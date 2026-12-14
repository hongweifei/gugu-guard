// 条目操作：剪切粘贴、解压，以及新建、改名、复制与删除。
//
// 每个动作都先按「不覆盖」提交，冲突时再确认一次后带 overwrite 重试；
// 这是服务端与前端共同的口径，避免默认覆盖。

import { $ } from '../../ui/dom.js';
import { api, request } from '../../core/api.js';
import { state } from '../../core/state.js';
import { confirmAction } from '../../ui/dialog.js';
import { promptText } from '../../ui/prompt.js';
import { isUnauthorized, reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';

import { CLIP_KEY, store } from './store.js';
import { join, parentOf } from './paths.js';
import { clearPreview, open as openDirectory, openFile, reload, renderEntries } from './browse.js';
import { isExistsError } from './transfer/index.js';

/// 剪贴板只放在 sessionStorage：标签页刷新后仍可粘贴，关掉标签页即失效。
export function readClipboard() {
    try {
        const raw = sessionStorage.getItem(CLIP_KEY);
        if (!raw) return null;
        const value = JSON.parse(raw);
        if (!value || typeof value.path !== 'string' || !value.path || typeof value.node !== 'string' || !value.node) {
            return null;
        }
        return {
            node: value.node,
            path: value.path,
            name: typeof value.name === 'string' && value.name ? value.name : value.path.replace(/[\\/]+$/, '').split('/').pop(),
        };
    } catch {
        return null;
    }
}

export function setClipboard(value) {
    store.clipboard = value;
    if (value) sessionStorage.setItem(CLIP_KEY, JSON.stringify(value));
    else sessionStorage.removeItem(CLIP_KEY);
    renderClipboard();
    if (store.entries.length) renderEntries(store.entries);
}

/// 剪贴条：只报来源与节点，粘贴目标由当前目录决定。
export function renderClipboard() {
    const bar = $('files-clip');
    const paste = $('files-paste');
    const clip = store.clipboard;
    if (!clip) {
        bar.hidden = true;
        paste.hidden = true;
        return;
    }
    const place = clip.node === state.node ? '当前节点' : `节点 ${clip.node}`;
    $('clip-label').textContent = `已剪切「${clip.name}」（${place}）`;
    bar.hidden = false;
    paste.hidden = !store.writable;
    paste.disabled = !store.writable;
    paste.textContent = `粘贴 ${clip.name}`;
    paste.title = clip.node === state.node ? '移动到当前目录' : `从节点 ${clip.node} 搬运到当前目录`;
}

export function cutEntry(entry) {
    setClipboard({ node: state.node, path: entry.path, name: entry.name });
    toast(`已剪切「${entry.name}」，打开目标目录后点「粘贴」`, 'success');
}

/// 粘贴：同节点复用改名端点，跨节点交给中心节点的搬运端点。
export async function pasteClipboard() {
    const clip = store.clipboard;
    if (!clip || !store.writable) return;
    const source = { ...clip };
    const target = join(store.current, source.name);
    const sameNode = source.node === state.node;
    if (sameNode && target === source.path) {
        toast('来源已经在当前目录', 'info');
        return;
    }

    const query = `?from=${encodeURIComponent(source.path)}`;
    const url = sameNode ? `/fs/rename${query}` : `/fs/transfer${query}`;
    const send = sameNode ? api : request;
    const body = sameNode
        ? { from: source.path, to: target }
        : { from: source.path, to: target, from_node: source.node, to_node: state.node };

    const button = $('files-paste');
    button.disabled = true;
    button.textContent = sameNode ? '粘贴中…' : '搬运中…';
    try {
        let result = null;
        try {
            result = await send('POST', url, { ...body, overwrite: false });
        } catch (error) {
            if (isUnauthorized(error)) return;
            if (!isExistsError(error)) {
                toast(error.message || '粘贴失败', 'error');
                return;
            }
            const ok = await confirmAction({
                title: '覆盖目标',
                text: `「${target}」已经存在，确认删掉它并把「${source.name}」放进去？`,
                okText: '覆盖',
                danger: true,
            });
            if (!ok) return;
            result = await send('POST', url, { ...body, overwrite: true });
        }
        toast(result?.message || `已移动到 ${target}`, 'success');
        setClipboard(null);
        if (store.selected?.path === source.path) clearPreview();
        await reload();
    } catch (error) {
        reportError(error, '粘贴失败');
    } finally {
        renderClipboard();
    }
}

/// 解压归档到旁边的同名目录；目标已存在时先确认整目录覆盖。
///
/// 进行中把按钮置成「解压中」，比飘一条提示更贴位置，重绘后按钮自然恢复。
export async function extractEntry(entry, button) {
    if (!store.writable) return;
    const url = `/fs/extract?path=${encodeURIComponent(entry.path)}`;
    const setBusy = (on) => {
        if (!button) return;
        button.disabled = on;
        button.textContent = on ? '解压中' : '解压';
    };
    setBusy(true);
    try {
        const result = await api('POST', url, { path: entry.path });
        toast(result?.message || `已解压 ${entry.name}`, 'success');
        await reload();
        return;
    } catch (error) {
        if (isUnauthorized(error)) return;
        if (!String(error?.message || '').includes('目标已存在')) {
            toast(error?.message || `解压 ${entry.name} 失败`, 'error');
            return;
        }
    } finally {
        setBusy(false);
    }

    const ok = await confirmAction({
        title: '覆盖解压目标',
        text: `「${entry.name}」对应的目标目录已经存在，确认删掉它并重新解压？`,
        okText: '覆盖',
        danger: true,
    });
    if (!ok) return;
    setBusy(true);
    try {
        const result = await api('POST', url, { path: entry.path, overwrite: true });
        toast(result?.message || `已解压 ${entry.name}`, 'success');
        await reload();
    } catch (error) {
        reportError(error, `解压 ${entry.name} 失败`);
    } finally {
        setBusy(false);
    }
}

export async function createEntry(kind) {
    if (!store.writable) return;
    const dir = kind === 'dir';
    const name = await promptText({
        title: dir ? '新建目录' : '新建文件',
        label: dir ? '目录名（可以写多级，用 / 分隔）' : '文件名',
        okText: '创建',
        hint: `创建在 ${store.current}`,
    });
    if (!name) return;
    const path = join(store.current, name);
    // 路径同时放进查询串：审计中间件在读完请求体之前就要记下对象。
    const url = dir
        ? `/fs/mkdir?path=${encodeURIComponent(path)}`
        : `/fs/touch?path=${encodeURIComponent(path)}`;
    try {
        const result = dir
            ? await api('POST', url, { path, parents: true })
            : await api('POST', url, { path });
        toast(result?.message || (dir ? '目录已创建' : '文件已创建'), 'success');
        await reload();
        if (!dir) {
            const entry = store.entries.find((item) => item.path === result?.path);
            if (entry) await openFile(entry);
        }
    } catch (error) {
        reportError(error, '创建失败');
    }
}

export async function renameEntry(entry) {
    const to = await promptText({
        title: '重命名 / 移动',
        label: '新路径',
        value: entry.path,
        okText: '提交',
        hint: '只改名字就写文件名；写完整路径可以把条目移动到别的目录。',
    });
    if (!to) return;
    const target = targetPath(entry, to);
    if (!target || target === entry.path) return;
    try {
        const url = `/fs/rename?from=${encodeURIComponent(entry.path)}`;
        const result = await relocate(url, entry.path, target);
        if (!result) return;
        toast(`已重命名为 ${target}`, 'success');
        if (entry.path === store.current) openDirectory(parentOf(target));
        else await reload();
    } catch (error) {
        reportError(error, '重命名失败');
    }
}

export async function copyEntry(entry) {
    const to = await promptText({
        title: '复制到',
        label: '目标路径',
        value: `${entry.path}.copy`,
        okText: '复制',
        hint: '目标已存在时会再确认一次是否覆盖。',
    });
    if (!to) return;
    const target = targetPath(entry, to);
    if (!target || target === entry.path) return;
    try {
        const url = `/fs/copy?from=${encodeURIComponent(entry.path)}`;
        const result = await relocate(url, entry.path, target);
        if (!result) return;
        toast(`已复制到 ${target}`, 'success');
        await reload();
    } catch (error) {
        reportError(error, '复制失败');
    }
}

/// 改名与复制共用「先按不覆盖提交，冲突时确认后重试」的流程；用户取消时返回 null。
/// 提示框允许只写名字；服务端按配置文件所在目录解析相对路径，
/// 这里统一补成条目所在目录，改名才符合「只改名字」的直觉。
function targetPath(entry, raw) {
    const value = raw.trim().replace(/\\/g, '/');
    if (!value) return '';
    if (/^(?:[A-Za-z]:\/|\/)/.test(value)) return value;
    return join(parentOf(entry.path), value);
}

async function relocate(url, from, to) {
    try {
        return await api('POST', url, { from, to, overwrite: false });
    } catch (error) {
        if (isUnauthorized(error) || !isExistsError(error)) throw error;
    }
    const ok = await confirmAction({
        title: '覆盖目标',
        text: `「${to}」已经存在，确认覆盖？`,
        okText: '覆盖',
        danger: true,
    });
    if (!ok) return null;
    return api('POST', url, { from, to, overwrite: true });
}

export async function removeEntry(entry) {
    const ok = await confirmAction({
        title: '删除',
        text: entry.is_dir
            ? `确认删除目录「${entry.name}」？目录内的全部内容会一并删除，无法撤销。`
            : `确认删除文件「${entry.name}」？此操作无法撤销。`,
        okText: '删除',
        danger: true,
    });
    if (!ok) return;
    try {
        const url = `/fs?path=${encodeURIComponent(entry.path)}&recursive=${entry.is_dir}`;
        const result = await api('DELETE', url);
        toast(result?.message || '已删除', 'success');
        if (store.selected?.path === entry.path) clearPreview();
        await reload();
    } catch (error) {
        reportError(error, '删除失败');
    }
}
