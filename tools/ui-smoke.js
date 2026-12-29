// WebUI 冒烟测试（jsdom）：支持开发者页面 + 首次成功下载弹窗（关闭 / 不再显示）
// 用法：node tools/ui-smoke.js   （依赖 devkit 的 jsdom：/home/analytical-cn/Data/devkit/env/node_modules/jsdom）
const fs = require('fs');
const path = require('path');
const { JSDOM, requestInterceptor } = require('/home/analytical-cn/Data/devkit/env/node_modules/jsdom');

const ROOT = path.resolve(__dirname, '..');
const WEB = path.join(ROOT, 'webui');
let passed = 0;
function check(cond, label) {
  if (!cond) throw new Error('ASSERT FAILED: ' + label);
  passed++;
  console.log('  ok ' + passed + ' - ' + label);
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms));

// jsdom 30：用 requestInterceptor 把 https://xd.local/* 映射到本地 webui/ 文件
const resources = {
  interceptors: [requestInterceptor((request) => {
    const u = new URL(request.url);
    if (u.hostname !== 'xd.local') return undefined;
    let rel = decodeURIComponent(u.pathname).replace(/^\/+/, '') || 'index.html';
    const buf = fs.readFileSync(path.join(WEB, rel));
    const ext = path.extname(rel);
    const type = ext === '.js' ? 'application/javascript' : ext === '.css' ? 'text/css'
      : ext === '.jpg' ? 'image/jpeg' : 'text/html';
    return new Response(buf, { status: 200, headers: { 'Content-Type': type } });
  })]
};

(async function main() {
  const html = fs.readFileSync(path.join(WEB, 'index.html'), 'utf8');
  const saveCalls = [];
  const openFileCalls = [];
  const updateCalls = { check: 0, download: 0, verify: 0 };
  let verifyOk = true;
  const updateResult = {
    current: '0.1.8-smoke', latest: '0.1.9', has_update: true, tag: 'v0.1.9', version_code: 109999,
    release_url: 'https://github.com/Analytical-CN/XDowloader/releases/tag/v0.1.9',
    apk: 'XDowloader-0.1.9.apk', size: 1799631, sha256: 'a'.repeat(64), notes: '修复若干问题',
    released_at: '2026-12-29T02:00:00+0800', repo: 'Analytical-CN/XDowloader',
    index_source: 'gh-proxy.org',
    index_url: 'https://gh-proxy.org/https://github.com/Analytical-CN/XDowloader/releases/latest/download/update.json',
    download: {
      label: 'gh-proxy.org',
      url: 'https://gh-proxy.org/https://github.com/Analytical-CN/XDowloader/releases/download/v0.1.9/XDowloader-0.1.9.apk',
      direct_url: 'https://github.com/Analytical-CN/XDowloader/releases/download/v0.1.9/XDowloader-0.1.9.apk',
      probes: []
    },
    download_error: null, checked_in_ms: 120
  };
  const win = new JSDOM(html, {
    url: 'https://xd.local/index.html',
    runScripts: 'dangerously',
    resources,
    pretendToBeVisual: true,
    beforeParse(window) {
      window.matchMedia = window.matchMedia || function () {
        return { matches: false, addEventListener() {}, removeEventListener() {} };
      };
      const settings = {
        connections: 8, max_concurrent_tasks: 3, speed_limit_kb: 0, chunk_size_kb: 0,
        github_mirror_auto: true, github_probe_timeout_ms: 6000, github_mirrors: [],
        xunlei_restore_dir: '', download_dir: ''
      };
      window.XD = {
        send(id, method, paramsJson) {
          let result = {};
          if (method === 'sys.info') {
            result = { app: 'XDowloader', author: 'Analytical_CN', version: '0.1.8-smoke', home: '/data/xd',
              dl_dir: '/sdcard/Download/XDowloader', platform: 'android', arch: 'aarch64', settings };
          } else if (method === 'download.list') {
            result = { tasks: [] };
          } else if (method === 'auth.list') {
            result = { auth: {} };
          } else if (method === 'cookies.domains') {
            result = { domains: [] };
          } else if (method === 'cookies.names') {
            result = { names: {} };
          } else if (method === 'settings.set') {
            result = Object.assign({}, settings, (JSON.parse(paramsJson || '{}').patch || {}));
          } else if (method === 'update.check') {
            updateCalls.check++;
            result = JSON.parse(JSON.stringify(updateResult));
          } else if (method === 'update.verify') {
            updateCalls.verify++;
            result = verifyOk
              ? { ok: true, actual: 'a'.repeat(64), expected: 'a'.repeat(64), verified: true }
              : { ok: false, actual: 'b'.repeat(64), expected: 'a'.repeat(64), verified: true };
          } else if (method === 'update.download') {
            updateCalls.download++;
            result = {
              task: { id: 'upd' + updateCalls.download, name: updateResult.apk, state: 'queued', total: updateResult.size, downloaded: 0,
                connections: 8, created_at: Date.now() },
              current: updateResult.current, latest: updateResult.latest, tag: updateResult.tag,
              apk: updateResult.apk, size: updateResult.size, sha256: updateResult.sha256,
              mirror: { label: updateResult.download.label, url: updateResult.download.url,
                direct_url: updateResult.download.direct_url },
              release_url: updateResult.release_url
            };
          }
          setTimeout(function () {
            window.__xdOnLine(JSON.stringify({ id, ok: true, result }));
          }, 0);
        },
        deviceInfo() {
          return JSON.stringify({ version: '0.1.8-smoke', sdk: 36, storageGranted: false,
            downloadDir: '/data/xd', coreRunning: true, coreBinary: '/data/xd/libxd-core.so' });
        },
        openStorageSettings() {},
        saveSupportQr() { saveCalls.push(1); },
        openFile(path) { openFileCalls.push(path); }
      };
    }
  });
  const window = win.window;
  const document = window.document;
  const $ = (s) => document.querySelector(s);
  const $$ = (s) => Array.from(document.querySelectorAll(s));
  const click = (el) => el.dispatchEvent(new window.MouseEvent('click', { bubbles: true }));
  const modalOpen = () => !$('#modalWrap').classList.contains('hidden');
  const pushTask = (task) => {
    window.__xdOnLine(JSON.stringify({ event: 'task.update', data: { task } }));
  };
  const baseTask = { id: 't0', name: 'demo.zip', state: 'running', total: 100, downloaded: 10,
    connections: 8, created_at: Date.now() };

  await new Promise((resolve) => {
    if (document.readyState === 'complete') resolve();
    else window.addEventListener('load', resolve);
  });
  await sleep(80);

  // ---------- 静态资源 ----------
  check(fs.existsSync(path.join(WEB, 'assets/support-wechat.jpg')), '收款码图片存在于 webui/assets/support-wechat.jpg');
  check(!!$('#page-support'), '存在支持开发者页面 #page-support');
  check(!!$('#supportEntry'), '设置页存在支持开发者入口 #supportEntry');
  check($('#supportQr').getAttribute('src') === 'assets/support-wechat.jpg', '页面收款码引用 assets/support-wechat.jpg');
  const brandSub = $('.topbar .brand-text .sub');
  check(!!brandSub && brandSub.textContent.indexOf('作者 Analytical_CN') >= 0 && brandSub.textContent.indexOf('XDowloader') < 0, '顶栏副标题注明作者 Analytical_CN');
  check($('.topbar h1').textContent === 'XDowloader', '顶栏主标题保持 XDowloader');
  check(!!$('.topbar #appVer'), '顶栏保留版本号显示位');
  check($('#modalWrap').classList.contains('hidden'), '初始无弹窗');
  check(window.localStorage.getItem('xd_support_prompt_dismissed') === null, '初始未设置「不再显示」');

  // ---------- 支持开发者页面 ----------
  click($('#supportEntry'));
  check($('#page-support').classList.contains('active'), '点击设置页入口进入支持开发者页面');
  check($$('.nav-item').find((n) => n.dataset.tab === 'settings').classList.contains('active'), '支持页保持「设置」页签高亮');
  check($('#supportPromptToggle').checked === true, '支持页开关默认开启');
  click($('#btnSaveQr'));
  check(saveCalls.length === 1, '点击「保存收款码到相册」调用原生 saveSupportQr');

  // 在支持页时下载成功不打断（用户已在支持页）
  pushTask(Object.assign({}, baseTask, { id: 'tq', name: 'quiet.bin' }));
  pushTask(Object.assign({}, baseTask, { id: 'tq', name: 'quiet.bin', state: 'done' }));
  check(!modalOpen(), '停留在支持页时成功下载不弹提示');

  // 返回设置 → 任务
  click($('#btnSupportBack'));
  check($('#page-settings').classList.contains('active'), '返回按钮回到设置页');
  check($$('.nav-item').find((n) => n.dataset.tab === 'settings').classList.contains('active'), '返回后设置页签高亮');

  // ---------- 首次成功下载弹出 ----------
  click($$('.nav-item').find((n) => n.dataset.tab === 'tasks'));
  pushTask(baseTask);
  check(!modalOpen(), '任务进行中不弹支持提示');

  pushTask(Object.assign({}, baseTask, { state: 'done', downloaded: 100 }));
  check(modalOpen(), '首次成功下载后弹出支持弹窗');
  check($('#modalTitle').textContent === '支持开发者', '弹窗标题为「支持开发者」');
  check($('#modalBody').textContent.indexOf('demo.zip') >= 0 && $('#modalBody').textContent.indexOf('下载完成') >= 0, '弹窗展示完成文件名');
  check(!!$('#supportModalQr img') && $('#supportModalQr img').getAttribute('src') === 'assets/support-wechat.jpg', '弹窗内展示收款码');
  const btns = $$('#modalFoot .btn');
  check(btns.length === 2 && btns[0].textContent === '关闭' && btns[1].textContent === '不再显示', '弹窗按钮为「关闭」与「不再显示」');

  // 再推一次 done（同一任务）不重复弹
  click(btns[0]);
  check(!modalOpen(), '点击「关闭」关闭弹窗');
  check(window.localStorage.getItem('xd_support_prompt_dismissed') === null, '「关闭」不写入不再显示');
  pushTask(Object.assign({}, baseTask, { state: 'done', downloaded: 100 }));
  check(!modalOpen(), '同一任务重复 done 事件不重复弹');

  // 第二次成功下载：关闭后再次弹出
  pushTask(Object.assign({}, baseTask, { id: 't2', name: 'second.apk' }));
  pushTask(Object.assign({}, baseTask, { id: 't2', name: 'second.apk', state: 'done', downloaded: 100 }));
  check(modalOpen(), '点「关闭」后，下一次成功下载再次弹出');
  check($('#modalBody').textContent.indexOf('second.apk') >= 0, '弹窗展示第二次成功下载的文件名');

  // 不再显示
  const btns2 = $$('#modalFoot .btn');
  click(btns2[1]);
  check(!modalOpen(), '点击「不再显示」关闭弹窗');
  check(window.localStorage.getItem('xd_support_prompt_dismissed') === '1', '「不再显示」持久化到 localStorage');

  pushTask(Object.assign({}, baseTask, { id: 't3', name: 'third.bin' }));
  pushTask(Object.assign({}, baseTask, { id: 't3', name: 'third.bin', state: 'done', downloaded: 100 }));
  check(!modalOpen(), '选择「不再显示」后再次成功下载不再弹出');

  // 弹窗内链接可跳到支持页（先在支持页重新开启提示）
  click($('#supportEntry'));
  check($('#supportPromptToggle').checked === false, '不再显示后支持页开关为关闭');
  const toggle = $('#supportPromptToggle');
  toggle.checked = true;
  toggle.dispatchEvent(new window.Event('change', { bubbles: true }));
  check(window.localStorage.getItem('xd_support_prompt_dismissed') === null, '重新开启后清除不再显示标记');
  click($('#btnSupportBack'));
  click($$('.nav-item').find((n) => n.dataset.tab === 'tasks'));
  pushTask(Object.assign({}, baseTask, { id: 't4', name: 'fourth.zip' }));
  pushTask(Object.assign({}, baseTask, { id: 't4', name: 'fourth.zip', state: 'done', downloaded: 100 }));
  check(modalOpen(), '重新开启提示后成功下载再次弹出');
  click($('#supportModalQr'));
  check(!modalOpen() && $('#page-support').classList.contains('active'), '点击弹窗收款码进入支持开发者页面');
  // 返回键（原生 onBackPressed 调用 __xdBack）
  check(window.__xdBack() === true && $('#page-settings').classList.contains('active'), '__xdBack 从支持页返回设置页');

  // ---------- 应用更新（打开时自动检查 + 横幅 + 立即更新/稍后 + 安装引导） ----------
  const waitFor = async (fn, ms) => {
    const t0 = Date.now();
    while (Date.now() - t0 < ms) { if (fn()) return true; await sleep(30); }
    return fn();
  };
  // 前面步骤耗时可能已超过 boot 的 500ms 自动检查；横幅应已出现
  check(await waitFor(() => !$('#updateBanner').classList.contains('hidden'), 2500), '打开应用后自动检查更新并显示更新横幅');
  check(updateCalls.check >= 1, 'boot 后自动调用 update.check（内置 GitHub 索引 + 镜像源）');
  check($('#updateTitle').textContent === '发现新版本 v0.1.9', '横幅标题显示新版本号');
  check($('#updateDesc').textContent.indexOf('当前 v0.1.8-smoke') >= 0 && $('#updateDesc').textContent.indexOf('镜像 gh-proxy.org') >= 0,
    '横幅说明展示当前版本与所选镜像');
  check($$('#updateBanner .banner-actions .btn').map((b) => b.textContent).join('/') === '立即更新/稍后', '横幅按钮为「立即更新」「稍后」');

  // 设置页：版本更新状态 + 手动检查
  click($('.nav-item[data-tab="settings"]'));
  check(!$('#updateBanner').classList.contains('hidden'), '切换页签后更新横幅仍显示（页面顶部全局横幅）');
  check($('#updateStatus').textContent.indexOf('发现新版本 v0.1.9') >= 0 && $('#updateStatus').textContent.indexOf('gh-proxy.org') >= 0,
    '设置页显示发现新版本与镜像来源');
  const beforeCheck = updateCalls.check;
  click($('#btnCheckUpdate'));
  await sleep(60);
  check(updateCalls.check === beforeCheck + 1, '手动点击「检查更新」再次调用 update.check');

  // 稍后：本次打开内隐藏；手动重新检查后可再次出现
  click($('#btnUpdateLater'));
  check($('#updateBanner').classList.contains('hidden'), '点击「稍后」隐藏更新横幅');
  click($('#btnCheckUpdate'));
  await sleep(60);
  check(!$('#updateBanner').classList.contains('hidden'), '手动重新检查后更新横幅再次出现');

  // 立即更新：调用 update.download（选镜像建任务）→ 跳任务页 → 指引弹窗
  click($('#btnUpdateNow'));
  await sleep(80);
  check(updateCalls.download === 1, '点击「立即更新」调用 update.download');
  check($('#page-tasks').classList.contains('active'), '开始更新后跳到任务页');
  check(modalOpen() && $('#modalTitle').textContent === '正在下载新版本' && $('#modalBody').textContent.indexOf('gh-proxy.org') >= 0,
    '弹出下载指引（说明所用镜像与下载后安装）');
  click($$('#modalFoot .btn')[0]);
  check(!modalOpen(), '点击「知道了」关闭下载指引');

  // 下载完成后先 SHA-256 校验 → 弹出安装引导（不弹支持开发者弹窗）→「立即安装」调原生 openFile
  pushTask(Object.assign({}, baseTask, { id: 'upd1', name: 'XDowloader-0.1.9.apk', state: 'running', total: 1799631, downloaded: 100 }));
  pushTask(Object.assign({}, baseTask, { id: 'upd1', name: 'XDowloader-0.1.9.apk', state: 'done', total: 1799631, downloaded: 1799631,
    file_path: '/sdcard/Download/XDowloader/XDowloader-0.1.9.apk' }));
  await sleep(80);
  check(updateCalls.verify === 1, '更新包下载完成后调用 update.verify 按发布索引 SHA-256 校验');
  check(modalOpen() && $('#modalTitle').textContent === '更新已下载', '校验通过后弹出安装引导（不弹支持弹窗）');
  check($('#modalBody').textContent.indexOf('SHA-256 校验') >= 0, '安装引导注明已通过 SHA-256 校验');
  const rbtns = $$('#modalFoot .btn');
  check(rbtns.length === 2 && rbtns[0].textContent === '稍后' && rbtns[1].textContent === '立即安装', '安装引导按钮为「稍后」「立即安装」');
  click(rbtns[1]);
  await sleep(40);
  check(openFileCalls.length === 1 && openFileCalls[0] === '/sdcard/Download/XDowloader/XDowloader-0.1.9.apk', '点击「立即安装」调用 XD.openFile 打开安装包');

  // 校验失败：阻止安装，只提供「关闭」
  verifyOk = false;
  click($('#btnCheckUpdate'));
  await sleep(60);
  check(!$('#updateBanner').classList.contains('hidden'), '校验失败场景：重新检查后横幅再次出现');
  click($('#btnUpdateNow'));
  await sleep(80);
  click($$('#modalFoot .btn')[0]);
  pushTask(Object.assign({}, baseTask, { id: 'upd2', name: 'XDowloader-0.1.9.apk', state: 'running', total: 1799631, downloaded: 100 }));
  pushTask(Object.assign({}, baseTask, { id: 'upd2', name: 'XDowloader-0.1.9.apk', state: 'done', total: 1799631, downloaded: 1799631,
    file_path: '/sdcard/Download/XDowloader/XDowloader-0.1.9.apk' }));
  await sleep(80);
  check(modalOpen() && $('#modalTitle').textContent === '安装包校验失败', 'SHA-256 不一致时弹出「安装包校验失败」');
  const fbtns = $$('#modalFoot .btn');
  check(fbtns.length === 1 && fbtns[0].textContent === '关闭', '校验失败弹窗不提供安装按钮');
  click(fbtns[0]);
  check(openFileCalls.length === 1, '校验失败时不调用 XD.openFile（阻止安装异常包）');

  console.log('UI smoke: ' + passed + ' checks passed');
  window.close();
  process.exit(0);
})().catch((e) => { console.error(e); process.exit(1); });
