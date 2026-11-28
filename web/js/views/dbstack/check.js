// 巡检：跑一次只读检查，把结论列进报告容器。

import { $, busy, clear, el } from '../../ui/dom.js';
import { api } from '../../core/api.js';
import { reportError } from '../../ui/report.js';
import { toast } from '../../ui/toast.js';
import { master } from './store.js';

export async function runCheck() {
    const { selected } = master.state;
    if (!selected) return;
    const button = $('db-check');
    busy(button, true);
    try {
        const report = await api('POST', `/dbstack/${encodeURIComponent(selected)}/check`);
        renderReport('巡检结果', report);
        toast(report.ok ? '巡检通过' : '巡检发现错误级问题', report.ok ? 'success' : 'error');
        master.loadDetail(selected);
    } catch (error) {
        reportError(error, '巡检失败');
        renderReport('巡检失败', null, error.message);
    } finally {
        busy(button, false);
    }
}

/// 报告容器：有结论时列 finding，失败时只给一条错误级说明。
export function renderReport(title, report, failure) {
    const list = $('db-report-list');
    clear(list);
    if (!report) {
        master.openReport(title);
        list.append(el('li', { class: 'db-finding db-finding-error' }, [
            el('span', { class: 'db-finding-level', text: '失败' }),
            el('span', { class: 'db-finding-text', text: failure || '巡检没有返回结果' }),
        ]));
        return;
    }
    master.openReport(title, [
        report.ok ? '通过' : '未通过',
        report.engine,
        `${report.elapsed_ms} ms`,
    ].join(' · '));
    const findings = report.findings || [];
    if (!findings.length) {
        list.append(el('li', { class: 'db-finding' }, [
            el('span', { class: 'db-finding-level', text: '提示' }),
            el('span', { class: 'db-finding-text', text: '没有发现问题' }),
        ]));
        return;
    }
    for (const finding of findings) {
        list.append(el('li', { class: `db-finding db-finding-${finding.level}` }, [
            el('span', { class: 'db-finding-level', text: levelText(finding.level) }),
            el('span', { class: 'db-finding-text' }, [
                el('span', { class: 'db-finding-code mono', text: finding.code }),
                el('span', { text: finding.message }),
                finding.line ? el('span', { class: 'db-finding-line mono', text: `第 ${finding.line} 行` }) : null,
            ]),
        ]));
    }
}

export function levelText(level) {
    if (level === 'error') return '错误';
    if (level === 'warn') return '警告';
    return '提示';
}
