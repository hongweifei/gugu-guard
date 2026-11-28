// 文件视图入口：装配事件、维护视图生命周期、驱动一次目录加载。
//
// 具体职责分散在同目录的模块里：路径与按钮在 paths.js，浏览与预览在 browse.js，
// 上传下载在 transfer/，条目操作在 ops.js，共享状态在 store.js。

import { $ } from '../../ui/dom.js';

import { hooks, rowActions, store } from './store.js';
import * as browse from './browse.js';
import * as ops from './ops.js';
import * as transfer from './transfer/index.js';

/// 绑定全部交互。行内动作在这里装配，浏览层因此不必 import 传输层与操作层。
export function initFiles() {
    $('files-up').addEventListener('click', browse.goUp);
    $('files-refresh').addEventListener('click', browse.reload);
    $('files-upload').addEventListener('click', () => $('files-input').click());
    $('files-upload-dir').addEventListener('click', () => $('files-dir-input').click());
    $('files-mkdir').addEventListener('click', () => ops.createEntry('dir'));
    $('files-touch').addEventListener('click', () => ops.createEntry('file'));
    $('files-root').addEventListener('change', (event) => browse.open(event.target.value));

    $('files-input').addEventListener('change', (event) => {
        const picked = Array.from(event.target.files || []);
        const resume = event.target.dataset.resume === '1';
        event.target.value = '';
        delete event.target.dataset.resume;
        if (resume) {
            transfer.resumeUpload(picked[0]);
            return;
        }
        transfer.upload(picked);
    });
    $('files-dir-input').addEventListener('change', (event) => {
        const picked = Array.from(event.target.files || []);
        event.target.value = '';
        transfer.uploadDirectory(picked);
    });
    $('resume-go').addEventListener('click', () => {
        // 浏览器不保留文件句柄，续传前要重新选中同一个文件。
        $('files-input').dataset.resume = '1';
        $('files-input').click();
    });
    $('resume-drop').addEventListener('click', transfer.abortResume);
    $('transfer-cancel').addEventListener('click', transfer.cancelTransfer);

    $('files-paste').addEventListener('click', ops.pasteClipboard);
    $('clip-cancel').addEventListener('click', () => ops.setClipboard(null));

    $('ftable-body').addEventListener('click', browse.onRowClick);
    $('files-editor').addEventListener('input', browse.markDirty);
    $('files-save').addEventListener('click', browse.save);
    $('files-download').addEventListener('click', () => {
        if (store.selected) transfer.download(store.selected);
    });

    store.clipboard = ops.readClipboard();
    hooks.afterModeChange = ops.renderClipboard;
    rowActions.open = (entry) => (entry.is_dir ? browse.open(entry.path) : browse.openFile(entry));
    rowActions.download = (entry) => transfer.download(entry);
    rowActions.extract = (entry, button) => ops.extractEntry(entry, button);
    rowActions.cut = ops.cutEntry;
    rowActions.rename = ops.renameEntry;
    rowActions.copy = ops.copyEntry;
    rowActions.remove = ops.removeEntry;

    transfer.initDrop();
}

/// 切换到文件视图：首次进入读根目录清单，之后每次进入刷新当前目录。
export function filesActivate() {
    if (!store.loaded) {
        store.loaded = true;
        browse.loadRoots().then(() => {
            browse.reload();
            transfer.showResume();
        });
        return;
    }
    browse.reload();
    transfer.showResume();
}

/// 离开文件视图：作废在途请求，避免回来时被旧响应覆盖。
export function filesDeactivate() {
    store.seq += 1;
}

/// 切换节点：每台机器的白名单与路径都不同，回到默认根目录重新开始。
export function filesReset() {
    store.seq += 1;
    transfer.resetTransfer();
    store.current = '';
    store.upTarget = null;
    store.entries = [];
    store.roots = [];
    store.loaded = false;
    browse.clearPreview();
    // 剪贴板跨节点保留：剪切后切到另一台节点粘贴正是跨节点搬运的入口。
    ops.renderClipboard();
}
