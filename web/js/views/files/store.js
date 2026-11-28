// 文件视图的共享状态与常量。
//
// 各模块只读写这一个对象；行内动作由 index.js 在装配时填进 rowActions，
// 这样浏览层不需要 import 传输层与操作层，模块之间保持单向依赖。

export const store = {
    /// 当前目录、上一级、写权限与根目录清单。
    current: '',
    upTarget: null,
    writable: false,
    roots: [],
    /// 最近一次渲染的条目表与当前预览的文件；dirty 标记编辑器有未保存的改动。
    entries: [],
    selected: null,
    dirty: false,
    /// 请求序号：目录切换与预览读取互相作废，晚到的响应不覆盖新状态。
    seq: 0,
    loaded: false,
    /// 剪贴板：只记来源与来源节点，粘贴时才决定走本机改名还是跨节点搬运。
    clipboard: null,
    /// 当前正在跑的传输；同一时刻只展示一行进度。
    transfer: null,
};

/// 剪贴板与未完成上传在 sessionStorage 里的键。
export const CLIP_KEY = 'gugu_fs_clipboard';
export const RESUME_KEY = 'gugu_resume_upload';

/// 超过这个字节数改为分片上传，单片大小相同。
export const CHUNK = 8 * 1024 * 1024;
/// 分片失败后的重试次数：每次重试都从服务端记录的偏移接着传。
export const RETRY = 3;

/// 行内动作表：键与按钮的 data-act 一致，实现由 index.js 装配。
export const rowActions = {
    open: () => {},
    download: () => {},
    extract: () => {},
    cut: () => {},
    rename: () => {},
    copy: () => {},
    remove: () => {},
};

/// 跨模块回调：写权限变化后刷新剪贴条，实现由 index.js 装配。
export const hooks = {
    afterModeChange: () => {},
};
