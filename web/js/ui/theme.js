// 主题：跟随系统 / 浅色 / 深色三档。
// 首帧由 index.html 的内联脚本先落 data-theme，这里负责持久化、切换控件，
// 以及系统深浅色变化时的实时跟随。xterm 等需要算色的模块通过 subscribeTheme 订阅。

import { $, el } from './dom.js';
import { icon } from './icons.js';

const STORAGE_KEY = 'gugu_theme';
const MODES = [
    { id: 'system', label: '跟随系统', icon: 'monitor', hint: '随系统深浅色切换' },
    { id: 'light', label: '浅色', icon: 'sun', hint: '始终使用浅色' },
    { id: 'dark', label: '深色', icon: 'moon', hint: '始终使用深色' },
];
const media = window.matchMedia('(prefers-color-scheme: dark)');
const listeners = new Set();

let mode = readMode();

function readMode() {
    try {
        const saved = localStorage.getItem(STORAGE_KEY);
        return MODES.some((item) => item.id === saved) ? saved : 'system';
    } catch {
        return 'system';
    }
}

function metaOf(id) {
    return MODES.find((item) => item.id === id) || MODES[0];
}

/// 当前实际生效的配色，`system` 时看系统偏好。
function resolvedTheme() {
    return mode === 'system' ? (media.matches ? 'dark' : 'light') : mode;
}

function paint() {
    const current = metaOf(mode);
    const theme = resolvedTheme();
    const root = document.documentElement;
    root.dataset.theme = theme;
    root.style.colorScheme = theme;

    const button = $('theme-button');
    if (!button) return;
    $('theme-icon').innerHTML = icon(current.icon, 16);
    $('theme-label').textContent = current.label;
    button.title = `主题：${current.label}`;
    button.setAttribute('aria-label', `主题：${current.label}，点击选择`);
    for (const option of document.querySelectorAll('[data-theme-mode]')) {
        option.setAttribute('aria-checked', String(option.dataset.themeMode === mode));
    }
    for (const fn of listeners) fn(theme);
}

function setMode(next) {
    if (!MODES.some((item) => item.id === next) || next === mode) return;
    mode = next;
    try {
        localStorage.setItem(STORAGE_KEY, mode);
    } catch {
        // 隐私模式写不了存储；本次选择仍然生效。
    }
    paint();
}

function buildMenu() {
    const menu = $('theme-menu');
    if (!menu) return;
    menu.replaceChildren(...MODES.map((item) => el('button', {
        type: 'button',
        class: 'theme-option',
        role: 'menuitemradio',
        'data-theme-mode': item.id,
        'aria-checked': 'false',
        onclick: () => {
            setMode(item.id);
            closeMenu(true);
        },
    }, [
        el('span', { class: 'theme-option-icon', html: icon(item.icon, 16) }),
        el('span', { class: 'theme-option-text' }, [
            el('span', { class: 'theme-option-name', text: item.label }),
            el('span', { class: 'theme-option-hint', text: item.hint }),
        ]),
    ])));
}

function openMenu() {
    const menu = $('theme-menu');
    if (!menu || !menu.hidden) return;
    menu.hidden = false;
    $('theme-button').setAttribute('aria-expanded', 'true');
    const checked = menu.querySelector('[aria-checked="true"]') || menu.querySelector('[data-theme-mode]');
    checked?.focus();
}

function closeMenu(returnFocus = false) {
    const menu = $('theme-menu');
    if (!menu || menu.hidden) return;
    menu.hidden = true;
    $('theme-button').setAttribute('aria-expanded', 'false');
    if (returnFocus) $('theme-button').focus();
}

function bindMenu() {
    const button = $('theme-button');
    const menu = $('theme-menu');
    if (!button || !menu) return;

    button.addEventListener('click', () => {
        if (menu.hidden) openMenu();
        else closeMenu(true);
    });
    button.addEventListener('keydown', (event) => {
        if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
        event.preventDefault();
        openMenu();
    });

    menu.addEventListener('keydown', (event) => {
        const items = [...menu.querySelectorAll('[data-theme-mode]')];
        const index = items.indexOf(document.activeElement);
        if (event.key === 'Escape') {
            event.preventDefault();
            closeMenu(true);
        } else if (event.key === 'ArrowDown' || event.key === 'ArrowUp') {
            event.preventDefault();
            const step = event.key === 'ArrowDown' ? 1 : -1;
            items[(index + step + items.length) % items.length]?.focus();
        } else if (event.key === 'Home' || event.key === 'End') {
            event.preventDefault();
            items[event.key === 'Home' ? 0 : items.length - 1]?.focus();
        } else if (event.key === 'Tab') {
            closeMenu(false);
        }
    });

    document.addEventListener('pointerdown', (event) => {
        if (!event.target.closest('.theme-switch')) closeMenu(false);
    });
}

/// 系统配色变化时只有「跟随系统」需要重画；固定档位不受影响。
function watchSystem() {
    const onChange = () => {
        if (mode === 'system') paint();
    };
    if (media.addEventListener) media.addEventListener('change', onChange);
    else media.addListener(onChange);
}

export function initTheme() {
    buildMenu();
    bindMenu();
    watchSystem();
    paint();
}

/// 订阅实际生效的配色（light / dark），主题切换或系统变化时回调。
export function subscribeTheme(fn) {
    listeners.add(fn);
    return () => listeners.delete(fn);
}
