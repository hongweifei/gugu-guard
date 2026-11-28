// 下载：单个文件与目录打包共用一条流，边下边写盘。

import { fetchStream } from '../../../core/api.js';
import { fmtBytes } from '../../../core/format.js';
import { toast } from '../../../ui/toast.js';

import { beginTransfer, reportTransferError } from './progress.js';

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
