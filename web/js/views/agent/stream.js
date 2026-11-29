// 会话事件流：一条 WebSocket，先收到一份快照，随后是增量事件。
// 断线不自动重连之外的重试策略：会话还在就按重连按钮重来，避免反复打扰。

import { API_BASE } from '../../core/api.js';
import { state } from '../../core/state.js';

/// 打开一条事件流；返回关闭函数。
export function openStream(id, handlers) {
    const proto = location.protocol === 'https:' ? 'wss:' : 'ws:';
    const token = state.apiKey ? `?token=${encodeURIComponent(state.apiKey)}` : '';
    const path = `${API_BASE}/agent/sessions/${encodeURIComponent(id)}/events${token}`;
    const socket = new WebSocket(`${proto}//${location.host}${path}`);

    socket.onmessage = (event) => {
        let frame;
        try {
            frame = JSON.parse(event.data);
        } catch {
            return;
        }
        if (frame.type === 'snapshot') {
            handlers.onSnapshot?.(frame.meta);
        } else if (frame.type === 'lagged') {
            handlers.onLagged?.(frame.skipped || 0);
        } else if (frame.type) {
            handlers.onEvent?.(frame);
        }
    };
    socket.onerror = () => handlers.onClose?.('连接失败');
    socket.onclose = () => handlers.onClose?.('连接已断开');

    return () => {
        socket.onmessage = null;
        socket.onerror = null;
        socket.onclose = null;
        try {
            socket.close();
        } catch {
            // 已经关闭。
        }
    };
}
