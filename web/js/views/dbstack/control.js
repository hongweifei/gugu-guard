// 启停与重载：把动作转给进程管理，并维护按钮的可用性与说明。
// 实例用 process 关联受管进程，本视图不实现进程生命周期。

import { $, busy } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { reportError, isUnauthorized } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { master } from './store.js';

/// 启停按钮不可用的原因：没有关联进程时说明该去哪里登记。
function controlHint(detail) {
    if (!detail) return '';
    if (detail.problem) return `配置项有问题，先修正：${detail.problem}`;
    return '实例没有登记 process：启停交给进程管理，在 daemon.dbstack.instances 里写 process = "<进程名>"';
}

/// 三个控制按钮的可用性：没有关联进程就没有可操作的对象，运行状态决定启动还是停止。
export function renderControls() {
    const { detail } = master.state;
    const has = Boolean(detail);
    const controlled = has && Boolean(detail.process) && !detail.problem;
    const reason = controlled ? '' : controlHint(detail);
    for (const [id, disabled] of [
        ['db-start', !controlled || detail?.running],
        ['db-stop', !controlled || !detail?.running],
        ['db-restart', !controlled],
    ]) {
        const button = $(id);
        button.disabled = has ? disabled : true;
        button.title = reason;
    }
}

/// 重载按钮跟在配置面板里：只要求实例登记了 process，与写开关无关。
/// 重载的实现就是重启受管进程，而启停本身不需要写开关；用写开关挡它只会与启停按钮自相矛盾。
export function renderReloadState() {
    const button = $('db-config-reload');
    const process = Boolean(master.state.detail?.process);
    button.disabled = !process;
    button.title = process ? '重启受管进程：新的监听地址、端口与数据目录随本次重启生效' : '实例没有登记 process，重载无从执行';
}

/// 四种动作共用一条路径：服务端把它转给进程管理，这里只负责提示与刷新。
export async function control(action, label) {
    const { selected } = master.state;
    if (!selected) return;
    const name = selected;
    const button = $(`db-${action === 'reload' ? 'config-reload' : action}`);
    if (button.disabled) return;
    busy(button, true);
    let done = false;
    try {
        const body = await api('POST', `/dbstack/${encodeURIComponent(name)}/${action}`);
        toast(body?.message || `${label}完成`, 'success');
        done = true;
    } catch (error) {
        if (isUnauthorized(error)) return;
        reportError(error, '操作失败');
    } finally {
        // 先解除忙碌再做业务渲染，否则 busy 的复位会把禁用态一起打开。
        busy(button, false);
    }
    if (action === 'reload') renderReloadState();
    if (!done) return;
    // 进程起落需要一点时间，稍等再读详情，看到的才是新状态。
    await new Promise((resolve) => setTimeout(resolve, 800));
    if (name === master.state.selected) await master.loadDetail(name);
}
