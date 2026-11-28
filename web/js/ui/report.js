// 错误出口：401 已由登录层接管，其余按后端原文提示。
// 视图与面板的 catch 分支只调用这里，不再自行比较错误文本。

import { toast } from './toast.js';

export function isUnauthorized(error) {
    return error?.status === 401;
}

/// `fallback` 用于后端没有给出正文的情况（例如网络中断）。
export function reportError(error, fallback = '操作失败') {
    if (isUnauthorized(error)) return;
    toast(error?.message || fallback, 'error');
}
