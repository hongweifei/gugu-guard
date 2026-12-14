// 前端静态检查：依赖分层、导出面、DOM id 与颜色字面量四项，提交前跑完。
// 用法：node web/tools/check.mjs

import fs from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';

const WEB = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..');
const JS = path.join(WEB, 'js');
const CSS = path.join(WEB, 'css');
const HTML = path.join(WEB, 'index.html');

/// 层序：core 最底，ui 次之，视图、面板与表单平级，main 只做装配。
const LAYERS = ['core', 'ui', 'views', 'panels', 'forms', 'main'];
const rankOf = (layer) => {
    if (layer === 'core') return 0;
    if (layer === 'ui') return 1;
    if (layer === 'main') return 3;
    return 2;
};

const failures = [];

function walk(dir) {
    const out = [];
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) {
            if (entry.name === 'vendor') continue;
            out.push(...walk(full));
        } else if (entry.name.endsWith('.js')) {
            out.push(full);
        }
    }
    return out;
}

const files = walk(JS).map((file) => ({
    file,
    rel: path.relative(JS, file).split(path.sep).join('/'),
    text: fs.readFileSync(file, 'utf8'),
}));

const layerOf = (rel) => {
    const first = rel.split('/')[0];
    return LAYERS.includes(first) && first !== 'main' ? first : 'main';
};

// ── 一、依赖分层 ────────────────────────────────────────
const backwards = [];
const dangling = [];
let edges = 0;
for (const { rel, text } of files) {
    const from = layerOf(rel);
    for (const match of text.matchAll(/^import\s[^'"]*['"](\.{1,2}\/[^'"]+)['"];?$/gm)) {
        const target = path
            .normalize(path.join(path.dirname(rel), match[1]))
            .split(path.sep)
            .join('/');
        edges += 1;
        const resolved = path.join(JS, target.endsWith('.js') ? target : `${target}.js`);
        if (!fs.existsSync(resolved)) {
            dangling.push(`${rel} → ${target}`);
            continue;
        }
        if (from === 'main') continue;
        if (rankOf(layerOf(target)) > rankOf(from)) {
            backwards.push(`${rel} → ${target}`);
        }
    }
}
if (dangling.length) {
    failures.push(['import 目标', `${dangling.length} 条引用指向不存在的文件`, dangling]);
}
if (backwards.length) {
    failures.push(['依赖分层', `${backwards.length} 条反向依赖`, backwards]);
}

// ── 二、导出面 ──────────────────────────────────────────
const orphanExports = [];
/// 标识符按词边界匹配；`$` 这类符号名直接按转义后的字面量匹配。
const referencePattern = (name) => (/^[A-Za-z0-9_]+$/.test(name)
    ? new RegExp(`\\b${name}\\b`)
    : new RegExp(name.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')));
for (const { rel, text } of files) {
    for (const match of text.matchAll(/^export\s+(?:async\s+)?(?:function|const|let|class)\s+([A-Za-z0-9_$]+)/gm)) {
        const name = match[1];
        const pattern = referencePattern(name);
        const usedElsewhere = files.some((other) => other.rel !== rel && pattern.test(other.text));
        if (!usedElsewhere) orphanExports.push(`${rel} → ${name}`);
    }
}
if (orphanExports.length) {
    failures.push(['导出面', `${orphanExports.length} 个导出没有外部引用`, orphanExports]);
}

// ── 三、DOM id ──────────────────────────────────────────
const html = fs.readFileSync(HTML, 'utf8');
const defined = new Set([...html.matchAll(/id="([^"]+)"/g)].map((match) => match[1]));
const referenced = new Map();
for (const { rel, text } of files) {
    for (const match of text.matchAll(/\$\('([^']+)'\)|getElementById\('([^']+)'\)/g)) {
        const id = match[1] || match[2];
        if (!referenced.has(id)) referenced.set(id, new Set());
        referenced.get(id).add(rel);
    }
}
const missing = [...referenced.entries()]
    .filter(([id]) => !defined.has(id))
    .map(([id, who]) => `${id} ← ${[...who].join(', ')}`);
if (missing.length) {
    failures.push(['DOM id', `${missing.length} 个引用在页面里不存在`, missing]);
}

// ── 四、颜色字面量 ──────────────────────────────────────
// 色值只允许出现在 tokens.css；其余样式与脚本必须引用 CSS 变量。
// 关键字只在 CSS 声明或 JS 的样式赋值里判定，避免把 tone: 'violet' 这类语义名当成颜色。
const COLOR_KEYWORDS = new Set(`
    aliceblue antiquewhite aqua aquamarine azure beige bisque black blanchedalmond blue
    blueviolet brown burlywood cadetblue chartreuse chocolate coral cornflowerblue cornsilk
    crimson cyan darkblue darkcyan darkgoldenrod darkgray darkgreen darkgrey darkkhaki
    darkmagenta darkolivegreen darkorange darkorchid darkred darksalmon darkseagreen
    darkslateblue darkslategray darkslategrey darkturquoise darkviolet deeppink deepskyblue
    dimgray dimgrey dodgerblue firebrick floralwhite forestgreen fuchsia gainsboro ghostwhite
    gold goldenrod gray green greenyellow grey honeydew hotpink indianred indigo ivory khaki
    lavender lavenderblush lawngreen lemonchiffon lightblue lightcoral lightcyan
    lightgoldenrodyellow lightgray lightgreen lightgrey lightpink lightsalmon lightseagreen
    lightskyblue lightslategray lightslategrey lightsteelblue lightyellow lime limegreen linen
    magenta maroon mediumaquamarine mediumblue mediumorchid mediumpurple mediumseagreen
    mediumslateblue mediumspringgreen mediumturquoise mediumvioletred midnightblue mintcream
    mistyrose moccasin navajowhite navy oldlace olive olivedrab orange orangered orchid
    palegoldenrod palegreen paleturquoise palevioletred papayawhip peachpuff peru pink plum
    powderblue purple rebeccapurple red rosybrown royalblue saddlebrown salmon sandybrown
    seagreen seashell sienna silver skyblue slateblue slategray slategrey snow springgreen
    steelblue tan teal thistle tomato turquoise violet wheat white whitesmoke yellow
    yellowgreen
`.split(/\s+/).filter(Boolean));
const COLOR_ALLOWED = new Set(['currentcolor', 'transparent']);
const HEX_COLOR = /#(?:[0-9a-fA-F]{6}|[0-9a-fA-F]{8}|[0-9a-fA-F]{3,4})(?![0-9a-zA-Z_-])/g;
const FUNCTION_COLOR = /\b(?:rgba?|hsla?)\s*\(/g;
const KEYWORD_COLOR = /(?<![\w-])([a-zA-Z]+)(?![\w-])/g;

function walkCss(dir) {
    const out = [];
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
        const full = path.join(dir, entry.name);
        if (entry.isDirectory()) out.push(...walkCss(full));
        else if (entry.name.endsWith('.css')) out.push(full);
    }
    return out;
}

/// 把注释、var()、自定义属性名和 url() 换成等长空白，行号与位置保持不变。
function maskCss(text) {
    return text
        .replace(/\/\*[\s\S]*?\*\//g, (match) => match.replace(/[^\n]/g, ' '))
        .replace(/var\([^)]*\)/g, (match) => ' '.repeat(match.length))
        .replace(/--[A-Za-z0-9-]+/g, (match) => ' '.repeat(match.length))
        .replace(/url\([^)]*\)/g, (match) => ' '.repeat(match.length));
}

function lineAt(text, index) {
    return text.slice(0, index).split('\n').length;
}

const colorHits = [];
function scanText(rel, text, pattern, label, onHit) {
    for (const match of text.matchAll(pattern)) {
        if (onHit && onHit(match) === false) continue;
        colorHits.push(`${rel}:${lineAt(text, match.index)} ${label} ${match[0].trim()}`);
    }
}

const cssFiles = walkCss(CSS);
for (const file of cssFiles) {
    const rel = path.relative(WEB, file).split(path.sep).join('/');
    if (rel === 'css/tokens.css') continue;
    const text = maskCss(fs.readFileSync(file, 'utf8'));
    scanText(rel, text, HEX_COLOR, 'hex');
    scanText(rel, text, FUNCTION_COLOR, 'rgb/hsl');
    scanText(rel, text, KEYWORD_COLOR, '关键字', (match) => {
        const word = match[1].toLowerCase();
        return (COLOR_KEYWORDS.has(word) || COLOR_ALLOWED.has(word)) && !COLOR_ALLOWED.has(word);
    });
}

/// JS 里的关键字只认样式赋值上下文，其余位置交给 hex / rgb / hsl 三种硬字面量。
const JS_COLOR_KEYWORD = /(\b(?:background(?:-color)?|color|border(?:-[a-z]+)?|outline(?:-color)?|fill|stroke|box-shadow|text-shadow|caret-color|accent-color|--[A-Za-z0-9-]+)\s*[:=]\s*)(['"`])([a-zA-Z]+)\2/g;
for (const { rel, text } of files) {
    const plain = text.replace(/\/\*[\s\S]*?\*\//g, (match) => match.replace(/[^\n]/g, ' '))
        .replace(/\/\/[^\n]*/g, (match) => ' '.repeat(match.length));
    scanText(rel, plain, HEX_COLOR, 'hex');
    scanText(rel, plain, FUNCTION_COLOR, 'rgb/hsl');
    for (const match of plain.matchAll(JS_COLOR_KEYWORD)) {
        const word = match[3].toLowerCase();
        if (COLOR_KEYWORDS.has(word) && !COLOR_ALLOWED.has(word)) {
            colorHits.push(`${rel}:${lineAt(plain, match.index)} 关键字 ${match[3]}`);
        }
    }
}
if (colorHits.length) {
    failures.push(['颜色字面量', `${colorHits.length} 处硬编码颜色，应改用 tokens.css 里的变量`, colorHits]);
}

// ── 汇总 ────────────────────────────────────────────────
const dynamicIds = files.flatMap(({ text }) => [...text.matchAll(/\$\(`([^`]+)`\)/g)].map((m) => m[1]));

console.log(`检查 ${files.length} 个脚本、${cssFiles.length} 个样式表、${edges} 条 import、${defined.size} 个 DOM id`);
console.log(`动态拼接的查询（不参与静态比对）：${dynamicIds.length}`);
for (const id of dynamicIds) console.log(`  \${...} ← ${id}`);

if (!failures.length) {
    console.log('通过：分层无反向依赖，导出都有外部引用，DOM id 全部对得上，颜色都走变量');
    process.exit(0);
}
for (const [title, summary, details] of failures) {
    console.log(`\n失败 · ${title}：${summary}`);
    for (const line of details) console.log(`  ${line}`);
}
process.exit(1);
