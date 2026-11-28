// 目录浏览与预览编辑：读目录、渲染条目与面包屑、打开文件、保存文本。
//
// 行内动作不在这里实现：点击时按 data-act 查 `rowActions`，由 index.js 装配。

import { $, busy } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { state } from '../../core/state.js';
import { esc, fmtBytes, fmtDateTime } from '../../core/format.js';
import { toast } from '../../ui/toast.js';

import { hooks, rowActions, store } from './store.js';
import {
    actionButton, crumbs, isArchive, isRoot, isUnder, rootLabel, span,
} from './paths.js';

/// 读根目录清单与写权限；返回后由调用方接着读当前目录。
export async function loadRoots() {
    try {
        const data = await api('GET', '/fs/roots');
        store.roots = data?.roots || [];
        store.writable = Boolean(data?.writable);
        renderRoots();
        renderMode();
    } catch (error) {
        if (error.message !== 'Unauthorized') toast(error.message || '读取文件根目录失败', 'error');
    }
}

function renderRoots() {
    const select = $('files-root');
    select.replaceChildren();
    for (const root of store.roots) {
        select.append(new Option(rootLabel(root), root));
    }
    // 只有一个根时下拉没有信息量，隐藏后由面包屑承担全部导航。
    select.hidden = store.roots.length < 2;
}

/// 只读模式下写入口整体关闭，并用一行说明告诉用户去哪里打开。
export function renderMode() {
    const note = $('files-mode');
    note.hidden = store.writable;
    note.textContent = '只读模式：在 gugu.toml 的 [daemon.web] 里把 fs_write 设为 true 后重启守护进程，才能上传、新建、改名与删除。';
    for (const id of ['files-upload', 'files-upload-dir', 'files-mkdir', 'files-touch']) {
        $(id).disabled = !store.writable;
    }
    hooks.afterModeChange();
}

/// 读当前目录并重绘；序号保证晚到的旧响应不覆盖新状态。
export async function reload() {
    const ticket = ++store.seq;
    try {
        const query = store.current ? `?path=${encodeURIComponent(store.current)}` : '';
        const listing = await api('GET', `/fs/list${query}`);
        if (ticket !== store.seq) return;
        store.current = listing.path;
        store.upTarget = listing.parent || null;
        store.writable = Boolean(listing.writable);
        renderMode();
        syncRootSelect();
        renderCrumbs(listing.path);
        renderEntries(listing.entries || []);
        $('files-up').disabled = !store.upTarget;
    } catch (error) {
        if (ticket !== store.seq) return;
        if (error.message === 'Unauthorized') return;
        toast(error.message || '读取目录失败', 'error');
    }
}

export function open(path) {
    if (!path || path === store.current) return;
    store.current = path;
    clearPreview();
    reload();
}

export function goUp() {
    if (store.upTarget) open(store.upTarget);
}

function syncRootSelect() {
    const root = store.roots.find((item) => isUnder(store.current, item));
    if (root) $('files-root').value = root;
}

function renderCrumbs(path) {
    const nav = $('files-crumbs');
    nav.replaceChildren();
    const items = crumbs(path, store.roots);
    items.forEach((item, index) => {
        if (index) nav.append(span('crumb-sep', '/'));
        const button = document.createElement('button');
        button.type = 'button';
        button.className = 'crumb';
        button.textContent = item.name;
        button.title = item.path;
        if (index === items.length - 1) button.setAttribute('aria-current', 'page');
        else button.addEventListener('click', () => open(item.path));
        nav.append(button);
    });
    nav.title = path;
    $('files-up').title = store.upTarget ? `上一级：${store.upTarget}` : '已在根目录';
}

export function renderEntries(list) {
    store.entries = list;
    const body = $('ftable-body');
    const table = $('ftable');
    const empty = $('files-empty');
    if (!list.length) {
        body.replaceChildren();
        table.hidden = true;
        empty.hidden = false;
        empty.innerHTML = '<h3>这个目录是空的</h3><p>用上方的「上传」「新建目录」或「新建文件」开始</p>';
        return;
    }
    table.hidden = false;
    empty.hidden = true;
    body.innerHTML = list.map((entry, index) => rowHtml(entry, index)).join('');
}

function rowHtml(entry, index) {
    const kind = entry.kind === 'dir' ? 'dir' : (entry.kind === 'link' ? 'link' : 'file');
    const size = entry.is_dir ? '—' : fmtBytes(entry.size);
    const actions = [];
    // 目录下载在服务端打包成 zip；符号链接的目标可能在白名单之外，不提供下载。
    if (entry.kind !== 'link') actions.push(actionButton('download', entry.is_dir ? '打包' : '下载', false));
    // 归档解压到旁边的同名目录；只读模式与符号链接都不提供入口。
    if (store.writable && entry.kind !== 'link' && isArchive(entry.name)) {
        actions.push(actionButton('extract', '解压', false));
    }
    // 白名单根不可剪切：根不能被搬走；符号链接搬的是链接本身，语义容易误解。
    if (store.writable && entry.kind !== 'link' && !isRoot(entry.path, store.roots)) {
        actions.push(actionButton('cut', '剪切', false));
    }
    actions.push(actionButton('rename', '改名', !store.writable));
    actions.push(actionButton('copy', '复制', !store.writable));
    // 白名单根自身不提供删除：删掉根等于把整个视图删空。
    if (store.writable && !isRoot(entry.path, store.roots)) actions.push(actionButton('remove', '删除', false, true));
    const mark = entry.readonly ? '<span class="badge badge-idle">只读</span>' : '';
    const cut = store.clipboard && store.clipboard.node === state.node && store.clipboard.path === entry.path;
    return `<tr data-index="${index}"${cut ? ' class="ft-cut"' : ''}>
        <td class="ft-name">
            <button type="button" class="ft-open" data-act="open">
                <i class="ft-icon ${kind}"></i><span>${esc(entry.name)}</span>${mark}
            </button>
        </td>
        <td class="ft-size mono">${size}</td>
        <td class="ft-time mono">${esc(fmtDateTime(entry.modified))}</td>
        <td class="ft-actions">${actions.join('')}</td>
    </tr>`;
}

/// 行点击：按 data-act 分派到装配好的动作。
export function onRowClick(event) {
    const button = event.target.closest('button[data-act]');
    if (!button) return;
    const row = button.closest('tr');
    if (!row) return;
    const entry = store.entries[Number(row.dataset.index)];
    if (!entry) return;
    const action = rowActions[button.dataset.act];
    if (action) action(entry, button);
}

/// 打开一个文件的预览；序号保证快速连续点击只显示最后一次。
export async function openFile(entry) {
    const ticket = ++store.seq;
    try {
        const file = await api('GET', `/fs/read?path=${encodeURIComponent(entry.path)}`);
        if (ticket !== store.seq) return;
        renderPreview(entry, file);
    } catch (error) {
        if (ticket !== store.seq) return;
        if (error.message !== 'Unauthorized') toast(error.message || '读取文件失败', 'error');
    }
}

function renderPreview(entry, file) {
    store.selected = entry;
    store.dirty = false;
    $('files-preview-name').textContent = entry.name;
    $('files-preview-name').title = entry.path;
    const meta = [fmtBytes(file.size)];
    if (!file.binary) meta.push(file.encoding.toUpperCase());
    if (file.truncated) meta.push('只显示开头 1 MB');
    $('files-preview-meta').textContent = meta.join(' · ');

    $('files-download').hidden = false;
    const editor = $('files-editor');

    if (file.binary) {
        editor.hidden = true;
        editor.value = '';
        $('files-save').hidden = true;
        $('files-hint').hidden = false;
        $('files-hint').textContent = '这是二进制文件，不提供文本预览；用「下载」取回原文件。';
        return;
    }

    editor.hidden = false;
    editor.value = file.content;
    // 截断的预览只读了开头，直接保存会丢掉尾部，因此这种情况下不开放编辑。
    const editable = store.writable && !file.truncated;
    editor.readOnly = !editable;
    editor.classList.toggle('readonly', !editable);
    $('files-hint').hidden = true;
    $('files-save').hidden = !editable;
    updateSaveState();
}

export function clearPreview() {
    store.selected = null;
    store.dirty = false;
    $('files-preview-name').textContent = '未选择文件';
    $('files-preview-name').title = '';
    $('files-preview-meta').textContent = '';
    $('files-download').hidden = true;
    $('files-save').hidden = true;
    const editor = $('files-editor');
    editor.hidden = true;
    editor.value = '';
    $('files-hint').hidden = false;
    $('files-hint').textContent = '选择左侧文件查看内容';
}

function updateSaveState() {
    const button = $('files-save');
    button.disabled = !store.dirty;
    button.textContent = store.dirty ? '保存' : '已保存';
}

/// 编辑器输入：只改脏标记，不触发重绘。
export function markDirty() {
    store.dirty = true;
    updateSaveState();
}

export async function save() {
    if (!store.selected || !store.dirty) return;
    const button = $('files-save');
    const path = store.selected.path;
    busy(button, true);
    try {
        const result = await api('PUT', `/fs/write?path=${encodeURIComponent(path)}`, {
            path,
            content: $('files-editor').value,
            create: false,
        });
        store.dirty = false;
        toast(result?.message || '已保存', 'success');
        await reload();
        const entry = store.entries.find((item) => item.path === path);
        if (entry) await openFile(entry);
    } catch (error) {
        if (error.message !== 'Unauthorized') toast(error.message || '保存失败', 'error');
    } finally {
        busy(button, false);
        updateSaveState();
    }
}

