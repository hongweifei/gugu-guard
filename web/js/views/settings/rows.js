// 行编辑：agent 定义与从节点表。都是数组结构，增删整体重绘，编辑只改副本。

import { el } from '../../ui/dom.js';
import { pick, put } from './fields.js';

const cloneEntry = (entry) => ({
    ...entry,
    args: [...(entry.args || [])],
    env: { ...(entry.env || {}) },
});

/// agent 定义：启动命令、参数、凭据与默认工作目录。
export function renderAgents(container, draft, onEdit) {
    const entries = () => pick(draft, 'daemon.agent.agents') || [];
    const save = (next) => {
        put(draft, 'daemon.agent.agents', next);
        onEdit();
    };
    /// 每次编辑都在副本上改，返回新数组供调用方重绘。
    const edit = (mutate) => {
        const next = entries().map(cloneEntry);
        mutate(next);
        save(next);
        return next;
    };
    const paint = () => {
        container.replaceChildren(...entries().map((entry, index) => agentCard(entry, index, edit, paint)));
        if (!entries().length) {
            container.append(el('p', {
                class: 'settings-empty',
                text: '还没有 agent 定义。至少登记一个，才能在 agent 视图里新建会话。',
            }));
        }
    };
    container.append(el('button', {
        type: 'button',
        class: 'btn btn-sm settings-add',
        text: '添加 agent',
        onclick: () => {
            save([...entries(), { name: '', command: '', args: [], env: {}, label: null, cwd: null }]);
            paint();
            container.querySelector('.settings-card:last-of-type input')?.focus();
        },
    }));
    paint();
}

function agentCard(entry, index, edit, paint) {
    const card = el('div', { class: 'settings-card' });
    card.append(el('div', { class: 'settings-card-head' }, [
        el('span', { class: 'settings-card-title', text: entry.name || `agent ${index + 1}` }),
        el('button', {
            type: 'button',
            class: 'btn btn-sm',
            text: '删除',
            onclick: () => {
                edit((next) => next.splice(index, 1));
                paint();
            },
        }),
    ]));

    const bind = (path, label, placeholder) => {
        const input = el('input', {
            type: 'text',
            class: 'settings-input mono',
            value: pick(entry, path) ?? '',
            placeholder,
            autocomplete: 'off',
            spellcheck: 'false',
        });
        input.addEventListener('input', () => {
            edit((next) => put(next[index], path, input.value.trim() === '' ? null : input.value));
            if (path === 'name') card.querySelector('.settings-card-title').textContent = input.value || `agent ${index + 1}`;
        });
        return el('div', { class: 'settings-field' }, [el('span', { class: 'settings-label', text: label }), input]);
    };

    card.append(el('div', { class: 'settings-grid' }, [
        bind('name', '标识', 'claude'),
        bind('label', '显示名', 'Claude Code'),
        bind('command', '命令', 'claude-code-acp'),
        bind('cwd', '默认工作目录', '相对路径按配置文件所在目录解析'),
    ]));
    card.append(argsEditor(entry, index, edit));
    card.append(envEditor(entry, index, edit));
    return card;
}

/// 启动参数：一行一个，按顺序传给子进程。
function argsEditor(entry, index, edit) {
    const box = el('div', { class: 'settings-field' });
    const rows = el('div', { class: 'settings-list-rows' });
    const paint = (args) => {
        rows.replaceChildren(...args.map((text, row) => {
            const input = el('input', {
                type: 'text',
                class: 'settings-input mono',
                value: text,
                autocomplete: 'off',
                spellcheck: 'false',
            });
            input.addEventListener('input', () => {
                edit((next) => {
                    next[index].args[row] = input.value;
                });
            });
            return el('div', { class: 'settings-list-row' }, [
                input,
                el('button', {
                    type: 'button',
                    class: 'row-remove',
                    text: '×',
                    title: '删除这一项',
                    onclick: () => {
                        const next = edit((list) => list[index].args.splice(row, 1));
                        paint(next[index].args);
                    },
                }),
            ]);
        }));
        if (!args.length) rows.append(el('p', { class: 'settings-empty', text: '没有参数' }));
    };
    box.append(
        el('span', { class: 'settings-label', text: '启动参数' }),
        rows,
        el('button', {
            type: 'button',
            class: 'btn btn-sm settings-add',
            text: '添加参数',
            onclick: () => {
                const next = edit((list) => list[index].args.push(''));
                paint(next[index].args);
            },
        }),
    );
    paint(entry.args || []);
    return box;
}

/// 环境变量：键值成对，凭据放这里而不是启动参数。
function envEditor(entry, index, edit) {
    const box = el('div', { class: 'settings-field' });
    const rows = el('div', { class: 'settings-list-rows' });
    const paint = (pairs) => {
        rows.replaceChildren(...pairs.map(([key, value]) => {
            const keyInput = el('input', {
                type: 'text',
                class: 'settings-input mono settings-env-key',
                value: key,
                placeholder: 'KEY',
                autocomplete: 'off',
                spellcheck: 'false',
            });
            const valueInput = el('input', {
                type: 'text',
                class: 'settings-input mono',
                value,
                placeholder: 'value',
                autocomplete: 'off',
                spellcheck: 'false',
            });
            const rename = () => {
                const nextKey = keyInput.value.trim();
                edit((next) => {
                    const env = next[index].env;
                    delete env[key];
                    if (nextKey) env[nextKey] = valueInput.value;
                });
            };
            keyInput.addEventListener('input', rename);
            valueInput.addEventListener('input', () => {
                edit((next) => {
                    next[index].env[keyInput.value.trim()] = valueInput.value;
                });
            });
            return el('div', { class: 'settings-list-row settings-env-row' }, [
                keyInput,
                valueInput,
                el('button', {
                    type: 'button',
                    class: 'row-remove',
                    text: '×',
                    title: '删除这一项',
                    onclick: () => {
                        const next = edit((list) => {
                            delete list[index].env[key];
                        });
                        paint(Object.entries(next[index].env));
                    },
                }),
            ]);
        }));
        if (!pairs.length) rows.append(el('p', { class: 'settings-empty', text: '没有环境变量' }));
    };
    box.append(
        el('span', { class: 'settings-label', text: '环境变量' }),
        el('p', { class: 'settings-hint', text: '凭据放这里，不要写进启动参数：参数会出现在进程列表里' }),
        rows,
        el('button', {
            type: 'button',
            class: 'btn btn-sm settings-add',
            text: '添加变量',
            onclick: () => {
                const next = edit((list) => {
                    list[index].env[''] = '';
                });
                paint(Object.entries(next[index].env));
            },
        }),
    );
    paint(Object.entries(entry.env || {}));
    return box;
}

/// 从节点：名称、显示名、地址与中心节点访问它的 Key。
export function renderNodes(container, draft, onEdit) {
    const nodes = () => pick(draft, 'nodes') || [];
    const save = (next) => {
        put(draft, 'nodes', next);
        onEdit();
    };
    const edit = (mutate) => {
        const next = nodes().map((node) => ({ ...node }));
        mutate(next);
        save(next);
    };
    const paint = () => {
        container.replaceChildren(...nodes().map((node, index) => nodeCard(node, index, edit, paint)));
        if (!nodes().length) {
            container.append(el('p', { class: 'settings-empty', text: '只有本机。添加后可以在节点选择器里切换过去。' }));
        }
    };
    container.append(el('button', {
        type: 'button',
        class: 'btn btn-sm settings-add',
        text: '添加从节点',
        onclick: () => {
            save([...nodes(), { name: '', label: null, url: '', api_key: null }]);
            paint();
        },
    }));
    paint();
}

function nodeCard(node, index, edit, paint) {
    const card = el('div', { class: 'settings-card' });
    const head = el('div', { class: 'settings-card-head' }, [
        el('span', { class: 'settings-card-title', text: node.name || `节点 ${index + 1}` }),
        el('button', {
            type: 'button',
            class: 'btn btn-sm',
            text: '删除',
            onclick: () => {
                edit((next) => next.splice(index, 1));
                paint();
            },
        }),
    ]);
    card.append(head);
    const bind = (path, label, placeholder, secret = false) => {
        const input = el('input', {
            type: secret ? 'password' : 'text',
            class: 'settings-input mono',
            value: pick(node, path) ?? '',
            placeholder,
            autocomplete: 'off',
            spellcheck: 'false',
        });
        input.addEventListener('input', () => {
            edit((next) => put(next[index], path, input.value.trim() === '' ? null : input.value));
            if (path === 'name') head.querySelector('.settings-card-title').textContent = input.value || `节点 ${index + 1}`;
        });
        return el('div', { class: 'settings-field' }, [el('span', { class: 'settings-label', text: label }), input]);
    };
    card.append(el('div', { class: 'settings-grid' }, [
        bind('name', '标识', 'web1'),
        bind('label', '显示名', '可选'),
        bind('url', '地址', 'http://127.0.0.1:9091'),
        bind('api_key', '访问 Key', '从节点配置的 daemon.api_key', true),
    ]));
    return card;
}
