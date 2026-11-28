// 数据库视图的共享状态：主从骨架、备份清单与配置原文、面板互斥。

import { $, show } from '../../ui/dom.js';
import { createMaster } from '../master.js';

/// SQLite 没有服务端进程：状态文案与徽章都按库文件表达。
export const FILE_ENGINE = 'sqlite';

/// 需要互斥展开的面板：同时只留一个，切换实例时全部收起。
const PANELS = ['db-report', 'db-console', 'db-backups', 'db-config'];

export const master = createMaster({
    url: '/dbstack',
    ids: {
        mode: 'db-mode',
        refresh: 'db-refresh',
        list: 'db-list',
        listEmpty: 'db-list-empty',
        report: 'db-report',
        reportTitle: 'db-report-title',
        reportMeta: 'db-report-meta',
    },
    texts: {
        problems: (count, problems) => `发现 ${count} 个实例；配置项有 ${problems.length} 处问题：${problems.join('；')}`,
        empty: '没有发现实例：在 daemon.dbstack.instances 里登记，或把数据库装到常见安装位置',
        ready: (count) => `发现 ${count} 个实例；可巡检、查配置、备份、改配置与启停`,
        readOnly: (count) => `发现 ${count} 个实例；只读模式（daemon.dbstack.write 未开启，巡检、查询与备份可用）`,
    },
});

/// 一次选中期间产生的数据：备份清单与配置原文都随实例走。
export const session = {
    backups: null,
    configContent: '',
};

/// 收起面板，`keep` 里的除外。
export function closePanels(keep = []) {
    for (const id of PANELS) {
        if (!keep.includes(id)) show($(id), false);
    }
}
