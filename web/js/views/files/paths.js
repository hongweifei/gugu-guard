// 文件视图的路径工具：拼路径、判归属、面包屑与行内按钮的 HTML。
// 全部是纯函数，根目录清单由调用方传入，便于独立复核。

/// 可解压的归档后缀，与服务端支持的范围一致。
const ARCHIVE_SUFFIXES = ['.zip', '.tar', '.tar.gz', '.tgz'];

export function join(dir, name) {
    if (!dir) return name;
    return `${dir.replace(/[\\/]+$/, '')}/${name.replace(/^[\\/]+/, '')}`;
}

export function parentOf(path) {
    const trimmed = path.replace(/[\\/]+$/, '');
    const index = trimmed.lastIndexOf('/');
    return index > 0 ? trimmed.slice(0, index) : '';
}

export function isUnder(path, root) {
    const normalize = (value) => value.replace(/\\/g, '/').replace(/\/+$/, '').toLowerCase();
    const target = normalize(path);
    const base = normalize(root);
    return target === base || target.startsWith(`${base}/`);
}

export function isRoot(path, roots) {
    return roots.some((root) => isUnder(path, root) && isUnder(root, path));
}

export function rootLabel(root) {
    const parts = root.replace(/[\\/]+$/, '').split('/').filter(Boolean);
    return parts.length ? parts[parts.length - 1] : root;
}

/// 面包屑：白名单内的路径从根开始，没有白名单时按绝对路径本身分层。
export function crumbs(path, roots) {
    const root = roots.find((item) => isUnder(path, item));
    const items = [];
    let acc = '';
    if (root) {
        items.push({ name: rootLabel(root), path: root });
        acc = root;
    }
    const rest = root ? path.slice(root.length) : path;
    for (const part of rest.split('/').filter(Boolean)) {
        if (!acc) acc = /^[A-Za-z]:$/.test(part) ? part : `/${part}`;
        else acc = `${acc}/${part}`;
        items.push({ name: part, path: acc });
    }
    return items;
}

export function isArchive(name) {
    const lower = String(name || '').toLowerCase();
    return ARCHIVE_SUFFIXES.some((suffix) => lower.endsWith(suffix));
}

export function actionButton(act, label, disabled, danger = false) {
    const cls = danger ? 'btn btn-sm btn-quiet btn-danger-text' : 'btn btn-sm btn-quiet';
    return `<button type="button" class="${cls}" data-act="${act}"${disabled ? ' disabled' : ''}>${label}</button>`;
}

export function span(className, text) {
    const node = document.createElement('span');
    node.className = className;
    node.textContent = text;
    return node;
}
