// 设置项声明与通用渲染：分区只声明字段表，控件、取值与写回都收在这一处。

import { el } from '../../ui/dom.js';

/// 按点号路径取值；中间缺层时返回 undefined。
export function pick(object, path) {
    return path.split('.').reduce((node, key) => (node == null ? undefined : node[key]), object);
}

/// 按点号路径写值；路径上的中间表不存在时补出来。
export function put(object, path, value) {
    const keys = path.split('.');
    const last = keys.pop();
    let node = object;
    for (const key of keys) {
        if (node[key] == null || typeof node[key] !== 'object') node[key] = {};
        node = node[key];
    }
    if (value === undefined) delete node[last];
    else node[last] = value;
}

const POLICIES = [
    ['read-only', '只读'],
    ['workspace', '工作区'],
    ['full', '完全允许'],
];

/// 分区定义：字段类型决定控件，`hint` 写「为什么」而不是重复字段名。
export const SECTIONS = [
    {
        key: 'daemon',
        title: '守护进程',
        sub: '本机身份、日志位置与变更通知',
        fields: [
            {
                path: 'daemon.node_name',
                label: '本机节点名',
                type: 'text',
                hint: '面板上显示的名字；节点标识始终是 local，缺省用主机名',
            },
            {
                path: 'daemon.pid_file',
                label: 'PID 文件',
                type: 'text',
                hint: '相对路径按配置文件所在目录解析；留空用 gugu.pid',
            },
            {
                path: 'daemon.log_dir',
                label: '日志目录',
                type: 'text',
                hint: '子进程日志与审计落在这里；已在运行的进程仍写原目录',
            },
            {
                path: 'daemon.cgroup_root',
                label: 'cgroup 根目录',
                type: 'text',
                hint: '仅 Linux 生效；容器里指向自己有写权限的子树',
            },
            {
                path: 'daemon.webhook_url',
                label: '通知地址',
                type: 'text',
                hint: '崩溃、不健康与恢复时推送；留空不通知',
            },
            {
                path: 'daemon.webhook_format',
                label: '通知格式',
                type: 'select',
                options: [['dingtalk', '钉钉 / 企业微信'], ['feishu', '飞书'], ['raw', '原始事件 JSON']],
            },
        ],
    },
    {
        key: 'web',
        title: 'Web 与访问',
        sub: '监听、认证、跨域与文件作用域',
        fields: [
            { path: 'daemon.web.addr', label: '监听地址', type: 'text', hint: '0.0.0.0 表示所有网卡；对外提供服务时请配 API Key' },
            { path: 'daemon.web.port', label: '端口', type: 'number' },
            {
                path: 'daemon.api_key',
                label: 'API Key',
                type: 'password',
                hint: '留空不认证；对外监听必须设置，否则守护进程拒绝启动',
            },
            {
                path: 'daemon.web.cors_origins',
                label: '跨域来源',
                type: 'list',
                hint: '为空表示允许任意来源；每一项写完整的 scheme://host:port',
            },
            {
                path: 'daemon.web.fs_roots',
                label: '文件根目录',
                type: 'list',
                hint: '文件管理与设置保存都限制在这些目录内；为空表示不限制',
            },
            {
                path: 'daemon.web.fs_write',
                label: '允许写文件',
                type: 'switch',
                hint: '开启后能访问面板的人可以新建、上传、改名与删除文件',
            },
            {
                path: 'daemon.web.max_upload_mb',
                label: '上传大小上限（MiB）',
                type: 'number',
                hint: '单次上传与分片续传的累计上限；留空默认 1024 MiB，0 表示不限制。修改后需重启守护进程生效',
            },
            {
                path: 'daemon.web.terminal',
                label: '内置终端',
                type: 'switch',
                hint: '开启后等于把 shell 交给能访问面板的人',
            },
        ],
    },
    {
        key: 'agent',
        title: 'agent',
        sub: 'ACP 会话上限、权限档位与外部 agent 定义',
        fields: [
            {
                path: 'daemon.agent.enabled',
                label: '启用 agent',
                type: 'switch',
                hint: '关闭时不加载任何外部 agent，已有会话记录保留在磁盘上',
            },
            {
                path: 'daemon.agent.state_dir',
                label: '会话目录',
                type: 'text',
                hint: '相对路径按配置文件所在目录解析；留空用 agent',
            },
            { path: 'daemon.agent.max_sessions', label: '会话上限', type: 'number', hint: '含已关闭仍在列表里的会话' },
            { path: 'daemon.agent.turn_timeout_secs', label: '单轮超时（秒）', type: 'number' },
            {
                path: 'daemon.agent.output_limit',
                label: '终端输出上限（字节）',
                type: 'number',
                hint: '单个终端保留的尾部字节数，至少 1024',
            },
            {
                path: 'daemon.agent.terminal',
                label: '允许执行命令',
                type: 'switch',
                hint: '总开关；档位仍会各自限制到工作区或整机',
            },
            {
                path: 'daemon.agent.allow',
                label: '可选权限档位',
                type: 'choices',
                options: POLICIES,
                hint: '完全允许默认不在列表里；加进来后创建会话时才能选',
            },
        ],
    },
    {
        key: 'nodes',
        title: '从节点',
        sub: '中心节点纳管的其它机器',
        cards: [
            {
                path: 'nodes',
                title: '节点',
                addLabel: '添加从节点',
                empty: '只有本机。添加后可以在节点选择器里切换过去。',
                make: { name: '', label: null, url: '', api_key: null },
                fields: [
                    { path: 'name', label: '标识', placeholder: 'web1' },
                    { path: 'label', label: '显示名', placeholder: '可选' },
                    { path: 'url', label: '地址', placeholder: 'http://127.0.0.1:9091' },
                    {
                        path: 'api_key',
                        label: '访问 Key',
                        type: 'password',
                        placeholder: '从节点配置的 daemon.api_key',
                        hint: '只保存在中心节点配置里，接口不回显',
                    },
                ],
            },
        ],
    },
    {
        key: 'webstack',
        title: 'Web 服务',
        sub: 'nginx / OpenResty / Caddy：实例登记与写开关',
        fields: [
            {
                path: 'daemon.webstack.write',
                label: '允许重载与改配置',
                type: 'switch',
                hint: '关闭时仍可查看实例、站点与跑校验；开启后对外监听必须配置 API Key',
            },
        ],
        cards: [
            {
                path: 'daemon.webstack.instances',
                title: '实例',
                addLabel: '添加实例',
                empty: '没有登记实例：按常见安装位置与 PATH 自动发现，只读能力零配置可用。',
                make: { name: '', kind: null, binary: null, config: null, admin: null },
                fields: [
                    { path: 'name', label: '标识', placeholder: 'main', keepEmpty: true },
                    {
                        path: 'kind',
                        label: '引擎',
                        placeholder: 'nginx / openresty / caddy',
                        hint: '留空按二进制文件名推断',
                    },
                    { path: 'binary', label: '可执行文件', placeholder: '相对路径按配置文件所在目录解析' },
                    { path: 'config', label: '主配置', placeholder: 'conf/nginx.conf' },
                    { path: 'admin', label: '管理接口', placeholder: 'http://127.0.0.1:2019', hint: '仅 Caddy 使用' },
                ],
            },
        ],
    },
    {
        key: 'dbstack',
        title: '数据库',
        sub: 'MySQL / MariaDB / PostgreSQL / Redis / SQLite：实例登记、备份与写开关',
        fields: [
            {
                path: 'daemon.dbstack.write',
                label: '允许改配置与恢复',
                type: 'switch',
                hint: '关闭时巡检、只读查询与备份照常可用',
            },
            {
                path: 'daemon.dbstack.backup_dir',
                label: '备份目录',
                type: 'text',
                hint: '相对路径按配置文件所在目录解析；留空用 backups/db',
            },
            { path: 'daemon.dbstack.keep', label: '每个实例保留份数', type: 'number', hint: '超出时删最旧的' },
        ],
        cards: [
            {
                path: 'daemon.dbstack.instances',
                title: '实例',
                addLabel: '添加实例',
                empty: '没有登记实例：按常见安装位置与 PATH 自动发现。',
                make: {
                    name: '',
                    kind: null,
                    binary: null,
                    config: null,
                    datadir: null,
                    port: null,
                    socket: null,
                    host: null,
                    user: null,
                    password_env: null,
                    database: null,
                    process: null,
                },
                fields: [
                    { path: 'name', label: '标识', placeholder: 'main', keepEmpty: true },
                    {
                        path: 'kind',
                        label: '引擎',
                        placeholder: 'mysql / mariadb / postgres / redis / sqlite',
                        hint: '留空按二进制或配置文件名推断',
                    },
                    { path: 'binary', label: '可执行文件', placeholder: 'mysqld' },
                    { path: 'config', label: '主配置', placeholder: 'my.ini' },
                    { path: 'datadir', label: '数据目录', placeholder: '用于判断 PID 与磁盘占用' },
                    { path: 'port', label: '端口', type: 'number', hint: '缺省取配置里的值，再退回引擎默认端口' },
                    { path: 'socket', label: '套接字', placeholder: '/run/mysqld/mysqld.sock' },
                    { path: 'host', label: '连接主机', placeholder: '127.0.0.1' },
                    { path: 'user', label: '连接用户', placeholder: 'root' },
                    {
                        path: 'password_env',
                        label: '口令环境变量',
                        placeholder: 'MYSQL_PWD',
                        hint: '只写变量名，口令本身不进配置',
                    },
                    { path: 'database', label: '默认库', placeholder: 'SQLite 填数据库文件路径' },
                    { path: 'process', label: '关联进程', placeholder: '受管进程名，用于面板启停' },
                ],
            },
        ],
    },
    {
        key: 'certs',
        title: '证书',
        sub: '巡检阈值、显式登记的证书与 ACME 订单',
        fields: [
            {
                path: 'daemon.certs.warn_days',
                label: '到期提前提醒（天）',
                type: 'number',
                hint: '剩余天数不高于它就标黄',
            },
            { path: 'daemon.certs.acme.enabled', label: '自动续期', type: 'switch', hint: '签发命令不受这一项限制' },
            {
                path: 'daemon.certs.acme.directory',
                label: 'ACME 目录',
                type: 'text',
                hint: '留空用 Let\'s Encrypt 生产环境；测试可填 staging 地址',
            },
            { path: 'daemon.certs.acme.contact', label: '联系地址', type: 'text', placeholder: 'mailto:ops@example.com' },
            { path: 'daemon.certs.acme.state_dir', label: '账户目录', type: 'text', hint: '留空用 certs/acme' },
            {
                path: 'daemon.certs.acme.webroot',
                label: '挑战目录',
                type: 'text',
                hint: 'HTTP-01 挑战文件写在这里，需能被站点的 /.well-known/acme-challenge/ 提供',
            },
            { path: 'daemon.certs.acme.renew_days', label: '续期阈值（天）', type: 'number' },
        ],
        cards: [
            {
                path: 'daemon.certs.entries',
                title: '证书',
                addLabel: '登记证书',
                empty: '没有显式登记：Web 服务配置里引用的证书仍会巡检。',
                make: { name: '', cert: '', key: null, hosts: [] },
                fields: [
                    { path: 'name', label: '标识', placeholder: 'site', keepEmpty: true },
                    { path: 'cert', label: '证书文件', placeholder: 'certs/site.pem', keepEmpty: true },
                    { path: 'key', label: '私钥文件', placeholder: '用于核对配对；留空跳过' },
                    { path: 'hosts', label: '覆盖域名', type: 'list', hint: '留空跳过覆盖判断' },
                ],
            },
            {
                path: 'daemon.certs.acme.orders',
                title: '订单',
                addLabel: '添加订单',
                empty: '没有 ACME 订单。',
                make: { name: '', domains: [], cert: '', key: '', webroot: null },
                fields: [
                    { path: 'name', label: '标识', placeholder: 'site', keepEmpty: true },
                    { path: 'domains', label: '域名', type: 'list', hint: '每个域名一行' },
                    { path: 'cert', label: '证书输出', placeholder: 'certs/site.pem', keepEmpty: true },
                    { path: 'key', label: '私钥输出', placeholder: 'certs/site.key', keepEmpty: true },
                    { path: 'webroot', label: '挑战目录', placeholder: '留空用 daemon.certs.acme.webroot' },
                ],
            },
        ],
    },
    {
        key: 'update',
        title: '自更新',
        sub: '版本来源、检查频率与安装策略',
        fields: [
            { path: 'daemon.update.enabled', label: '允许检查与安装', type: 'switch', hint: '关闭后更新接口直接拒绝，不发起任何外部请求' },
            {
                path: 'daemon.update.provider',
                label: '发布来源',
                type: 'select',
                options: [['github', 'GitHub Releases'], ['gitee', 'Gitee Releases'], ['manifest', '自建清单']],
            },
            { path: 'daemon.update.repo', label: '仓库', type: 'text', hint: 'owner/name 形式' },
            { path: 'daemon.update.manifest_url', label: '清单地址', type: 'text', hint: '仅自建清单时使用' },
            { path: 'daemon.update.mirror', label: '下载镜像', type: 'text', hint: '前缀或含 {} 的模板，只作用于资产地址' },
            {
                path: 'daemon.update.auto',
                label: '自动更新',
                type: 'select',
                options: [['off', '关闭'], ['check', '检查并提示'], ['install', '检查并安装']],
                hint: '安装会替换本机二进制并重启守护进程',
            },
            { path: 'daemon.update.check_hours', label: '检查间隔（小时）', type: 'number' },
            { path: 'daemon.update.restart', label: '替换后自动拉起', type: 'switch' },
            { path: 'daemon.update.keep_backup', label: '保留旧版本', type: 'switch', hint: '留下 gugu.exe.bak，便于回滚' },
            { path: 'daemon.update.timeout_secs', label: '请求超时（秒）', type: 'number' },
        ],
    },
    {
        key: 'raw',
        title: '原始 TOML',
        sub: '整份文件的原文，注释与顺序都由你维护',
        raw: true,
    },
];

/// 渲染一个分区的通用字段；行编辑器（agent 定义、对象卡片）由调用方补。
export function renderFields(container, fields, draft, onEdit) {
    for (const field of fields) {
        if (field.type === 'agents') continue;
        container.append(fieldNode(field, draft, onEdit));
    }
}

function fieldNode(field, draft, onEdit) {
    const wrap = el('div', { class: `settings-field settings-field-${field.type}` });
    wrap.append(el('span', { class: 'settings-label', text: field.label }));
    const control = controlNode(field, draft, onEdit);
    wrap.append(control);
    if (field.hint) wrap.append(el('p', { class: 'settings-hint', text: field.hint }));
    return wrap;
}

function controlNode(field, draft, onEdit) {
    const value = pick(draft, field.path);
    switch (field.type) {
        case 'switch':
            return switchNode(field, draft, value, onEdit);
        case 'select':
            return selectNode(field, draft, value, onEdit);
        case 'list':
            return listNode(field, draft, onEdit);
        case 'choices':
            return choicesNode(field, draft, value || [], onEdit);
        case 'number':
            return inputNode('number', value ?? '', (text) => {
                put(draft, field.path, text === '' ? null : Number.parseInt(text, 10));
                onEdit();
            });
        case 'password':
            return inputNode('password', value ?? '', (text) => {
                put(draft, field.path, text === '' ? null : text);
                onEdit();
            });
        default:
            return inputNode('text', value ?? '', (text) => {
                // 必填字符串（实例名、证书路径）保留空串，交给服务端校验报出可读原因；
                // 其余空值写 null，表示这一项没配置。
                put(draft, field.path, text === '' && !field.keepEmpty ? null : text);
                onEdit();
            });
    }
}

function inputNode(type, value, onChange) {
    const input = el('input', {
        type,
        class: 'settings-input',
        value: String(value),
        autocomplete: 'off',
        spellcheck: 'false',
    });
    input.addEventListener('input', () => onChange(input.value));
    return input;
}

function switchNode(field, draft, value, onEdit) {
    const input = el('input', { type: 'checkbox', class: 'settings-switch' });
    input.checked = Boolean(value);
    input.addEventListener('change', () => {
        put(draft, field.path, input.checked);
        onEdit();
    });
    return el('label', { class: 'settings-toggle' }, [input, el('span', { text: '开启' })]);
}

function selectNode(field, draft, value, onEdit) {
    const select = el('select', { class: 'settings-input' });
    for (const [option, text] of field.options) {
        const item = el('option', { value: option, text });
        if (option === value) item.selected = true;
        select.append(item);
    }
    select.addEventListener('change', () => {
        put(draft, field.path, select.value);
        onEdit();
    });
    return select;
}

/// 多选：值是一个数组，勾选顺序即保存顺序，按选项表排列。
function choicesNode(field, draft, value, onEdit) {
    const box = el('div', { class: 'settings-choices' });
    for (const [option, text] of field.options) {
        const input = el('input', { type: 'checkbox', value: option });
        input.checked = value.includes(option);
        input.addEventListener('change', () => {
            const next = field.options
                .map(([name]) => name)
                .filter((name) => {
                    if (name === option) return input.checked;
                    return (pick(draft, field.path) || []).includes(name);
                });
            put(draft, field.path, next);
            onEdit();
        });
        box.append(el('label', { class: 'settings-choice' }, [input, el('span', { text })]));
    }
    return box;
}

/// 字符串列表：每行一个输入框，行尾删除；新增行只在保存时过滤空值。
function listNode(field, draft, onEdit) {
    const box = el('div', { class: 'settings-list' });
    const rows = el('div', { class: 'settings-list-rows' });
    const values = () => pick(draft, field.path) || [];

    const row = (index, text) => {
        const line = el('div', { class: 'settings-list-row' });
        const input = el('input', {
            type: 'text',
            class: 'settings-input mono',
            value: text,
            autocomplete: 'off',
            spellcheck: 'false',
        });
        input.addEventListener('input', () => {
            const next = [...values()];
            next[index] = input.value;
            put(draft, field.path, next);
            onEdit();
        });
        line.append(input, el('button', {
            type: 'button',
            class: 'row-remove',
            title: '删除这一项',
            text: '×',
            onclick: () => {
                const next = [...values()];
                next.splice(index, 1);
                put(draft, field.path, next.length ? next : []);
                paint();
                onEdit();
            },
        }));
        return line;
    };

    const paint = () => {
        rows.replaceChildren(...values().map((text, index) => row(index, text)));
        if (!values().length) rows.append(el('p', { class: 'settings-empty', text: '没有条目' }));
    };

    box.append(rows, el('button', {
        type: 'button',
        class: 'btn btn-sm settings-add',
        text: '添加一项',
        onclick: () => {
            put(draft, field.path, [...values(), '']);
            paint();
            onEdit();
            rows.querySelector('.settings-list-row:last-child input')?.focus();
        },
    }));
    paint();
    return box;
}
