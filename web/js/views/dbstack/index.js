// 数据库视图入口：绑定按钮、装配各职责模块，把生命周期交给主从骨架。
// 只读能力（看实例、看参数、巡检、查询）零配置可用；写配置、备份删除与启停要守护进程打开开关。

import { $, show } from '../../ui/dom.js';
import { closePanels, master, session } from './store.js';
import { describe } from './list.js';
import { renderDetail } from './detail.js';
import { runCheck } from './check.js';
import { control } from './control.js';
import { saveConfig, startEditConfig, toggleConfig } from './config.js';
import { clearConsoleResult, runQuery, toggleConsole } from './console.js';
import { runBackup, toggleBackups } from './backup.js';

export function initDbstack() {
    $('db-refresh').addEventListener('click', () => master.load(true));
    $('db-start').addEventListener('click', () => control('start', '启动'));
    $('db-stop').addEventListener('click', () => control('stop', '停止'));
    $('db-restart').addEventListener('click', () => control('restart', '重启'));
    $('db-check').addEventListener('click', () => runCheck());
    $('db-backup').addEventListener('click', () => toggleBackups());
    $('db-backup-run').addEventListener('click', () => runBackup());
    $('db-query').addEventListener('click', () => toggleConsole());
    $('db-preview').addEventListener('click', () => toggleConfig());
    $('db-report-close').addEventListener('click', () => show($('db-report'), false));
    $('db-config-close').addEventListener('click', () => show($('db-config'), false));
    $('db-config-edit').addEventListener('click', () => startEditConfig());
    $('db-config-save').addEventListener('click', () => saveConfig());
    $('db-config-reload').addEventListener('click', () => control('reload', '重载'));
    $('db-console-close').addEventListener('click', () => show($('db-console'), false));
    $('db-console-run').addEventListener('click', () => runQuery());
    $('db-console-input').addEventListener('keydown', (event) => {
        // Ctrl / ⌘ + Enter 执行；输入框里换行留给语句本身。
        if (event.key === 'Enter' && (event.ctrlKey || event.metaKey)) {
            event.preventDefault();
            runQuery();
        }
    });
    $('db-backups-close').addEventListener('click', () => show($('db-backups'), false));

    master.configure({
        describe,
        renderDetail,
        onPicked: clearInstance,
        onReset: clearInstance,
    });
}

/// 实例切换或换节点：面板、查询结果与按实例缓存的数据一起清掉。
function clearInstance() {
    closePanels();
    clearConsoleResult();
    session.backups = null;
    session.configContent = '';
}

export function dbstackActivate() {
    master.activate();
}

export function dbstackReset() {
    master.reset();
}
