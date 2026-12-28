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
        saveSupportQr() { saveCalls.push(1); }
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

  console.log('UI smoke: ' + passed + ' checks passed');
  window.close();
  process.exit(0);
})().catch((e) => { console.error(e); process.exit(1); });
