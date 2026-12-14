// 浮层栈：记录当前打开的层，Esc 只关最上面那一层，
// Tab 在最上层内循环，关闭后把焦点还给触发它的元素。

const stack = [];
const FOCUSABLE = [
    'a[href]',
    'button:not([disabled])',
    'input:not([disabled]):not([type="hidden"])',
    'select:not([disabled])',
    'textarea:not([disabled])',
    '[tabindex]:not([tabindex="-1"])',
].join(',');

/// 记录加锁前的内联样式，避免关层时把页面原有样式一并清掉。
let scrollLock = null;

function isVisible(node) {
    return node.getClientRects().length > 0 && !node.closest('[hidden]');
}

function focusables(container) {
    return [...container.querySelectorAll(FOCUSABLE)].filter(isVisible);
}

/// 浮层打开时锁住 body 滚动，按滚动条宽度补内边距，避免页面横向跳一下。
function syncScrollLock() {
    const body = document.body;
    if (stack.length && !scrollLock) {
        const gap = window.innerWidth - document.documentElement.clientWidth;
        scrollLock = { overflow: body.style.overflow, paddingRight: body.style.paddingRight };
        body.style.overflow = 'hidden';
        if (gap > 0) body.style.paddingRight = `${gap}px`;
    } else if (!stack.length && scrollLock) {
        body.style.overflow = scrollLock.overflow;
        body.style.paddingRight = scrollLock.paddingRight;
        scrollLock = null;
    }
}

/// 打开一层：`close` 负责该层自己的关闭动作（含出栈），`container` 是该层根节点，
/// 用于 Tab 焦点循环。同一层重复打开时只更新回调，不重复入栈。
export function pushOverlay(id, close, container = null) {
    const existing = stack.find((item) => item.id === id);
    if (existing) {
        existing.close = close;
        if (container) existing.container = container;
        return;
    }
    stack.push({
        id,
        close,
        container,
        returnFocus: document.activeElement instanceof HTMLElement ? document.activeElement : null,
    });
    syncScrollLock();
}

/// 关闭层后回焦。触发元素可能已被移除（例如行内菜单里的删除按钮），
/// 这时保留当前焦点，不要把它丢到 body。
export function popOverlay(id) {
    const index = stack.findIndex((item) => item.id === id);
    if (index === -1) return;
    const [layer] = stack.splice(index, 1);
    syncScrollLock();
    if (layer.returnFocus && document.contains(layer.returnFocus) && layer.returnFocus !== document.body) {
        layer.returnFocus.focus({ preventScroll: true });
    }
}

export function isOpen(id) {
    return stack.some((item) => item.id === id);
}

document.addEventListener('keydown', (event) => {
    const top = stack[stack.length - 1];
    if (!top) return;

    if (event.key === 'Tab' && top.container) {
        const nodes = focusables(top.container);
        const active = document.activeElement;
        if (!nodes.length) {
            event.preventDefault();
            top.container.setAttribute('tabindex', '-1');
            top.container.focus({ preventScroll: true });
            return;
        }
        if (active === top.container) {
            event.preventDefault();
            (event.shiftKey ? nodes[nodes.length - 1] : nodes[0]).focus();
            return;
        }
        const within = top.container.contains(active);
        if (event.shiftKey && (!within || active === nodes[0])) {
            event.preventDefault();
            nodes[nodes.length - 1].focus();
        } else if (!event.shiftKey && (!within || active === nodes[nodes.length - 1])) {
            event.preventDefault();
            nodes[0].focus();
        }
        return;
    }

    if (event.key !== 'Escape') return;
    event.preventDefault();
    event.stopPropagation();
    top.close();
});
