// 分片续传：会话建立在服务端，未完成的上传只记在会话存储里。
//
// 浏览器不保留文件句柄，续传仍要用户重新选中同一个文件。

import { api, uploadXhr } from '../../../core/api.js';
import { fmtBytes } from '../../../core/format.js';
import { state } from '../../../core/state.js';
import { $ } from '../../../ui/dom.js';
import { isUnauthorized, reportError } from '../../../ui/report.js';
import { toast } from '../../../ui/toast.js';

import { CHUNK, RESUME_KEY, RETRY } from '../store.js';
import { reload } from '../browse.js';
import { withTransfer } from './progress.js';

/// 分片上传：每片顺序追加，失败从服务端偏移重试，页面刷新后可按同一文件续传。
export async function sendChunked(target, file, overwrite, task, session = null) {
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
            if (error?.name === 'AbortError' || isUnauthorized(error)) throw error;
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

/// 未完成的记录带节点：切到别的节点不该看到本机的续传提示。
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
    clearResumeTip();
}

function clearResumeTip() {
    $('files-resume').hidden = true;
}

/// 有未完成上传且属于当前节点时，在视图顶部给一条续传提示。
export function showResume() {
    const saved = readResume();
    if (!saved || saved.node !== state.node) {
        clearResumeTip();
        return;
    }
    $('files-resume').hidden = false;
    $('resume-label').textContent =
        `未完成的上传：${saved.name}（${fmtBytes(saved.offset || 0)} / ${fmtBytes(saved.size)}）→ ${saved.path}`;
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
        else reportError(error, '续传失败');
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

/// 取消之后：这次上传还留着分片会话就提示可以接着传，否则只是放弃这一轮。
export function paused(path) {
    if (readResume()?.path === path) {
        toast('已暂停上传，可重新选择同一个文件继续', 'info');
        showResume();
        return;
    }
    toast('已取消上传', 'info');
}
