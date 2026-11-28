// 上传：单个文件、一组文件与同名覆盖都在这里，超过分片阈值的走续传通道。

import { uploadXhr } from '../../../core/api.js';
import { confirmAction } from '../../../ui/dialog.js';
import { isUnauthorized, reportError } from '../../../ui/report.js';
import { toast } from '../../../ui/toast.js';

import { CHUNK, store } from '../store.js';
import { join } from '../paths.js';
import { reload } from '../browse.js';
import { withTransfer } from './progress.js';
import { paused, sendChunked } from './resume.js';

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
export async function uploadMany(items) {
    let uploaded = 0;
    for (const item of items) {
        if (await uploadOne(item.dir, item.file)) uploaded += 1;
    }
    if (uploaded) toast(`已上传 ${uploaded} 个文件`, 'success');
    return uploaded;
}

/// 上传单个文件：同名时确认覆盖，大文件自动转分片。返回是否成功。
export async function uploadOne(dir, file) {
    const target = join(dir, file.name);
    try {
        await withTransfer(`上传 ${file.name}`, (task) => sendUpload(target, file, false, task));
        return true;
    } catch (error) {
        if (error?.name === 'AbortError') {
            paused(target);
            return false;
        }
        if (isUnauthorized(error)) return false;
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
        } else {
            reportError(error, `覆盖 ${file.name} 失败`);
        }
        return false;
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

/// 上传冲突由服务端按 400 返回，消息里带「已存在」。
export function isExistsError(error) {
    return String(error?.message || '').includes('已存在');
}
