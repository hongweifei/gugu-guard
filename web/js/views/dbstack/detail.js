// 详情区：实例标题、徽章、问题说明与参数表。

import { $, clear, el, show } from '../../ui/dom.js';
import { FILE_ENGINE, master } from './store.js';
import { describe, endpointOf, label } from './list.js';
import { renderControls } from './control.js';

export function renderDetail() {
    const { detail } = master.state;
    const has = Boolean(detail);
    for (const id of ['db-check', 'db-query', 'db-backup', 'db-start', 'db-stop', 'db-restart']) {
        show($(id), has);
    }
    $('db-check').disabled = !has;
    $('db-query').disabled = !has;
    $('db-backup').disabled = !has;
    renderControls();
    // SQLite 的库文件是二进制，配置预览对它没有意义。
    const previewable = has && detail.engine !== FILE_ENGINE;
    $('db-preview').disabled = !previewable;
    $('db-preview').title = previewable ? '' : 'SQLite 是二进制库文件，没有可预览的文本配置';

    const tbody = $('dtable-body');
    clear(tbody);

    if (!has) {
        $('db-name').textContent = '未选择实例';
        $('db-dot').dataset.state = 'stopped';
        clear($('db-badges'));
        $('db-paths').textContent = '';
        show($('db-warn'), false);
        show($('db-console'), false);
        show($('db-backups'), false);
        show($('db-settings-empty'), true);
        return;
    }

    const view = describe(detail);
    $('db-name').textContent = detail.name;
    $('db-dot').dataset.state = view.state;
    $('db-paths').textContent = [detail.binary, detail.config, detail.datadir]
        .filter(Boolean)
        .join('  ·  ');

    const badges = $('db-badges');
    clear(badges);
    badges.append(el('span', { class: 'badge badge-info', text: label(detail) }));
    badges.append(el('span', { class: `badge ${view.tone}`, text: view.badge }));
    if (detail.engine !== FILE_ENGINE) {
        const endpoint = endpointOf(detail);
        if (endpoint) badges.append(el('span', { class: 'badge badge-idle', text: endpoint }));
        badges.append(el('span', {
            class: 'badge badge-idle',
            text: `${detail.connections ?? 0} 个连接`,
        }));
    }
    if (detail.process) {
        badges.append(el('span', { class: 'badge badge-idle', text: `进程 ${detail.process}` }));
    }
    badges.append(el('span', {
        class: 'badge badge-idle',
        text: detail.configured ? '配置登记' : '自动发现',
    }));

    const notes = [];
    if (detail.problem) notes.push(`配置项问题：${detail.problem}`);
    if (detail.config_error) notes.push(`读取配置失败：${detail.config_error}`);
    const errors = (detail.findings || []).filter((item) => item.level === 'error');
    if (errors.length) notes.push(`巡检发现 ${errors.length} 个错误级问题，展开「巡检」查看。`);
    show($('db-warn'), notes.length > 0);
    $('db-warn').textContent = notes.join('\n');

    const settings = detail.settings || [];
    show($('db-settings-empty'), settings.length === 0);
    for (const setting of settings) {
        tbody.append(el('tr', {}, [
            el('td', { class: 'dbt-key mono', text: setting.key }),
            el('td', { class: 'dbt-value mono', text: setting.value }),
            el('td', { class: 'dbt-where', text: whereOf(setting) }),
        ]));
    }
}

/// 参数位置：段名与行号都在配置里，SQLite 的文件头字段没有行号。
function whereOf(setting) {
    const line = setting.line ? `第 ${setting.line} 行` : '';
    if (setting.section) return [setting.section, line].filter(Boolean).join(' · ');
    return line || '文件头';
}
