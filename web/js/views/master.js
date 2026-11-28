// 主从视图骨架：左列实例、右侧详情，Web 服务与数据库两个视图共用。
// 这里只放两边完全一致的部分：加载、选中、列表卡片、模式行与报告容器。
// 详情区仍由各自视图渲染——两边的详情结构差异大于共性，凑成一套配置只会更难读。

import { $, busy, clear, el, show } from '../ui/dom.js';
import { api } from '../core/api.js';
import { isUnauthorized } from '../ui/report.js';
import { toast } from '../ui/toast.js';

/// 列表项的四段内容：状态点、徽章、参数行、副标题与问题行。
function emptyDescription(item) {
    return {
        state: 'stopped',
        badge: '',
        tone: 'badge-idle',
        meta: '',
        sub: '',
        problem: item.problem || item.config_error || null,
    };
}

/**
 * 建一套主从视图的共享状态与渲染。
 *
 * @param {object} options
 * @param {string} options.url 列表与详情的基础路径，如 `/webstack`
 * @param {object} options.ids 本视图的 DOM id：mode / refresh / list / listEmpty / report / reportTitle / reportMeta
 * @param {object} options.texts 模式行的四段文案，都是 (count) => string 或纯字符串
 * @param {(item: object) => object} [options.describe] 列表项描述，装配时也可由 configure 补上
 */
export function createMaster(options) {
    const { url, ids, texts } = options;
    const state = {
        instances: [],
        writable: false,
        loaded: false,
        selected: null,
        detail: null,
    };

    let describe = options.describe || emptyDescription;
    let renderDetail = () => {};
    let onPicked = () => {};
    let onReset = () => {};

    /// 装配钩子：详情渲染与切换实例时的清理由各视图提供。
    function configure(hooks) {
        describe = hooks.describe || describe;
        renderDetail = hooks.renderDetail || renderDetail;
        onPicked = hooks.onPicked || onPicked;
        onReset = hooks.onReset || onReset;
    }

    /// 第一次进入视图时读一次列表；之后由刷新按钮与节点切换驱动。
    function activate() {
        if (!state.loaded) load(false);
    }

    async function load(announce) {
        const button = $(ids.refresh);
        if (announce) busy(button, true);
        try {
            const data = await api('GET', url);
            state.instances = data?.instances || [];
            state.writable = Boolean(data?.write);
            state.loaded = true;
            renderMode(data?.problems || []);
            renderList();
            const keep = state.instances.some((item) => item.name === state.selected);
            if (!keep) {
                state.selected = state.instances.length ? state.instances[0].name : null;
                state.detail = null;
            }
            if (state.selected) await loadDetail(state.selected);
            else renderDetail();
        } catch (error) {
            if (isUnauthorized(error)) return;
            state.loaded = false;
            state.instances = [];
            state.selected = null;
            state.detail = null;
            $(ids.mode).textContent = `读不到实例列表：${error.message}`;
            renderList();
            renderDetail();
        } finally {
            if (announce) busy(button, false);
        }
    }

    /// 顶部一行：配置项问题优先，其次空列表，最后按写开关区分能力。
    function renderMode(problems) {
        const mode = $(ids.mode);
        if (problems.length) {
            mode.textContent = texts.problems(state.instances.length, problems);
        } else if (!state.instances.length) {
            mode.textContent = texts.empty;
        } else if (state.writable) {
            mode.textContent = texts.ready(state.instances.length);
        } else {
            mode.textContent = texts.readOnly(state.instances.length);
        }
        show($(ids.listEmpty), !state.instances.length);
    }

    function renderList() {
        const list = $(ids.list);
        clear(list);
        for (const item of state.instances) {
            const view = describe(item);
            list.append(el('button', {
                type: 'button',
                class: 'master-item',
                'aria-pressed': String(item.name === state.selected),
                onclick: () => pick(item.name),
            }, [
                el('span', { class: 'master-item-top' }, [
                    el('span', { class: 'dot', dataset: { state: view.state } }),
                    el('span', { class: 'master-item-name', text: item.name }),
                    el('span', { class: `badge ${view.tone}`, text: view.badge }),
                ]),
                el('span', { class: 'master-item-meta mono', text: view.meta }),
                el('span', { class: 'master-item-sub', text: view.sub }),
                view.problem ? el('span', { class: 'master-item-bad', text: view.problem }) : null,
            ]));
        }
    }

    async function pick(name) {
        if (name === state.selected) return;
        state.selected = name;
        state.detail = null;
        onPicked(name);
        renderList();
        renderDetail();
        await loadDetail(name);
    }

    /// 读详情；期间切走了实例就不再覆盖当前视图。
    async function loadDetail(name) {
        try {
            const data = await api('GET', `${url}/${encodeURIComponent(name)}`);
            if (data?.name !== state.selected) return;
            state.detail = data;
            renderList();
            renderDetail();
        } catch (error) {
            if (isUnauthorized(error)) return;
            toast(`读不到「${name}」的详情：${error.message}`, 'error');
        }
    }

    /// 换节点后回到未加载状态，视图自己的面板与缓存由 onReset 清掉。
    function reset() {
        state.loaded = false;
        state.instances = [];
        state.selected = null;
        state.detail = null;
        onReset();
        renderList();
        renderDetail();
    }

    function openReport(title, meta = '') {
        $(ids.reportTitle).textContent = title;
        $(ids.reportMeta).textContent = meta;
        show($(ids.report), true);
    }

    return {
        state,
        configure,
        activate,
        load,
        reset,
        pick,
        loadDetail,
        renderList,
        renderDetail: () => renderDetail(),
        openReport,
    };
}
