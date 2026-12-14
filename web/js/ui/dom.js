// DOM 小工具：查询、创建、清空、事件绑定。不引入框架，只用原生 API。

export function $(id) {
    return document.getElementById(id);
}

export function el(tag, props = {}, children = []) {
    const node = document.createElement(tag);
    for (const [key, value] of Object.entries(props)) {
        if (value == null || value === false) continue;
        if (key === 'class') node.className = value;
        else if (key === 'text') node.textContent = value;
        else if (key === 'html') node.innerHTML = value;
        else if (key === 'dataset') Object.assign(node.dataset, value);
        else if (key.startsWith('on') && typeof value === 'function') {
            node.addEventListener(key.slice(2), value);
        } else node.setAttribute(key, value);
    }
    for (const child of Array.isArray(children) ? children : [children]) {
        if (child != null) node.append(child);
    }
    return node;
}

export function clear(node) {
    if (node) node.replaceChildren();
}

export function show(node, visible = true) {
    if (node) node.hidden = !visible;
}

export function toggleClass(node, name, on) {
    if (node) node.classList.toggle(name, !!on);
}

/// 按钮进入「执行中」：禁用并显示转圈，避免重复提交。
/// 禁用会立即让按钮失焦，结束时把焦点还回去，键盘用户不会掉到页面开头。
const busyFocus = new WeakSet();

export function busy(button, on = true) {
    if (!button) return;
    if (on && document.activeElement === button) busyFocus.add(button);
    button.classList.toggle('loading', on);
    button.disabled = on;
    if (!on && busyFocus.delete(button) && document.contains(button)
        && button.getClientRects().length > 0
        && getComputedStyle(button).visibility !== 'hidden') {
        button.focus({ preventScroll: true });
    }
}

/// 浮层刚加上 .open 时 visibility 还没落到 visible，同步 focus 会被浏览器忽略；
/// 等一帧再聚焦，视觉上仍是打开即落点。
export function focusSoon(node, { select = false } = {}) {
    if (!node) return;
    requestAnimationFrame(() => {
        if (!node.isConnected) return;
        node.focus({ preventScroll: true });
        if (select && typeof node.select === 'function') node.select();
    });
}

export function debounce(fn, wait) {
    let timer = null;
    return (...args) => {
        clearTimeout(timer);
        timer = setTimeout(() => fn(...args), wait);
    };
}
