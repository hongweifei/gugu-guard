// 对象数组编辑器：Web 服务实例、数据库实例、证书条目与 ACME 订单共用。
//
// 字段声明与 SECTIONS 同形，卡片内直接改草稿里的那一项；只有增删才复制数组。

import { el } from '../../ui/dom.js';
import { pick, put, renderFields } from './fields.js';

/// 渲染一组对象卡片。
///
/// `options`：`path` 数组在草稿里的路径、`title` 卡片标题前缀、`empty` 空表占位、
/// `addLabel` 添加按钮文字、`fields` 字段声明、`make` 新增项的初始值。
export function renderCards(container, options, draft, onEdit) {
    const { path, title, empty, addLabel, fields, make } = options;
    const entries = () => pick(draft, path) || [];
    const list = el('div', { class: 'settings-cards' });

    const add = () => {
        put(draft, path, [...entries(), structuredClone(make)]);
        onEdit();
        paint();
        list.querySelector('.settings-card:last-of-type input')?.focus();
    };
    const remove = (index) => {
        const next = entries().map((entry) => structuredClone(entry));
        next.splice(index, 1);
        put(draft, path, next);
        onEdit();
        paint();
    };
    const card = (entry, index) => {
        const name = () => entry.name || `${title} ${index + 1}`;
        const heading = el('span', { class: 'settings-card-title', text: name() });
        const box = el('div', { class: 'settings-card' });
        box.append(el('div', { class: 'settings-card-head' }, [
            heading,
            el('button', { type: 'button', class: 'btn btn-sm', text: '删除', onclick: () => remove(index) }),
        ]));
        const grid = el('div', { class: 'settings-grid' });
        renderFields(grid, fields, entry, () => {
            heading.textContent = name();
            onEdit();
        });
        box.append(grid);
        return box;
    };
    const paint = () => {
        list.replaceChildren(...entries().map((entry, index) => card(entry, index)));
        if (!entries().length) list.append(el('p', { class: 'settings-empty', text: empty }));
    };

    container.append(
        el('button', { type: 'button', class: 'btn btn-sm settings-add', text: addLabel, onclick: add }),
        list,
    );
    paint();
}
