// 传输条：一行进度、取消入口与统一的失败提示，下载、上传与续传共用。
//
// 进度只用这一行展示；取消只中止请求，分片会话与已收字节留在服务端，
// 重新选中同一个文件即可接着传。

import { $ } from '../../../ui/dom.js';
import { fmtBytes } from '../../../core/format.js';
import { isUnauthorized } from '../../../ui/report.js';
import { toast } from '../../../ui/toast.js';
import { store } from '../store.js';

/// 开一行传输进度，返回的 task 负责推进度、收尾与取消。
export function beginTransfer(label) {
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

/// 一次上传的开与关：无论成败都把传输条收掉。
export async function withTransfer(label, run) {
    const task = beginTransfer(label);
    try {
        return await run(task);
    } finally {
        task.close();
    }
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

/// 传输失败的统一出口：取消与登录失效各有自己的表现，其余落到提示条。
export function reportTransferError(error, fallback) {
    if (error?.name === 'AbortError') {
        toast('已取消传输', 'info');
        return;
    }
    if (isUnauthorized(error)) return;
    toast(error?.message || fallback, 'error');
}
