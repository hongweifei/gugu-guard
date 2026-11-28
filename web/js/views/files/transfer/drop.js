// 目录与拖拽：整目录上传按原结构先建目录再传文件，拖入文件与目录共用同一条路径。

import { api } from '../../../core/api.js';
import { $ } from '../../../ui/dom.js';
import { reportError } from '../../../ui/report.js';
import { toast } from '../../../ui/toast.js';

import { store } from '../store.js';
import { join } from '../paths.js';
import { reload } from '../browse.js';
import { uploadMany, uploadOne } from './upload.js';
import { reportTransferError } from './progress.js';

/// 「上传目录」：`webkitRelativePath` 里带着顶层目录与相对结构。
export async function uploadDirectory(files) {
    if (!store.writable) {
        toast('当前是只读模式，无法上传', 'info');
        return;
    }
    if (!files.length) return;
    const items = files.map((file) => {
        const rel = file.webkitRelativePath || file.name;
        const parts = rel.split('/');
        const dir = parts.length > 1 ? join(store.current, parts.slice(0, -1).join('/')) : store.current;
        return { dir, file };
    });
    // 先按深度建目录再传文件；mkdir 的 parents 语义让重复调用无害。
    for (const dir of [...new Set(items.map((item) => item.dir))].sort()) {
        await api('POST', `/fs/mkdir?path=${encodeURIComponent(dir)}`, { path: dir, parents: true }).catch((error) => {
            reportError(error, '创建目录失败');
        });
    }
    await uploadMany(items);
    await reload();
}

/// 整块视图接收拖拽：拖入文件或目录都按原结构上传。
export function initDrop() {
    const view = $('view-files');
    let depth = 0;
    const carriesFiles = (event) => Array.from(event.dataTransfer?.types || []).includes('Files');

    view.addEventListener('dragenter', (event) => {
        if (!carriesFiles(event)) return;
        event.preventDefault();
        depth += 1;
        $('files-drop-path').textContent = store.current || '根目录';
        $('files-drop').hidden = false;
    });
    view.addEventListener('dragover', (event) => {
        if (carriesFiles(event)) event.preventDefault();
    });
    view.addEventListener('dragleave', () => {
        depth = Math.max(0, depth - 1);
        if (!depth) $('files-drop').hidden = true;
    });
    view.addEventListener('drop', (event) => {
        if (!carriesFiles(event)) return;
        event.preventDefault();
        depth = 0;
        $('files-drop').hidden = true;
        dropItems(event.dataTransfer);
    });
}

/// 拖入的可能是若干文件，也可能是整个目录；目录按原结构先建后传。
async function dropItems(data) {
    if (!store.writable) {
        toast('当前是只读模式，无法上传', 'info');
        return;
    }
    const items = Array.from(data.items || [])
        .map((item) => (typeof item.webkitGetAsEntry === 'function' ? item.webkitGetAsEntry() : null))
        .filter(Boolean);
    try {
        if (!items.length) {
            await uploadMany(Array.from(data.files || []).map((file) => ({ dir: store.current, file })));
        } else {
            for (const item of items) {
                if (item.isFile) await uploadOne(store.current, await fileOf(item));
                else if (item.isDirectory) await uploadEntryDir(item, store.current);
            }
        }
    } catch (error) {
        reportTransferError(error, '上传失败');
    }
    await reload();
}

async function uploadEntryDir(dirEntry, parent) {
    const target = join(parent, dirEntry.name);
    await api('POST', `/fs/mkdir?path=${encodeURIComponent(target)}`, { path: target, parents: true });
    for (const child of await readEntries(dirEntry)) {
        if (child.isFile) {
            await uploadOne(target, await fileOf(child));
        } else if (child.isDirectory) {
            await uploadEntryDir(child, target);
        }
    }
}

/// 目录项要分批读，直到返回空批。
function readEntries(dirEntry) {
    return new Promise((resolve, reject) => {
        const reader = dirEntry.createReader();
        const all = [];
        const next = () => {
            reader.readEntries((batch) => {
                if (!batch.length) {
                    resolve(all);
                    return;
                }
                all.push(...batch);
                next();
            }, reject);
        };
        next();
    });
}

function fileOf(entry) {
    return new Promise((resolve, reject) => entry.file(resolve, reject));
}
