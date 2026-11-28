// 下载与上传：流式下载、整包上传、分片续传、目录上传与拖拽。
//
// 进度只用一行传输条展示；取消只中止请求，分片会话与已收字节留在服务端，
// 重新选中同一个文件即可接着传。

import { $ } from '../../ui/dom.js';
import { api, fetchStream, uploadXhr } from '../../core/api.js';
import { state } from '../../core/state.js';
import { fmtBytes } from '../../core/format.js';
import { confirmAction } from '../../ui/dialog.js';
import { toast } from '../../ui/toast.js';

import { CHUNK, RESUME_KEY, RETRY, store } from './store.js';
import { join } from './paths.js';
import { reload } from './browse.js';

export async function download(entry) {
    const archive = entry.is_dir;
    const name = archive ? `${entry.name}.zip` : entry.name;
    // 「另存为」必须在用户手势里调用，放在第一次 await 之前。
    const sink = await pickSink(name);
    if (!sink) return;

    const task = beginTransfer(`${archive ? '打包下载' : '下载'} ${entry.name}`);
    const path = archive
        ? `/fs/archive?path=${encodeURIComponent(entry.path)}`
        : `/fs/download?path=${encodeURIComponent(entry.path)}`;
    try {
        const resp = await fetchStream(path, { signal: task.signal });
        const total = Number(resp.headers.get('content-length') || 0);
        const written = await pipe(resp, sink, total, task);
        await sink.close();
        toast(`已下载 ${name}（${fmtBytes(written)}）`, 'success');
    } catch (error) {
        await sink.abort();
        reportTransferError(error, `${archive ? '打包下载' : '下载'}失败`);
    } finally {
        task.close();
    }
}

/// 保存目标：优先系统「另存为」对话框并边下边写盘；不支持时退回内存缓冲。
/// 用户在对话框里取消时返回 null。
async function pickSink(name) {
    if (typeof window.showSaveFilePicker === 'function') {
        try {
            const handle = await window.showSaveFilePicker({ suggestedName: name });
            const writable = await handle.createWritable();
            return {
                write: (chunk) => writable.write(chunk),
                close: () => writable.close(),
                abort: () => writable.abort().catch(() => {}),
            };
        } catch (error) {
            if (error?.name === 'AbortError') return null;
        }
    }
    const chunks = [];
    return {
        write: async (chunk) => {
            chunks.push(chunk);
        },
        close: async () => saveBlob(new Blob(chunks), name),
        abort: async () => {},
    };
}

function saveBlob(blob, name) {
    const url = URL.createObjectURL(blob);
    const link = document.createElement('a');
    link.href = url;
    link.download = name;
    document.body.append(link);
    link.click();
    link.remove();
    setTimeout(() => URL.revokeObjectURL(url), 0);
}

/// 逐块读出响应并写进目标，顺带把进度推给传输条。
async function pipe(resp, sink, total, task) {
    if (!resp.body) {
        const blob = await resp.blob();
        await sink.write(blob);
        task.update(blob.size, total || blob.size);
        return blob.size;
    }
    const reader = resp.body.getReader();
    let written = 0;
    for (;;) {
        const { done, value } = await reader.read();
        if (done) break;
        await sink.write(value);
        written += value.length;
        task.update(written, total);
    }
    return written;
}

/// 开一行传输进度。取消只中止请求，服务端的会话与已收字节保留。
function beginTransfer(label) {
    const controller = new AbortController();
    const task = {
        signal: controller.signal,
        update(done, total) {
            const percent = total > 0 ? Math.min(100, Math.round((done / total) * 100)) : 0;
            $('transfer-fill').style.width = `${percent}%`;
            $('transfer-meta').textContent = total > 0
                ? `${percent}%（${fmtBytes(done)} / ${fmtBytes(total)}）`
                : fmtBytes(done);
        },
        close() {
            if (store.transfer !== task) return;
            store.transfer = null;
            $('files-transfer').hidden = true;
        },
        cancel() {
            controller.abort();
        },
    };
    $('files-transfer').hidden = false;
    $('transfer-label').textContent = label;
    $('transfer-meta').textContent = '准备中';
    $('transfer-fill').style.width = '0%';
    store.transfer = task;
    return task;
}

/// 取消传输条：由 index.js 绑在「取消」按钮上。
export function cancelTransfer() {
    store.transfer?.cancel();
}

/// 离开视图或切节点时清掉进度条。
export function resetTransfer() {
    store.transfer?.cancel();
    store.transfer = null;
    $('files-transfer').hidden = true;
    $('files-resume').hidden = true;
}

function reportTransferError(error, fallback) {
    if (error?.name === 'AbortError') {
        toast('已取消传输', 'info');
        return;
    }
    if (error?.message === 'Unauthorized') return;
    toast(error?.message || fallback, 'error');
}

/// 取消之后：这次上传还留着分片会话就提示可以接着传，否则只是放弃这一轮。
function paused(path) {
    if (readResume()?.path === path) {
        toast('已暂停上传，可重新选择同一个文件继续', 'info');
        showResume();
        return;
    }
    toast('已取消上传', 'info');
}

export async function upload(files) {
    if (!files.length) return;
    if (!store.writable) {
        toast('当前是只读模式，无法上传', 'info');
        return;
    }
    await uploadMany(files.map((file) => ({ dir: store.current, file })));
    await reload();
}

/// 串行上传一组文件，最后汇总一句提示。
async function uploadMany(items) {
    let uploaded = 0;
    for (const item of items) {
        if (await uploadOne(item.dir, item.file)) uploaded += 1;
    }
    if (uploaded) toast(`已上传 ${uploaded} 个文件`, 'success');
    return uploaded;
}

/// 上传单个文件：同名时确认覆盖，大文件自动转分片。返回是否成功。
async function uploadOne(dir, file) {
    const target = join(dir, file.name);
    try {
        await withTransfer(`上传 ${file.name}`, (task) => sendUpload(target, file, false, task));
        return true;
    } catch (error) {
        if (error?.name === 'AbortError') {
            paused(target);
            return false;
        }
        if (error?.message === 'Unauthorized') return false;
        if (!isExistsError(error)) {
            toast(error.message || `上传 ${file.name} 失败`, 'error');
            return false;
        }
    }

    const ok = await confirmAction({
        title: '覆盖同名文件',
        text: `「${target}」已经存在，确认用上传的内容覆盖它？`,
        okText: '覆盖',
        danger: true,
    });
    if (!ok) return false;
    try {
        await withTransfer(`上传 ${file.name}`, (task) => sendUpload(target, file, true, task));
        return true;
    } catch (error) {
        if (error?.name === 'AbortError') {
            paused(target);
        } else if (error?.message !== 'Unauthorized') toast(error.message || `覆盖 ${file.name} 失败`, 'error');
        return false;
    }
}

async function withTransfer(label, run) {
    const task = beginTransfer(label);
    try {
        return await run(task);
    } finally {
        task.close();
    }
}

async function sendUpload(target, file, overwrite, task) {
    if (file.size > CHUNK) return sendChunked(target, file, overwrite, task);
    const url = `/fs/upload?path=${encodeURIComponent(target)}&overwrite=${overwrite}`;
    task.update(0, file.size);
    return uploadXhr('POST', url, file, {
        signal: task.signal,
        onProgress: (loaded) => task.update(loaded, file.size),
    });
}

/// 分片上传：每片顺序追加，失败从服务端偏移重试，页面刷新后可按同一文件续传。
async function sendChunked(target, file, overwrite, task, session = null) {
    const started = session
        ? await checkSession(session.id, target, file.size)
        : await api('POST', `/fs/upload/session?path=${encodeURIComponent(target)}`, {
            path: target,
            size: file.size,
            overwrite,
        });
    const id = started.id;

    let offset = started.offset || 0;
    let attempts = 0;
    task.update(offset, file.size);
    saveResume({ id, node: state.node, path: target, name: file.name, size: file.size, offset });

    while (offset < file.size) {
        const end = Math.min(offset + CHUNK, file.size);
        try {
            const result = await uploadXhr(
                'PUT',
                `/fs/upload/session/${id}?offset=${offset}&path=${encodeURIComponent(target)}`,
                file.slice(offset, end),
                {
                    signal: task.signal,
                    onProgress: (loaded) => task.update(offset + loaded, file.size),
                },
            );
            offset = result?.offset ?? end;
            attempts = 0;
            saveResume({ id, node: state.node, path: target, name: file.name, size: file.size, offset });
        } catch (error) {
            if (error?.name === 'AbortError' || error?.message === 'Unauthorized') throw error;
            attempts += 1;
            if (attempts > RETRY) throw error;
            // 断线后以服务端为准：上一片可能已经落盘，半片也已被截断。
            offset = await sessionOffset(id, target);
            task.update(offset, file.size);
        }
    }

    const done = await api('POST', `/fs/upload/session/${id}/finish?path=${encodeURIComponent(target)}`);
    clearResume();
    return done;
}

async function sessionOffset(id, target) {
    const view = await api('GET', `/fs/upload/session/${id}?path=${encodeURIComponent(target)}`);
    return view.offset || 0;
}

async function checkSession(id, target, size) {
    const view = await api('GET', `/fs/upload/session/${id}?path=${encodeURIComponent(target)}`);
    if (view.size !== size || view.path !== target) {
        clearResume();
        throw new Error('远端会话与所选文件不一致，请重新上传');
    }
    return view;
}

/// 未完成的上传只记在会话存储里：浏览器不保留文件句柄，续传要用户重新选中。
function saveResume(info) {
    try {
        sessionStorage.setItem(RESUME_KEY, JSON.stringify(info));
    } catch {
        // 隐私模式下写不进去，不影响本次上传。
    }
}

function readResume() {
    try {
        return JSON.parse(sessionStorage.getItem(RESUME_KEY) || 'null');
    } catch {
        return null;
    }
}

function clearResume() {
    try {
        sessionStorage.removeItem(RESUME_KEY);
    } catch {
        // 同上。
    }
    $('files-resume').hidden = true;
}

/// 有未完成上传且属于当前节点时，在视图顶部给一条续传提示。
export function showResume() {
    const saved = readResume();
    if (!saved || saved.node !== state.node) {
        $('files-resume').hidden = true;
        return;
    }
    $('files-resume').hidden = false;
    $('resume-label').textContent = `未完成的上传：${saved.name}（${fmtBytes(saved.offset || 0)} / ${fmtBytes(saved.size)}）→ ${saved.path}`;
}

export async function resumeUpload(file) {
    const saved = readResume();
    if (!saved || !file) return;
    if (file.size !== saved.size) {
        toast('所选文件与未完成上传的大小不一致，请选同一个文件', 'error');
        return;
    }
    try {
        await withTransfer(`续传 ${file.name}`, (task) => sendChunked(saved.path, file, false, task, saved));
        toast(`已续传 ${file.name}`, 'success');
        clearResume();
        await reload();
    } catch (error) {
        if (error?.name === 'AbortError') paused(saved.path);
        else if (error?.message !== 'Unauthorized') toast(error.message || '续传失败', 'error');
    }
}

export async function abortResume() {
    const saved = readResume();
    if (saved) {
        await api('DELETE', `/fs/upload/session/${saved.id}?path=${encodeURIComponent(saved.path)}`).catch(() => {});
    }
    clearResume();
    toast('已放弃这次上传', 'info');
}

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
            if (error.message !== 'Unauthorized') toast(error.message || '创建目录失败', 'error');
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
        if (error?.message !== 'Unauthorized') toast(error.message || '上传失败', 'error');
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

/// 上传冲突由服务端按 400 返回，消息里带「已存在」。
export function isExistsError(error) {
    return String(error?.message || '').includes('已存在');
}
