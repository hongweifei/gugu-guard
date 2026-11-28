// HTTP 传输：统一拼节点前缀、带认证头、把 401 交给登录流程。
// 业务模块只调用 `api` / `hubApi`，不自行拼 URL。
// 失败一律抛 `ApiError`，状态码与正文随错误对象传递，调用方按 `status` 分类。

import { state } from './state.js';

export const API_BASE = '/api/v1';

/// 接口错误：`message` 是给用户看的原文，`status` 是 HTTP 状态码。
class ApiError extends Error {
    constructor(message, { status = 0, code = '' } = {}) {
        super(message);
        this.name = 'ApiError';
        this.status = status;
        this.code = code;
    }
}

/// 把节点标识编成 URL 路径段：保留字母数字与 `-` `_`，其余字节逐个转义。
/// 点段由 `safeNodeId` 在进路径之前挡掉（`%2E%2E` 仍会被 URL 解析折叠）。
function nodeSegment(id) {
    return Array.from(new TextEncoder().encode(id)).map((b) => {
        const ch = String.fromCharCode(b);
        return /[A-Za-z0-9_-]/.test(ch) ? ch : `%${b.toString(16).toUpperCase().padStart(2, '0')}`;
    }).join('');
}

/// 本机不加前缀，从节点走中心节点的代理路径。
export function apiPath(path) {
    return state.node === 'local' ? path : `/nodes/${nodeSegment(state.node)}${path}`;
}

let unauthorizedHandler = () => {};

export function onUnauthorized(fn) {
    unauthorizedHandler = fn;
}

export async function request(method, path, body) {
    const opts = { method };
    if (body !== undefined) {
        opts.headers = { 'Content-Type': 'application/json' };
        opts.body = JSON.stringify(body);
    }
    if (state.apiKey) {
        opts.headers = { ...(opts.headers || {}), Authorization: `Bearer ${state.apiKey}` };
    }

    const resp = await fetch(`${API_BASE}${path}`, opts);
    if (resp.status === 401) {
        unauthorizedHandler();
        throw new ApiError('Unauthorized', { status: 401, code: 'unauthorized' });
    }

    const text = await resp.text();
    let data = null;
    if (text) {
        try {
            data = JSON.parse(text);
        } catch {
            data = { error: text };
        }
    }
    if (!resp.ok) {
        throw new ApiError(data?.error || `请求失败（HTTP ${resp.status}）`, {
            status: resp.status,
            code: data?.code,
        });
    }
    return data;
}

/// 业务接口：自动跟随当前节点。
export function api(method, path, body) {
    return request(method, apiPath(path), body);
}

/// 把非 JSON 响应的正文读成一条带状态码的错误，供下载与流式接口抛出。
async function rawError(resp) {
    const text = await resp.text().catch(() => '');
    try {
        const data = JSON.parse(text);
        return new ApiError(data?.error || `请求失败（HTTP ${resp.status}）`, {
            status: resp.status,
            code: data?.code,
        });
    } catch {
        return new ApiError(text || `请求失败（HTTP ${resp.status}）`, { status: resp.status });
    }
}

/// 上传：`fetch` 拿不到上传进度，这里用 XMLHttpRequest；认证与节点前缀口径与 `api` 一致。
export function uploadXhr(method, path, blob, { onProgress, signal } = {}) {
    return new Promise((resolve, reject) => {
        const xhr = new XMLHttpRequest();
        xhr.open(method, `${API_BASE}${apiPath(path)}`);
        if (state.apiKey) xhr.setRequestHeader('Authorization', `Bearer ${state.apiKey}`);
        xhr.upload.onprogress = (event) => {
            if (event.lengthComputable) onProgress?.(event.loaded, event.total);
        };
        xhr.onload = () => {
            let data = null;
            try {
                data = JSON.parse(xhr.responseText);
            } catch {
                data = null;
            }
            if (xhr.status >= 200 && xhr.status < 300) {
                resolve(data);
                return;
            }
            if (xhr.status === 401) {
                unauthorizedHandler();
                reject(new ApiError('Unauthorized', { status: 401, code: 'unauthorized' }));
                return;
            }
            reject(new ApiError(data?.error || `请求失败（HTTP ${xhr.status}）`, { status: xhr.status }));
        };
        xhr.onerror = () => reject(new ApiError('传输中断'));
        xhr.onabort = () => reject(Object.assign(new ApiError('已取消'), { name: 'AbortError' }));
        if (signal) {
            if (signal.aborted) {
                xhr.abort();
                return;
            }
            signal.addEventListener('abort', () => xhr.abort(), { once: true });
        }
        xhr.send(blob);
    });
}

/// 下载：返回原始响应，正文由调用方逐块读取，边读边算进度。
export async function fetchStream(path, { signal } = {}) {
    const headers = {};
    if (state.apiKey) headers.Authorization = `Bearer ${state.apiKey}`;
    const resp = await fetch(`${API_BASE}${apiPath(path)}`, { headers, signal });
    if (resp.status === 401) {
        unauthorizedHandler();
        throw new ApiError('Unauthorized', { status: 401, code: 'unauthorized' });
    }
    if (!resp.ok) throw await rawError(resp);
    return resp;
}

/// 只发给中心节点自身的接口（节点表），不跟随所选节点。
export function hubApi(method, path, body) {
    return request(method, path, body);
}
