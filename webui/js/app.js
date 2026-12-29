/* ==========================================================================
   XDowloader WebUI 逻辑
   - 与原生桥（window.XD）通过 JSONL 协议通信：call(method, params) → Promise
   - 原生 → 前端：window.__xdOnLine(line) 回传应答/事件；window.__xdOnEvent 通知原生事件
   - 桌面浏览器直接打开时：未连接核心，仅预览界面
   ========================================================================== */
(function () {
  'use strict';

  /* ============================ 基础工具 ============================ */

  var hasNative = typeof window.XD !== 'undefined' && window.XD !== null;
  var $ = function (sel, root) { return (root || document).querySelector(sel); };
  var $$ = function (sel, root) { return Array.prototype.slice.call((root || document).querySelectorAll(sel)); };

  function esc(s) {
    return String(s == null ? '' : s)
      .replace(/&/g, '&amp;').replace(/</g, '&lt;').replace(/>/g, '&gt;')
      .replace(/"/g, '&quot;').replace(/'/g, '&#39;');
  }

  function icon(name, cls) {
    return '<svg class="ic' + (cls ? ' ' + cls : '') + '"><use href="#i-' + name + '"></use></svg>';
  }

  function fmtSize(n) {
    n = Number(n) || 0;
    if (n < 1024) return n + ' B';
    var units = ['KB', 'MB', 'GB', 'TB'];
    var v = n / 1024, i = 0;
    while (v >= 1024 && i < units.length - 1) { v /= 1024; i++; }
    return (v >= 100 ? v.toFixed(0) : v >= 10 ? v.toFixed(1) : v.toFixed(2)) + ' ' + units[i];
  }

  function fmtSpeed(bps) { return fmtSize(bps) + '/s'; }

  function fmtEta(sec) {
    sec = Math.max(0, Math.floor(Number(sec) || 0));
    if (!sec) return '';
    var h = Math.floor(sec / 3600), m = Math.floor((sec % 3600) / 60), s = sec % 60;
    if (h > 0) return h + ':' + String(m).padStart(2, '0') + ':' + String(s).padStart(2, '0');
    return m + ':' + String(s).padStart(2, '0');
  }

  function fmtDate(ms) {
    if (!ms) return '';
    var d = new Date(ms);
    var p = function (x) { return String(x).padStart(2, '0'); };
    return (d.getMonth() + 1) + '/' + d.getDate() + ' ' + p(d.getHours()) + ':' + p(d.getMinutes());
  }

  function copyText(text) {
    try {
      if (navigator.clipboard && navigator.clipboard.writeText) {
        navigator.clipboard.writeText(text).then(function () { toast('已复制', 'ok'); }, function () { fallbackCopy(text); });
        return;
      }
    } catch (e) { /* fall through */ }
    fallbackCopy(text);
  }

  function fallbackCopy(text) {
    try {
      var ta = document.createElement('textarea');
      ta.value = text;
      ta.style.position = 'fixed'; ta.style.opacity = '0';
      document.body.appendChild(ta);
      ta.select();
      var ok = document.execCommand('copy');
      document.body.removeChild(ta);
      toast(ok ? '已复制' : '复制失败，请长按选择', ok ? 'ok' : 'err');
    } catch (e) { toast('复制失败', 'err'); }
  }

  /* ============================ 核心通信 ============================ */

  var seq = 0;
  var pending = new Map();

  function call(method, params, opts) {
    return new Promise(function (resolve, reject) {
      if (!hasNative) {
        reject({ code: 'no_bridge', message: '当前未连接核心（请在 XDowloader APK 内使用）' });
        return;
      }
      var id = 'r' + (++seq) + '_' + Date.now();
      var timeout = (opts && opts.timeout) || 120000;
      var timer = setTimeout(function () {
        if (pending.has(id)) { pending.delete(id); reject({ code: 'timeout', message: '请求超时：' + method }); }
      }, timeout);
      pending.set(id, {
        resolve: function (v) { clearTimeout(timer); resolve(v); },
        reject: function (e) { clearTimeout(timer); reject(e); }
      });
      try {
        window.XD.send(id, method, JSON.stringify(params || {}));
      } catch (e) {
        clearTimeout(timer); pending.delete(id);
        reject({ code: 'bridge', message: String(e) });
      }
    });
  }

  function errMsg(e) {
    if (!e) return '未知错误';
    if (typeof e === 'string') return e;
    if (e.message) return e.message;
    return String(e);
  }

  function handleEvent(name, data) {
    if (name === 'task.update' && data && data.task) {
      var tk = data.task;
      var prevTask = state.tasks.get(tk.id);
      upsertTask(tk);
      // 下载由非完成态转为完成态：视为一次成功下载（首次会在 maybeShowSupportPrompt 里弹支持提示）
      if (tk.state === 'done' && (!prevTask || prevTask.state !== 'done')) onDownloadSuccess(tk);
    } else if (name === 'task.removed' && data) {
      removeTaskCard(data.id);
    } else if (name === 'auth.changed') {
      refreshAuth();
    } else if (name === 'settings.changed' && data) {
      state.settings = data;
      if (state.tab === 'settings') renderSettings();
    }
  }

  window.__xdOnLine = function (line) {
    var msg;
    try { msg = JSON.parse(line); } catch (e) { return; }
    if (msg && msg.id && pending.has(msg.id)) {
      var p = pending.get(msg.id);
      pending.delete(msg.id);
      if (msg.ok) p.resolve(msg.result);
      else p.reject(msg.error || { code: 'error', message: '未知错误' });
      return;
    }
    if (msg && msg.event) handleEvent(msg.event, msg.data);
  };

  window.__xdOnEvent = function (name, data) {
    if (name === 'login.refreshed') {
      var r = null;
      try { r = typeof data === 'string' ? JSON.parse(data) : data; } catch (e) { r = null; }
      if (pendingRefresh && r && pendingRefresh.pan === r.pan) pendingRefresh.settle(!!r.ok);
      refreshAuth();
    } else if (name === 'login.finished') {
      // 核心侧已同步写入（cookies.import / auth.set 同步应答后才返回），这里再补两次延迟刷新兜底
      refreshAuth();
      setTimeout(refreshAuth, 500);
      setTimeout(refreshAuth, 1500);
      toast('已刷新登录状态', 'ok');
    } else if (name === 'app.resume') {
      try {
        var d = typeof data === 'string' ? JSON.parse(data) : data;
        if (d) { state.device = d; renderStorage(); }
      } catch (e) { /* ignore */ }
      refreshAuth();
    } else if (name === 'core.exit') {
      toast('核心进程退出，正在自动重启…', 'err');
    } else if (name === 'core.restarted') {
      toast('核心已重启', 'ok');
      boot();
    }
  };

  window.__xdOnShare = function (text) {
    switchTab('add');
    var input = $('#urlInput');
    if (input) input.value = text || '';
    toast('已填入分享链接');
  };

  window.__xdBack = function () {
    if (!$('#modalWrap').classList.contains('hidden')) { closeModal(); return true; }
    if (state.tab === 'support') { switchTab('settings'); return true; }
    if (state.tab !== 'tasks') { switchTab('tasks'); return true; }
    return false;
  };

  /* ============================ 全局状态 ============================ */

  var state = {
    info: null,
    settings: {},
    tasks: new Map(),
    auth: {},
    domains: [],
    cookieNames: {},
    device: null,
    tab: 'tasks',
    filter: 'all',
    busy: false,
    supportShownFor: null,  // 已弹过支持提示的任务 id（同一任务只弹一次）
    updateInfo: null,       // update.check 结果
    updateChecking: false,
    updateError: '',
    updateDismissed: '',    // 本次打开内点过「稍后」的版本（仅内存，下次打开重新检查提示）
    updateApk: '',          // 正在下载的更新包文件名（用于完成后的安装引导）
    updateLatest: '',       // 正在下载的更新版本号
    updateSha: '',          // 更新包 SHA-256（下载完成后校验）
    context: null   // 新建页解析上下文
  };
  var taskEls = new Map();
  // 静默登录态刷新：每个网盘最近一次成功刷新的时间戳 + 进行中的刷新
  var lastLoginRefresh = {};
  var pendingRefresh = null;

  var PANS = [
    { id: 'quark', label: '夸克网盘', badge: 'Q', cls: 'quark', url: 'https://pan.quark.cn/', desc: '多数文件匿名可取直链；登录后更稳定', field: 'cookie', fhint: '可选：粘贴浏览器 Cookie' },
    { id: 'baidu', label: '百度网盘', badge: '百', cls: 'baidu', url: 'https://pan.baidu.com/', desc: '直链需要登录 Cookie（BDUSS/STOKEN），请先网页登录', field: 'cookie', fhint: 'BDUSS=...; STOKEN=...' },
    { id: 'uc', label: 'UC 网盘', badge: 'U', cls: 'uc', url: 'https://drive.uc.cn/', desc: '直链需要登录 Cookie；游客仅支持单图', field: 'cookie', fhint: '粘贴 drive.uc.cn 登录后的 Cookie' },
    { id: '123', label: '123 云盘', badge: '123', cls: 'pan123', url: 'https://www.123pan.com/', desc: '列表匿名可读；受限分享/大文件下载需登录 Authorization', field: 'authorization', fhint: 'authorization 或 token（无需重复 Bearer）' },
    { id: 'xunlei', label: '迅雷云盘', badge: '迅', cls: 'xunlei', url: 'https://pan.xunlei.com/', desc: '分享列表匿名可读；直链需登录态 Authorization（转存后取链）', field: 'authorization', fhint: 'Bearer 令牌（可带或不带 Bearer 前缀）' },
    { id: 'lanzou', label: '蓝奏云', badge: '蓝', cls: 'lanzou', url: 'https://www.lanzoui.com/', desc: '单文件分享全流程匿名可用，无需登录', field: 'cookie', fhint: '可选' },
    { id: 'ilanzou', label: '蓝奏优享', badge: '优', cls: 'ilanzou', url: 'https://www.ilanzou.com/', desc: '匿名列表与直链均可用，无需登录', field: 'cookie', fhint: '可选' }
  ];

  function panMeta(id) {
    for (var i = 0; i < PANS.length; i++) if (PANS[i].id === id) return PANS[i];
    return { id: id, label: id, badge: (id || '?').slice(0, 2).toUpperCase(), cls: 'gray', desc: '', url: '' };
  }

  var PAN_DOMAINS = { quark: 'quark.cn', baidu: 'baidu.com', uc: 'uc.cn', '123': '123pan.com', xunlei: 'xunlei.com', lanzou: 'lanzou.com', ilanzou: 'ilanzou.com' };

  /* ============================ 主题 ============================ */

  function currentThemePref() {
    try { return localStorage.getItem('xd_theme') || 'auto'; } catch (e) { return 'auto'; }
  }

  function applyTheme() {
    var pref = currentThemePref();
    var dark = pref === 'dark' || (pref === 'auto' && window.matchMedia && matchMedia('(prefers-color-scheme: dark)').matches);
    document.documentElement.setAttribute('data-theme', dark ? 'dark' : 'light');
    document.documentElement.setAttribute('data-theme-pref', pref);
    var use = $('#themeBtn use');
    if (use) use.setAttribute('href', dark ? '#i-sun' : '#i-moon');
  }

  function toggleTheme() {
    var dark = document.documentElement.getAttribute('data-theme') === 'dark';
    try { localStorage.setItem('xd_theme', dark ? 'light' : 'dark'); } catch (e) { /* ignore */ }
    applyTheme();
    toast(dark ? '已切换到浅色主题' : '已切换到深色主题');
  }

  /* ============================ Toast / Modal ============================ */

  function toast(msg, kind) {
    var wrap = $('#toastWrap');
    if (!wrap) return;
    var el = document.createElement('div');
    el.className = 'toast' + (kind ? ' ' + kind : '');
    el.textContent = msg;
    wrap.appendChild(el);
    setTimeout(function () {
      el.classList.add('out');
      setTimeout(function () { if (el.parentNode) el.parentNode.removeChild(el); }, 220);
    }, 2800);
  }

  function showModal(title, bodyHtml, buttons) {
    $('#modalTitle').textContent = title || '提示';
    $('#modalBody').innerHTML = bodyHtml || '';
    var foot = $('#modalFoot');
    foot.innerHTML = '';
    (buttons || [{ label: '知道了', cls: 'primary', action: closeModal }]).forEach(function (b) {
      var btn = document.createElement('button');
      btn.className = 'btn ' + (b.cls || 'ghost') + ' sm';
      btn.textContent = b.label;
      btn.addEventListener('click', function () {
        if (b.action) b.action();
        if (b.close !== false && b.action !== closeModal) closeModal();
      });
      foot.appendChild(btn);
    });
    $('#modalWrap').classList.remove('hidden');
  }

  function closeModal() { $('#modalWrap').classList.add('hidden'); }

  function confirmModal(title, message, okLabel, onOk) {
    showModal(title, '<p>' + esc(message) + '</p>', [
      { label: '取消', cls: 'ghost', action: function () { closeModal(); } },
      { label: okLabel || '确定', cls: 'primary', action: function () { closeModal(); onOk(); } }
    ]);
  }

  /* ============================ 支持开发者 ============================ */

  var SUPPORT_DISMISS_KEY = 'xd_support_prompt_dismissed';

  function supportDismissed() {
    try { return localStorage.getItem(SUPPORT_DISMISS_KEY) === '1'; } catch (e) { return false; }
  }

  function setSupportDismissed(v) {
    try {
      if (v) localStorage.setItem(SUPPORT_DISMISS_KEY, '1');
      else localStorage.removeItem(SUPPORT_DISMISS_KEY);
    } catch (e) { /* ignore */ }
    renderSupport();
  }

  function renderSupport() {
    var t = $('#supportPromptToggle');
    if (t) t.checked = !supportDismissed();
  }

  function openSupportPage() {
    closeModal();
    switchTab('support');
  }

  // 成功下载（任务转为 done）：首次弹支持弹窗，提供「关闭」/「不再显示」。
  // 「关闭」只关本次，后续成功下载仍会提醒；「不再显示」持久化，之后永不再弹。
  function maybeShowSupportPrompt(task) {
    if (!hasNative) return;
    if (supportDismissed()) return;
    if (state.tab === 'support') return;
    if (!task || (state.supportShownFor && state.supportShownFor === task.id)) return;
    var wrap = $('#modalWrap');
    if (wrap && !wrap.classList.contains('hidden')) return; // 不打断用户正在看的弹窗
    state.supportShownFor = task.id;
    var name = task.name || '文件';
    var body =
      '<div class="support-modal">' +
        '<p class="support-modal-lead">「' + esc(name) + '」下载完成</p>' +
        '<div class="support-modal-qr" id="supportModalQr" role="button" tabindex="0" aria-label="查看支持开发者页面">' +
          '<img src="assets/support-wechat.jpg" alt="推荐使用微信支付 · 扫码支持开发者">' +
        '</div>' +
        '<p class="support-modal-tip">XDowloader 完全免费，如果它帮到了你，欢迎扫码支持开发者。<br>' +
          '<span class="support-modal-link" id="supportModalLink">查看支持开发者页面</span></p>' +
      '</div>';
    showModal('支持开发者', body, [
      { label: '关闭', cls: 'primary', action: function () { closeModal(); } },
      { label: '不再显示', cls: 'ghost', action: function () { setSupportDismissed(true); closeModal(); toast('已关闭支持提示，不再显示'); } }
    ]);
    var qr = $('#supportModalQr'), link = $('#supportModalLink');
    if (qr) qr.addEventListener('click', openSupportPage);
    if (link) link.addEventListener('click', openSupportPage);
  }

  function onDownloadSuccess(task) {
    // 更新包下载完成：弹出安装引导，不弹支持提示
    if (task && task.file_path && state.updateApk && task.name === state.updateApk) {
      verifyUpdatePackage(task);
      return;
    }
    maybeShowSupportPrompt(task);
  }

  /* ============================ 应用更新（内置 GitHub 索引 + 镜像源） ============================ */

  function updateSettingsStatus() {
    var el = $('#updateStatus');
    if (!el) return;
    var u = state.updateInfo;
    if (state.updateChecking) {
      el.textContent = '正在通过镜像源检查更新…';
    } else if (u && u.has_update) {
      var mirror = u.download && u.download.label ? ' · 镜像 ' + u.download.label : '';
      el.textContent = '发现新版本 v' + u.latest + '（当前 v' + u.current + mirror + '）';
    } else if (u && u.latest) {
      el.textContent = '已是最新版本（当前 v' + u.current + '，索引来源 ' + (u.index_source || 'GitHub') + '）';
    } else if (state.updateError) {
      el.textContent = '检查更新失败：' + state.updateError;
    } else {
      el.textContent = '打开应用时自动检查更新';
    }
  }

  function renderUpdateBanner() {
    var banner = $('#updateBanner');
    if (!banner) return;
    var u = state.updateInfo;
    var show = !!(u && u.has_update && state.updateDismissed !== u.latest);
    banner.classList.toggle('hidden', !show);
    if (show) {
      $('#updateTitle').textContent = '发现新版本 v' + u.latest;
      var parts = ['当前 v' + u.current];
      if (u.download && u.download.label) parts.push('镜像 ' + u.download.label);
      if (u.size > 0) parts.push(fmtSize(u.size));
      if (!u.download && u.download_error) parts.push('镜像暂不可用');
      $('#updateDesc').textContent = parts.join(' · ');
      var btn = $('#btnUpdateNow');
      if (btn) { btn.disabled = false; btn.textContent = '立即更新'; }
    }
    updateSettingsStatus();
  }

  // 检查更新：每次打开 APK 在 boot 后自动调用一次；设置页「检查更新」手动调用（manual=true 给 Toast 反馈）
  function checkUpdate(manual) {
    if (!hasNative) { if (manual) toast('未连接核心', 'err'); return Promise.resolve(null); }
    if (state.updateChecking) return Promise.resolve(null);
    state.updateChecking = true;
    state.updateError = '';
    var checkBtn = $('#btnCheckUpdate');
    if (checkBtn) checkBtn.disabled = true;
    updateSettingsStatus();
    return call('update.check', {}, { timeout: 30000 }).then(function (r) {
      state.updateChecking = false;
      state.updateError = '';
      state.updateInfo = r || null;
      if (r && r.has_update && state.updateDismissed === r.latest) state.updateDismissed = '';
      renderUpdateBanner();
      if (manual) toast(r && r.has_update ? ('发现新版本 v' + r.latest) : '已是最新版本', r && r.has_update ? 'ok' : undefined);
      return r;
    }).catch(function (e) {
      state.updateChecking = false;
      state.updateError = errMsg(e);
      updateSettingsStatus();
      if (manual) toast('检查更新失败：' + errMsg(e), 'err');
      return null;
    }).then(function (r) {
      var b = $('#btnCheckUpdate');
      if (b) b.disabled = false;
      return r;
    });
  }

  function startUpdate() {
    if (!hasNative) { toast('请在 XDowloader APK 内检查更新', 'err'); return; }
    var btn = $('#btnUpdateNow');
    if (btn) { btn.disabled = true; btn.textContent = '准备中…'; }
    call('update.download', {}, { timeout: 60000 }).then(function (r) {
      if (r && r.task) upsertTask(r.task);
      state.updateApk = (r && r.apk) || '';
      state.updateLatest = (r && r.latest) || '';
      state.updateSha = (r && r.sha256) || '';
      state.updateDismissed = (r && r.latest) || '';
      state.updateInfo = null;
      renderUpdateBanner();
      switchTab('tasks');
      var label = (r && r.mirror && r.mirror.label) || '镜像';
      toast('已通过镜像 ' + label + ' 开始下载 v' + ((r && r.latest) || ''), 'ok');
      showModal('正在下载新版本', '<p>已通过镜像 <b>' + esc(label) + '</b> 开始下载 <b>v' + esc((r && r.latest) || '') + '</b>（' + esc(fmtSize((r && r.size) || 0)) + '）。</p><p>下载完成后在任务卡片点「打开」，按系统提示安装即可。</p>', [
        { label: '知道了', cls: 'primary', action: closeModal }
      ]);
    }).catch(function (e) {
      if (btn) { btn.disabled = false; btn.textContent = '立即更新'; }
      toast('开始更新失败：' + errMsg(e), 'err');
    });
  }

  // 更新包下载完成后：先按发布索引里的 SHA-256 校验，通过才提供「立即安装」
  function verifyUpdatePackage(task) {
    var sha = state.updateSha || '';
    if (!hasNative || !sha) { showUpdateReady(task, false); return; }
    toast('正在校验安装包…');
    call('update.verify', { path: task.file_path, sha256: sha }, { timeout: 30000 }).then(function (r) {
      if (r && r.ok) showUpdateReady(task, r.verified !== false);
      else showUpdateFailed(r);
    }).catch(function (e) {
      showUpdateFailed({ actual: '', expected: sha, error: errMsg(e) });
    });
  }

  function showUpdateFailed(r) {
    var detail = '';
    if (r && r.actual) detail = '<p class="support-modal-tip">实际 SHA-256：<code>' + esc(String(r.actual).slice(0, 16)) + '…</code><br>期望 SHA-256：<code>' + esc(String(r.expected || '').slice(0, 16)) + '…</code></p>';
    else if (r && r.error) detail = '<p class="support-modal-tip">' + esc(r.error) + '</p>';
    showModal('安装包校验失败', '<div class="support-modal"><p class="support-modal-lead">下载的安装包与发布索引不一致</p><p class="support-modal-tip">可能镜像返回了异常内容，已阻止安装。请在任务列表删除该任务后重新检查更新。</p>' + detail + '</div>', [
      { label: '关闭', cls: 'primary', action: function () { closeModal(); } }
    ]);
  }

  function showUpdateReady(task, verified) {
    var ver = state.updateLatest ? ('v' + state.updateLatest) : '新版本';
    var tip = verified === false
      ? '点击「立即安装」将打开系统安装界面，请按提示完成安装。'
      : '已通过 SHA-256 校验。点击「立即安装」将打开系统安装界面，请按提示完成安装。';
    showModal('更新已下载', '<div class="support-modal"><p class="support-modal-lead">' + esc(ver) + ' 安装包下载完成</p><p class="support-modal-tip">' + esc(tip) + '</p></div>', [
      { label: '稍后', cls: 'ghost', action: function () { closeModal(); } },
      { label: '立即安装', cls: 'primary', action: function () {
        closeModal();
        try {
          if (window.XD && window.XD.openFile) window.XD.openFile(task.file_path);
          else toast('请在 XDowloader APK 内安装', 'err');
        } catch (e) { toast('无法打开安装包：' + errMsg(e), 'err'); }
      } }
    ]);
  }

  /* ============================ 导航 ============================ */

  function switchTab(tab) {
    state.tab = tab;
    $$('.page').forEach(function (p) { p.classList.toggle('active', p.id === 'page-' + tab); });
    var navTab = tab === 'support' ? 'settings' : tab;
    $$('.nav-item').forEach(function (n) { n.classList.toggle('active', n.dataset.tab === navTab); });
    if (tab === 'auth') refreshAuth();
    if (tab === 'settings' || tab === 'support') { renderSettings(); renderSupport(); }
    if (tab === 'tasks') renderTasks();
    try { window.scrollTo({ top: 0, behavior: 'smooth' }); } catch (e) { window.scrollTo(0, 0); }
  }

  /* ============================ 任务 ============================ */

  function stateLabel(s) {
    return { queued: '排队中', running: '下载中', paused: '已暂停', done: '已完成', error: '失败' }[s] || s;
  }

  function stateIcon(s) {
    return { queued: 'clock', running: 'download', paused: 'pause', done: 'check', error: 'x' }[s] || 'file';
  }

  function taskMatchesFilter(t) {
    if (state.filter === 'all') return true;
    if (state.filter === 'active') return t.state === 'running' || t.state === 'queued';
    if (state.filter === 'done') return t.state === 'done';
    if (state.filter === 'failed') return t.state === 'error';
    return true;
  }

  function taskCardInner(t) {
    var pct = t.total > 0 ? Math.min(100, (t.downloaded / t.total) * 100) : (t.state === 'done' ? 100 : 0);
    var sub = [];
    if (t.source_kind) sub.push('<span class="badge">' + esc(panMeta(t.source_kind).label) + '</span>');
    else sub.push('<span class="badge gray">直链</span>');
    sub.push('<span>' + t.connections + ' 连接</span>');
    if (t.created_at) sub.push('<span class="sep">·</span><span>' + esc(fmtDate(t.created_at)) + '</span>');
    if (t.speed_limit_kb) sub.push('<span class="sep">·</span><span>限速 ' + t.speed_limit_kb + ' KB/s</span>');

    var nums = [];
    if (t.state === 'done') {
      nums.push('<b>' + fmtSize(t.total) + '</b>');
    } else if (t.total > 0) {
      nums.push('<b>' + fmtSize(t.downloaded) + '</b> / ' + fmtSize(t.total) + ' · ' + pct.toFixed(pct >= 10 ? 0 : 1) + '%');
    } else {
      nums.push('<b>' + fmtSize(t.downloaded) + '</b>');
    }
    if (t.state === 'running') {
      // 下到过数据后速度暂时为 0 是正常的（分片收尾/换连接/上游临时卡顿），显示 0 B/s 而不是闪烁的“连接中…”
      nums.push('<span class="speed">' + (t.speed > 0 ? fmtSpeed(t.speed) : (t.downloaded > 0 ? '0 B/s' : '连接中…')) + '</span>');
      if (t.eta > 0) nums.push('<span>· 剩余 ' + fmtEta(t.eta) + '</span>');
    } else if (t.state === 'paused') {
      nums.push('<span>· 已暂停</span>');
    } else if (t.state === 'queued') {
      nums.push('<span>· 等待空闲槽位</span>');
    }

    var acts = [];
    if (t.state === 'running' || t.state === 'queued') {
      acts.push('<button class="icon-action" data-act="pause" title="暂停">' + icon('pause') + '</button>');
      acts.push('<button class="icon-action danger" data-act="cancel" title="取消并删除临时文件">' + icon('x') + '</button>');
    } else if (t.state === 'paused' || t.state === 'error') {
      acts.push('<button class="icon-action" data-act="resume" title="继续下载">' + icon('play') + '</button>');
      acts.push('<button class="icon-action danger" data-act="remove" title="移除任务">' + icon('trash') + '</button>');
    } else if (t.state === 'done') {
      if (t.file_path) acts.push('<button class="btn primary xs" data-act="open">' + icon('file') + '打开</button>');
      acts.push('<button class="icon-action" data-act="info" title="文件位置">' + icon('folder') + '</button>');
      if (t.file_path) acts.push('<button class="icon-action danger" data-act="delete_file" title="删除已下载的文件">' + icon('trash') + '</button>');
      acts.push('<button class="icon-action" data-act="remove" title="仅移除记录（保留文件）">' + icon('x') + '</button>');
    }

    var msgHtml = '';
    if (t.state === 'error' && t.error) {
      msgHtml = '<div class="task-msg err">' + esc(t.error) + '</div>';
    } else if (t.state === 'done' && t.file_path) {
      msgHtml = '<div class="task-msg path" data-copy="' + esc(t.file_path) + '">' + esc(t.file_path) + '</div>';
    } else if (t.message) {
      msgHtml = '<div class="task-msg">' + esc(t.message) + '</div>';
    }

    var pillCls = t.state === 'error' ? 'error' : t.state;
    return '' +
      '<div class="task-head">' +
        '<div class="task-badge">' + icon(stateIcon(t.state)) + '</div>' +
        '<div class="task-main">' +
          '<h3 class="task-title">' + esc(t.name || '未命名任务') + '</h3>' +
          '<div class="task-sub">' + sub.join('') + '</div>' +
        '</div>' +
        '<span class="pill ' + pillCls + '">' + stateLabel(t.state) + '</span>' +
      '</div>' +
      '<div class="progress"><div class="bar" style="width:' + pct.toFixed(2) + '%"></div></div>' +
      '<div class="task-foot">' +
        '<div class="task-nums">' + nums.join(' ') + '</div>' +
        '<div class="task-actions">' + acts.join('') + '</div>' +
      '</div>' + msgHtml;
  }

  function upsertTask(t) {
    var existing = state.tasks.get(t.id);
    state.tasks.set(t.id, t);
    if (state.tab !== 'tasks') { updateStats(); return; }
    var el = taskEls.get(t.id);
    if (!el) {
      el = document.createElement('div');
      el.className = 'task-card';
      el.dataset.id = t.id;
      taskEls.set(t.id, el);
      $('#taskList').appendChild(el);
    }
    el.className = 'task-card state-' + t.state;
    // 保留滚动/焦点无关：直接更新内部 HTML 与可见性
    el.innerHTML = taskCardInner(t);
    el.classList.toggle('hidden', !taskMatchesFilter(t));
    // 新任务按创建时间倒序插入
    if (!existing || !el.dataset.placed) {
      el.dataset.placed = '1';
      var cards = Array.prototype.slice.call($('#taskList').children).filter(function (n) { return n !== el; });
      var placed = false;
      for (var i = 0; i < cards.length; i++) {
        var other = state.tasks.get(cards[i].dataset.id);
        if (other && (other.created_at || 0) < (t.created_at || 0)) {
          $('#taskList').insertBefore(el, cards[i]);
          placed = true;
          break;
        }
      }
      if (!placed) $('#taskList').appendChild(el);
    }
    refreshEmptyState();
    updateStats();
  }

  function refreshEmptyState() {
    var visible = 0;
    taskEls.forEach(function (el) { if (!el.classList.contains('hidden')) visible++; });
    var empty = $('#taskEmpty');
    if (state.tasks.size === 0) {
      empty.classList.remove('hidden');
      empty.querySelector('h3').textContent = '还没有下载任务';
      empty.querySelector('p').textContent = '到「新建」粘贴网盘分享链接、GitHub 资源地址或直链开始下载。';
    } else if (visible === 0) {
      empty.classList.remove('hidden');
      empty.querySelector('h3').textContent = '没有符合条件的任务';
      empty.querySelector('p').textContent = '切换上方筛选看看其他状态的任务。';
    } else {
      empty.classList.add('hidden');
    }
  }

  function renderTasks() {
    var list = $('#taskList');
    list.innerHTML = '';
    taskEls.clear();
    var arr = Array.from(state.tasks.values()).sort(function (a, b) { return (b.created_at || 0) - (a.created_at || 0); });
    arr.forEach(function (t) { upsertTask(t); });
    refreshEmptyState();
    updateStats();
  }

  function updateStats() {
    var active = 0, done = 0, speed = 0;
    state.tasks.forEach(function (t) {
      if (t.state === 'running') { active++; speed += (t.speed || 0); }
      if (t.state === 'queued') active++;
      if (t.state === 'done') done++;
    });
    $('#statActive').textContent = String(active);
    $('#statSpeed').textContent = fmtSpeed(speed);
    $('#statDone').textContent = String(done);
  }

  function removeTaskCard(id) {
    var el = taskEls.get(id);
    state.tasks.delete(id);
    if (!el) { refreshEmptyState(); updateStats(); return; }
    el.classList.add('removing');
    setTimeout(function () {
      if (el.parentNode) el.parentNode.removeChild(el);
      taskEls.delete(id);
      refreshEmptyState();
      updateStats();
    }, 200);
  }

  function handleTaskAction(id, act) {
    var t = state.tasks.get(id);
    if (!t) return;
    if (act === 'pause') {
      call('download.pause', { id: id }).catch(function (e) { toast(errMsg(e), 'err'); });
    } else if (act === 'resume') {
      call('download.resume', { id: id }).then(function () { toast('已开始下载'); }).catch(function (e) { toast(errMsg(e), 'err'); });
    } else if (act === 'cancel') {
      confirmModal('取消下载', '将停止下载并删除未完成的临时文件，确定取消「' + t.name + '」？', '取消下载', function () {
        call('download.cancel', { id: id }).catch(function (e) { toast(errMsg(e), 'err'); });
      });
    } else if (act === 'open') {
      var fp = t.file_path || '';
      if (!fp) { toast('没有可打开的文件', 'err'); return; }
      if (!hasNative || !window.XD || !window.XD.openFile) { toast('用其他应用打开需要在 XDowloader APK 中使用', 'err'); return; }
      try {
        window.XD.openFile(fp);
      } catch (e) {
        toast('无法打开文件：' + errMsg(e), 'err');
      }
    } else if (act === 'delete_file') {
      confirmModal('删除文件', '将永久删除已下载的文件「' + (t.name || '') + '」并移除任务记录，不可恢复。', '删除', function () {
        call('download.remove', { id: id, delete_file: true }).then(function () {
          removeTaskCard(id);
          toast('已删除文件', 'ok');
        }).catch(function (e) {
          toast('删除失败：' + errMsg(e), 'err');
        });
      });
    } else if (act === 'remove') {
      var isDone = t.state === 'done';
      confirmModal(isDone ? '移除记录' : '移除任务', isDone ? '只移除任务记录，已下载的文件会保留。' : '将移除任务记录并删除临时文件。', '移除', function () {
        call('download.remove', { id: id, delete_file: false }).catch(function (e) { toast(errMsg(e), 'err'); });
      });
    } else if (act === 'info') {
      var path = t.file_path || '';
      showModal('文件位置',
        '<p>文件已保存到：</p><div class="path-box">' + esc(path) + '</div>',
        [
          { label: '复制路径', cls: 'ghost', action: function () { copyText(path); closeModal(); } },
          { label: '关闭', cls: 'primary', action: closeModal }
        ]);
    }
  }

  function refreshTasks() {
    return call('download.list', {}).then(function (r) {
      state.tasks.clear();
      (r.tasks || []).forEach(function (t) { state.tasks.set(t.id, t); });
      renderTasks();
    }).catch(function (e) {
      toast('读取任务失败：' + errMsg(e), 'err');
    });
  }

  /* ============================ 新建 ============================ */

  function isGithubUrl(url) {
    return /^https?:\/\/(www\.)?github\.com\//i.test(url) || /^https?:\/\/raw\.githubusercontent\.com\//i.test(url);
  }

  function setParseBusy(busy) {
    state.busy = busy;
    var btn = $('#btnParse');
    if (btn) {
      btn.disabled = busy;
      btn.innerHTML = busy ? icon('refresh') + '<span>解析中…</span>' : icon('lightning') + '<span>解析链接</span>';
    }
  }

  function errorCard(e, extraHtml) {
    var code = e && e.code ? e.code : 'error';
    var msg = errMsg(e);
    var actions = '';
    if (code === 'login_required') {
      actions = '<div class="result-foot"><button class="btn primary sm" data-goto="auth">' + icon('user') + '去登录</button></div>';
    }
    return '<div class="card result-card"><div class="err-box"><strong>' + esc(errorTitle(code)) + '</strong>' + esc(msg) + '</div>' + (extraHtml || '') + actions + '</div>';
  }

  function errorTitle(code) {
    return {
      login_required: '需要登录',
      passcode_required: '需要提取码',
      passcode_wrong: '提取码错误',
      not_found: '分享不存在或已失效',
      expired: '分享已过期',
      blocked: '内容受限',
      vip_required: '需要会员 / 付费',
      risk_control: '触发安全验证',
      unsupported: '暂不支持',
      network: '网络错误',
      timeout: '请求超时',
      github: 'GitHub 解析失败',
      api: '解析失败',
      no_bridge: '未连接核心'
    }[code] || '操作失败';
  }

  /* 静默刷新登录态：隐藏 WebView 重载网盘页，自动重抓 Cookie/Authorization/web_sign。
   * 2 分钟内复用上次结果；无需用户点「完成登录」。 */
  function ensureFreshLogin(pan) {
    var meta = panMeta(pan);
    if (!meta || !hasNative || !window.XD || !window.XD.refreshLogin) return Promise.resolve(false);
    if (pan === 'lanzou' || pan === 'ilanzou') return Promise.resolve(false);
    if (lastLoginRefresh[pan] && (Date.now() - lastLoginRefresh[pan]) < 120000) return Promise.resolve(true);
    if (pendingRefresh && pendingRefresh.pan === pan) return pendingRefresh.promise;
    var promise = new Promise(function (resolve) {
      var finished = false;
      var timer = setTimeout(function () { settle(false); }, 16000);
      function settle(ok) {
        if (finished) return;
        finished = true;
        clearTimeout(timer);
        if (pendingRefresh && pendingRefresh.pan === pan) pendingRefresh = null;
        if (ok) lastLoginRefresh[pan] = Date.now();
        resolve(ok);
      }
      pendingRefresh = { pan: pan, settle: settle, promise: promise };
      try {
        window.XD.refreshLogin(pan, meta.url);
      } catch (e) {
        setTimeout(function () { settle(false); }, 0);
      }
    });
    return promise;
  }

  function doParse() {
    if (state.busy) return;
    var url = ($('#urlInput').value || '').trim();
    var pwd = ($('#pwdInput').value || '').trim();
    var connRaw = $('#connInput').value;
    var conn = connRaw ? Math.max(1, Math.min(32, parseInt(connRaw, 10) || 0)) : null;
    var area = $('#parseArea');
    if (!url) { toast('请先粘贴分享链接', 'err'); $('#urlInput').focus(); return; }
    area.innerHTML = '';
    state.context = null;
    if (!hasNative) { area.innerHTML = errorCard({ code: 'no_bridge', message: '当前未连接核心，请在 XDowloader APK 中解析与下载。' }); return; }

    if (isGithubUrl(url)) {
      setParseBusy(true);
      area.innerHTML = '<div class="card result-card"><p class="hint">正在解析 GitHub 资源…</p></div>';
      call('github.resolve', { url: url }).then(function (res) {
        state.context = { kind: 'github', url: url, pwd: pwd, conn: conn, github: res, stack: [] };
        renderGithubResult(res);
      }).catch(function (e) {
        area.innerHTML = errorCard(e);
      }).then(function () { setParseBusy(false); });
      return;
    }

    if (!/^https?:\/\//i.test(url)) {
      area.innerHTML = errorCard({ code: 'unsupported', message: '请输入合法的 http(s) 链接' });
      return;
    }

    setParseBusy(true);
    area.innerHTML = '<div class="card result-card"><p class="hint">正在解析分享链接，请稍候…</p></div>';
    call('pan.parse', { url: url, pwd: pwd }).then(function (res) {
      state.context = { kind: res.kind, label: res.label, url: url, pwd: pwd, conn: conn, session: res.session, stack: [{ id: '0', name: '根目录', entries: res.session.entries || [], loaded: true }] };
      renderPanResult();
    }).catch(function (e) {
      if (e && e.code === 'unsupported') {
        state.context = { kind: 'direct', url: url, conn: conn };
        renderDirectResult(url);
      } else if (e && e.code === 'passcode_required') {
        area.innerHTML = errorCard(e, '<p class="hint">请在上方填写提取码后重新点击「解析链接」。</p>');
        $('#pwdInput').focus();
      } else {
        area.innerHTML = errorCard(e);
      }
    }).then(function () { setParseBusy(false); });
  }

  /* -------- 网盘结果 -------- */

  function renderPanResult() {
    var ctx = state.context;
    if (!ctx || !ctx.session) return;
    var sess = ctx.session;
    var stack = ctx.stack;
    var cur = stack[stack.length - 1];
    var meta = panMeta(ctx.kind);
    var crumbs = stack.map(function (node, i) {
      if (i === stack.length - 1) return '<span class="crumb cur">' + esc(node.name) + '</span>';
      return '<button class="crumb" data-act="crumb" data-idx="' + i + '">' + esc(node.name) + '</button>' + icon('chevron');
    }).join('');

    var files = (cur.entries || []).filter(function (e) { return !e.is_dir; });
    var rows = (cur.entries || []).map(function (e, i) {
      var body = '' +
        '<div class="entry-icon">' + icon(e.is_dir ? 'folder' : 'file') + '</div>' +
        '<div class="entry-main">' +
          '<div class="entry-name">' + esc(e.name) + '</div>' +
          '<div class="entry-meta">' + (e.is_dir ? '文件夹 · 点击打开' : fmtSize(e.size)) + '</div>' +
        '</div>' +
        '<div class="entry-actions">' +
          (e.is_dir
            ? '<button class="btn ghost xs" data-act="open-dir" data-idx="' + i + '">打开' + icon('chevron') + '</button>'
            : '<button class="btn primary xs" data-act="pan-download" data-idx="' + i + '">' + icon('download') + '下载</button>') +
        '</div>';
      return '<div class="entry ' + (e.is_dir ? 'dir open' : '') + '" data-dir="' + (e.is_dir ? i : '') + '">' + body + '</div>';
    }).join('');

    var area = $('#parseArea');
    area.innerHTML = '' +
      '<div class="card result-card">' +
        '<div class="result-head">' +
          '<div class="pan-avatar ' + meta.cls + '">' + esc(meta.badge) + '</div>' +
          '<div class="result-title">' +
            '<h3>' + esc(sess.title || meta.label + ' 分享') + '</h3>' +
            '<div class="meta"><span class="badge">' + esc(meta.label) + '</span>' +
              (sess.passcode ? '<span class="badge gray">提取码 ' + esc(sess.passcode) + '</span>' : '') +
              '<span>' + (cur.entries || []).length + ' 项</span></div>' +
          '</div>' +
        '</div>' +
        '<div class="breadcrumb">' + icon('folder') + crumbs + '</div>' +
        '<div class="entry-list">' + (rows || '<div class="entry"><div class="entry-main"><div class="entry-meta">这个目录是空的</div></div></div>') + '</div>' +
        '<div class="result-foot">' +
          (files.length > 0 ? '<button class="btn ghost sm" data-act="pan-download-all">' + icon('download') + '下载本页全部文件（' + files.length + '）</button>' : '') +
        '</div>' +
      '</div>';
    if (cur.loading) {
      var list = area.querySelector('.entry-list');
      if (list) list.innerHTML = '<div class="entry"><div class="entry-main"><div class="entry-meta">正在读取目录…</div></div></div>';
    }
  }

  function stackNodeFromEntry(e) {
    return { id: e.id, name: e.name, entry: e, entries: [], loaded: false, loading: false };
  }

  function loadStackNode(node) {
    var ctx = state.context;
    if (!ctx || node.loading) return;
    node.loading = true;
    renderPanResult();
    call('pan.list', { session: ctx.session, dir: node.entry }).then(function (r) {
      node.loading = false;
      node.loaded = true;
      node.entries = r.entries || [];
      if (state.context === ctx) renderPanResult();
    }).catch(function (e) {
      node.loading = false;
      var stack = ctx.stack || [];
      var i = stack.indexOf(node);
      if (i >= 0) stack.length = i;
      if (state.context === ctx) renderPanResult();
      toast('读取目录失败：' + errMsg(e), 'err');
    });
  }

  function openPanDir(entryIdx) {
    var ctx = state.context;
    if (!ctx || !ctx.stack) return;
    var cur = ctx.stack[ctx.stack.length - 1];
    var entry = (cur.entries || [])[entryIdx];
    if (!entry || !entry.is_dir) return;
    var node = stackNodeFromEntry(entry);
    ctx.stack.push(node);
    loadStackNode(node);
  }

  function handleStackClick(idx) {
    var ctx = state.context;
    if (!ctx || !ctx.stack) return;
    var stack = ctx.stack;
    var node = stack[idx];
    if (!node) return;
    if (idx === stack.length - 1 && node.loaded) return;
    stack.length = idx + 1;
    if (!node.loaded) loadStackNode(node);
    else renderPanResult();
  }

  function panDownload(entry, btn) {
    var ctx = state.context;
    if (!ctx || !ctx.session) return;
    if (!hasNative) { toast('未连接核心', 'err'); return; }
    if (btn) { btn.disabled = true; btn.innerHTML = icon('refresh') + '刷新登录态…'; }
    var params = { session: ctx.session, entry: entry };
    if (ctx.conn) params.connections = ctx.conn;
    // 取直链前先静默刷新一次该网盘登录态（Cookie / Authorization / web_sign），无需用户手动完成登录
    ensureFreshLogin(ctx.kind).then(function () {
      if (btn) btn.innerHTML = icon('refresh') + '解析中…';
      return call('pan.download', params, { timeout: 180000 });
    }).then(function (r) {
      toast('已添加下载：' + ((r.task && r.task.name) || entry.name), 'ok');
      if (r.task) upsertTask(r.task);
      switchTab('tasks');
    }).catch(function (e) {
      if (btn) { btn.disabled = false; btn.innerHTML = icon('download') + '下载'; }
      if (e && e.code === 'login_required') {
        showModal('需要登录', '<p>' + esc(errMsg(e)) + '</p>', [
          { label: '取消', cls: 'ghost', action: closeModal },
          { label: '去登录', cls: 'primary', action: function () { switchTab('auth'); } }
        ]);
      } else {
        toast(errMsg(e), 'err');
      }
    });
  }

  function panDownloadAll() {
    var ctx = state.context;
    if (!ctx || !ctx.session) return;
    var cur = ctx.stack[ctx.stack.length - 1];
    var files = (cur.entries || []).filter(function (e) { return !e.is_dir; });
    if (!files.length) { toast('当前目录没有可下载的文件'); return; }
    if (files.length > 30) {
      toast('当前目录文件较多，先添加前 30 个', 'err');
      files = files.slice(0, 30);
    }
    confirmModal('批量下载', '将依次解析并添加当前目录的 ' + files.length + ' 个文件到下载列表，确定继续？', '开始下载', function () {
      var i = 0, ok = 0, fail = 0, firstErr = '';
      var next = function () {
        if (i >= files.length) {
          toast('已添加 ' + ok + ' 个任务' + (fail ? ('，失败 ' + fail + ' 个：' + firstErr) : ''), fail ? 'err' : 'ok');
          if (ok > 0) switchTab('tasks');
          return;
        }
        var entry = files[i++];
        var params = { session: ctx.session, entry: entry };
        if (ctx.conn) params.connections = ctx.conn;
        call('pan.download', params, { timeout: 180000 }).then(function (r) {
          ok++;
          if (r.task) upsertTask(r.task);
          next();
        }).catch(function (e) {
          fail++;
          if (!firstErr) firstErr = errMsg(e);
          next();
        });
      };
      ensureFreshLogin(ctx.kind).then(function () { next(); });
    });
  }

  /* -------- GitHub 结果 -------- */

  function renderGithubResult(res) {
    var ctx = state.context;
    var entries = (res.entries || []).map(function (e, i) {
      var cands = (e.candidates || []).length;
      return '' +
        '<div class="entry">' +
          '<div class="entry-icon">' + icon('github') + '</div>' +
          '<div class="entry-main">' +
            '<div class="entry-name">' + esc(e.name) + '</div>' +
            '<div class="entry-meta">' + (e.size ? fmtSize(e.size) + ' · ' : '') + cands + ' 个镜像候选</div>' +
          '</div>' +
          '<div class="entry-actions"><button class="btn primary xs" data-act="gh-download" data-idx="' + i + '">' + icon('download') + '下载</button></div>' +
        '</div>';
    }).join('');

    var area = $('#parseArea');
    area.innerHTML = '' +
      '<div class="card result-card">' +
        '<div class="result-head">' +
          '<div class="pan-avatar xunlei">' + icon('github') + '</div>' +
          '<div class="result-title">' +
            '<h3>' + esc(res.owner + ' / ' + res.repo) + '</h3>' +
            '<div class="meta"><span class="badge blue">GitHub</span>' +
              (res.tag ? '<span class="badge gray">' + esc(res.tag) + '</span>' : '') +
              '<span>' + (res.entries || []).length + ' 个资源' + (res.source === 'api' ? ' · API' : res.source === 'html' ? ' · 页面' : '') + '</span></div>' +
          '</div>' +
        '</div>' +
        '<div class="entry-list">' + (entries || '<div class="entry"><div class="entry-main"><div class="entry-meta">没有可下载的资源</div></div></div>') + '</div>' +
        '<p class="hint">点击下载时会对镜像候选项并发探测（Range 0-0），自动选择最快可用的镜像。</p>' +
      '</div>';
  }

  function githubDownload(entry, btn) {
    var ctx = state.context;
    if (!ctx || !ctx.github) return;
    if (!hasNative) { toast('未连接核心', 'err'); return; }
    if (btn) { btn.disabled = true; btn.innerHTML = icon('refresh') + '测速中…'; }
    var params = { url: ctx.url, entry_name: entry.name };
    if (ctx.conn) params.connections = ctx.conn;
    call('github.download', params, { timeout: 180000 }).then(function (r) {
      var pick = r.pick || {};
      var lat = 0;
      (pick.probes || []).forEach(function (p) { if (p.url === pick.url) lat = p.latency_ms; });
      toast('已添加下载（镜像：' + (pick.label || '直连') + (lat ? '，' + lat + 'ms' : '') + '）', 'ok');
      if (r.task) upsertTask(r.task);
      switchTab('tasks');
    }).catch(function (e) {
      if (btn) { btn.disabled = false; btn.innerHTML = icon('download') + '下载'; }
      toast(errMsg(e), 'err');
    });
  }

  /* -------- 直链结果 -------- */

  function renderDirectResult(url) {
    var area = $('#parseArea');
    area.innerHTML = '' +
      '<div class="card result-card">' +
        '<div class="result-head">' +
          '<div class="pan-avatar pan123">' + icon('link') + '</div>' +
          '<div class="result-title"><h3>直链下载</h3><div class="meta"><span class="badge blue">HTTP 直链</span></div></div>' +
        '</div>' +
        '<div class="direct-box">' + esc(url) + '</div>' +
        '<div class="field"><label for="directName">保存文件名（留空按服务器返回 / URL 自动识别）</label><input id="directName" type="text" spellcheck="false" placeholder="例如 archive.zip"></div>' +
        '<div class="result-foot"><button class="btn primary" data-act="direct-download">' + icon('download') + '开始下载</button></div>' +
      '</div>';
  }

  function directDownload(btn) {
    var ctx = state.context;
    if (!ctx || !ctx.url) return;
    if (!hasNative) { toast('未连接核心', 'err'); return; }
    if (btn) { btn.disabled = true; btn.innerHTML = icon('refresh') + '添加中…'; }
    var name = ($('#directName') && $('#directName').value || '').trim();
    var params = { url: ctx.url };
    if (name) params.file_name = name;
    if (ctx.conn) params.connections = ctx.conn;
    call('download.add', params).then(function (r) {
      toast('已添加下载', 'ok');
      if (r.task) upsertTask(r.task);
      switchTab('tasks');
    }).catch(function (e) {
      if (btn) { btn.disabled = false; btn.innerHTML = icon('download') + '开始下载'; }
      toast(errMsg(e), 'err');
    });
  }

  /* ============================ 账号 ============================ */

  function refreshAuth() {
    if (!hasNative) return Promise.resolve();
    return Promise.all([
      call('auth.list', {}).catch(function () { return { auth: {} }; }),
      call('cookies.domains', {}).catch(function () { return { domains: [] }; }),
      call('cookies.names', {}).catch(function () { return { names: {} }; })
    ]).then(function (arr) {
      state.auth = arr[0].auth || {};
      state.domains = arr[1].domains || [];
      state.cookieNames = arr[2].names || {};
      renderAuth();
    });
  }

  // 各家「登录态」标志性 Cookie 名（CookieJar 里出现这些才算检测到登录字段）
  // 各家「登录态」标志性 Cookie 名。注意：百度连游客也会发 BDUSS，不能用它判断已登录
  // （百度是否登录以取直链时 loginStatus 校验为准）。
  var LOGIN_COOKIE_MARKS = { uc: ['UDRIVE_TRANSFER_SESS', '__puus'], quark: ['__puus'] };

  function renderAuth() {
    var wrap = $('#authList');
    if (!wrap) return;
    wrap.innerHTML = PANS.map(function (p) {
      var info = state.auth[p.id] || {};
      var keys = Object.keys(info).filter(function (k) { return info[k]; });
      var domain = PAN_DOMAINS[p.id] || '';
      // 该网盘域（含子域）下的 Cookie 名
      var names = [];
      var cn = state.cookieNames || {};
      Object.keys(cn).forEach(function (d) {
        if (d === domain || d.endsWith('.' + domain)) names = names.concat(cn[d] || []);
      });
      var hasCookieInJar = names.length > 0 || state.domains.some(function (d) { return d === domain || d.endsWith('.' + domain); });
      var marks = LOGIN_COOKIE_MARKS[p.id] || [];
      var hitMarks = marks.filter(function (m) { return names.indexOf(m) >= 0; });
      var statusBadge, statusText;
      if (keys.length > 0) {
        statusBadge = '<span class="badge ok">已保存凭据</span>';
        statusText = '凭据字段：' + keys.join('、') + (hasCookieInJar ? ' · Cookie 已同步' : '');
      } else if (hitMarks.length > 0) {
        statusBadge = '<span class="badge ok">已保存 Cookie · 登录态</span>';
        statusText = '检测到登录 Cookie：' + hitMarks.join('、') + '（域 ' + domain + '，共 ' + names.length + ' 项；若已过期请重新网页登录）';
      } else if (hasCookieInJar) {
        statusBadge = '<span class="badge gray">仅普通 Cookie</span>';
        statusText = 'CookieJar 有该域 ' + names.length + ' 项 Cookie，未检测到登录标志字段（可能尚未登录；有效性以取直链时校验为准）';
      } else {
        statusBadge = '<span class="badge gray">未登录</span>';
        statusText = '尚未保存登录信息';
      }
      var formId = 'authForm-' + p.id;
      return '' +
        '<div class="auth-card" data-pan="' + p.id + '">' +
          '<div class="auth-head">' +
            '<div class="pan-avatar ' + p.cls + '">' + esc(p.badge) + '</div>' +
            '<div class="auth-info">' +
              '<h3>' + esc(p.label) + ' ' + statusBadge + '</h3>' +
              '<p>' + esc(p.desc) + '</p>' +
              '<p>' + esc(statusText) + '</p>' +
            '</div>' +
          '</div>' +
          '<div class="auth-actions">' +
            '<button class="btn primary sm" data-auth="login" data-pan="' + p.id + '">' + icon('user') + '网页登录</button>' +
            '<button class="btn ghost sm" data-auth="toggle" data-pan="' + p.id + '">' + icon('link') + (keys.length ? '修改凭据' : '手动填写凭据') + '</button>' +
            ((keys.length || hasCookieInJar) ? '<button class="btn danger sm" data-auth="clear" data-pan="' + p.id + '">' + icon('trash') + '清除</button>' : '') +
          '</div>' +
          '<div class="auth-form hidden" id="' + formId + '">' +
            '<label class="hint">' + esc(p.fhint) + '</label>' +
            '<textarea rows="3" spellcheck="false" data-field="' + p.field + '" placeholder="' + esc(p.field) + ' = ...">' + esc(info[p.field] || '') + '</textarea>' +
            '<button class="btn primary sm" data-auth="save" data-pan="' + p.id + '">' + icon('check') + '保存凭据</button>' +
          '</div>' +
        '</div>';
    }).join('');
  }

  function onAuthClick(ev) {
    var btn = ev.target.closest('[data-auth]');
    if (!btn) return;
    var act = btn.dataset.auth;
    var pan = btn.dataset.pan;
    var meta = panMeta(pan);
    if (act === 'login') {
      if (!hasNative || !window.XD.openLogin) { toast('网页登录需要在 APK 中使用', 'err'); return; }
      try {
        window.XD.openLogin(pan, meta.url);
      } catch (e) { toast('无法打开登录页：' + e, 'err'); }
    } else if (act === 'toggle') {
      var form = document.getElementById('authForm-' + pan);
      if (form) form.classList.toggle('hidden');
    } else if (act === 'save') {
      var card = btn.closest('.auth-card');
      var ta = card ? card.querySelector('textarea') : null;
      var field = ta ? ta.dataset.field : 'cookie';
      var val = ta ? ta.value.trim() : '';
      if (!val) { toast('请先填写凭据内容', 'err'); return; }
      var params = { pan: pan }; params[field] = val;
      call('auth.set', params).then(function (r) {
        state.auth = (r && r.auth) || {};
        toast('已保存 ' + meta.label + ' 凭据', 'ok');
        refreshAuth();
      }).catch(function (e) { toast(errMsg(e), 'err'); });
    } else if (act === 'clear') {
      confirmModal('清除凭据', '将清除 ' + meta.label + ' 的登录凭据与相关 Cookie，确定继续？', '清除', function () {
        call('auth.clear', { pan: pan }).then(function (r) {
          state.auth = (r && r.auth) || {};
          toast('已清除 ' + meta.label + ' 凭据', 'ok');
          refreshAuth();
        }).catch(function (e) { toast(errMsg(e), 'err'); });
      });
    }
  }

  /* ============================ 设置 ============================ */

  function renderStorage() {
    var card = $('#storageCard');
    var d = state.device;
    if (!card) return;
    if (!d) { card.classList.add('hidden'); return; }
    card.classList.remove('hidden');
    var status = $('#storageStatus');
    var btn = $('#btnStorage');
    if (d.storageGranted) {
      status.innerHTML = '<b>已授权「所有文件访问」</b>，文件保存到公共目录：<code>' + esc(d.downloadDir || '') + '</code>';
      if (btn) btn.classList.add('hidden');
    } else {
      status.innerHTML = '<b>未授权「所有文件访问」</b>，当前保存到应用专属目录：<code>' + esc(d.downloadDir || '') + '</code>（卸载应用时会被删除）。授权后可改存到公共 <code>Download/XDowloader</code>。';
      if (btn) btn.classList.remove('hidden');
    }
  }

  function renderSettings() {
    var s = state.settings || {};
    var set = function (id, v) { var el = $(id); if (el) el.value = v; };
    set('#setDir', s.download_dir || '');
    set('#setConns', s.connections || 8);
    var cv = $('#setConnsVal'); if (cv) cv.textContent = String(s.connections || 8);
    set('#setMaxTasks', s.max_concurrent_tasks || 3);
    set('#setSpeed', s.speed_limit_kb || 0);
    set('#setChunk', s.chunk_size_kb || 0);
    var auto = $('#setGhAuto'); if (auto) auto.checked = s.github_mirror_auto !== false;
    set('#setGhTimeout', s.github_probe_timeout_ms || 6000);
    set('#setMirrors', (s.github_mirrors || []).join('\n'));
    set('#setXlDir', s.xunlei_restore_dir || '');
    var eff = $('#effectiveDir');
    if (eff && state.info) eff.innerHTML = '当前生效目录：<code>' + esc(state.info.dl_dir || '') + '</code>';
    var hint = $('#saveDirHint');
    if (hint && state.info) hint.innerHTML = '下载文件默认保存到 <code>' + esc(state.info.dl_dir || '') + '</code>，可在「设置」中修改。';
    renderStorage();
    updateSettingsStatus();
  }

  function collectSettingsPatch() {
    var mirrors = ($('#setMirrors').value || '').split('\n').map(function (x) { return x.trim(); }).filter(function (x) { return x.length > 0; });
    return {
      download_dir: ($('#setDir').value || '').trim(),
      connections: parseInt($('#setConns').value, 10) || 8,
      max_concurrent_tasks: parseInt($('#setMaxTasks').value, 10) || 3,
      speed_limit_kb: Math.max(0, parseInt($('#setSpeed').value, 10) || 0),
      chunk_size_kb: Math.max(0, parseInt($('#setChunk').value, 10) || 0),
      github_mirror_auto: !!$('#setGhAuto').checked,
      github_probe_timeout_ms: parseInt($('#setGhTimeout').value, 10) || 6000,
      github_mirrors: mirrors,
      xunlei_restore_dir: ($('#setXlDir').value || '').trim()
    };
  }

  function saveSettings() {
    if (!hasNative) { toast('未连接核心', 'err'); return; }
    var patch = collectSettingsPatch();
    call('settings.set', { patch: patch }).then(function (s) {
      state.settings = s;
      if (state.info) state.info.settings = s;
      renderSettings();
      toast('设置已保存', 'ok');
    }).catch(function (e) { toast(errMsg(e), 'err'); });
  }

  function onParseAreaClick(ev) {
    var t = ev.target.closest('[data-act]');
    if (!t) {
      var row = ev.target.closest('.entry.open');
      if (row && row.dataset.dir !== '' && row.dataset.dir != null && state.context && state.context.stack) {
        openPanDir(Number(row.dataset.dir));
      }
      return;
    }
    var act = t.dataset.act;
    if (act === 'goto') { switchTab(t.dataset.goto); return; }
    var ctx = state.context;
    if (!ctx) return;
    if (act === 'open-dir') {
      openPanDir(Number(t.dataset.idx));
    } else if (act === 'crumb') {
      handleStackClick(Number(t.dataset.idx));
    } else if (act === 'pan-download') {
      var cur = ctx.stack[ctx.stack.length - 1];
      var e = cur && cur.entries[Number(t.dataset.idx)];
      if (e) panDownload(e, t);
    } else if (act === 'pan-download-all') {
      panDownloadAll();
    } else if (act === 'gh-download') {
      if (ctx.github && ctx.github.entries[Number(t.dataset.idx)]) githubDownload(ctx.github.entries[Number(t.dataset.idx)], t);
    } else if (act === 'direct-download') {
      directDownload(t);
    }
  }

  /* ============================ 事件绑定 ============================ */

  function bindEvents() {
    $$('.nav-item').forEach(function (btn) {
      btn.addEventListener('click', function () { switchTab(btn.dataset.tab); });
    });
    $('#themeBtn').addEventListener('click', toggleTheme);
    $('#modalClose').addEventListener('click', closeModal);
    $('#modalWrap').addEventListener('click', function (ev) { if (ev.target === $('#modalWrap')) closeModal(); });

    // 任务
    $('#taskFilter').addEventListener('click', function (ev) {
      var btn = ev.target.closest('.seg');
      if (!btn) return;
      state.filter = btn.dataset.filter;
      $$('#taskFilter .seg').forEach(function (b) { b.classList.toggle('active', b === btn); });
      taskEls.forEach(function (el, id) {
        var t = state.tasks.get(id);
        el.classList.toggle('hidden', !t || !taskMatchesFilter(t));
      });
      refreshEmptyState();
    });
    $('#taskList').addEventListener('click', function (ev) {
      var actBtn = ev.target.closest('[data-act]');
      var card = ev.target.closest('.task-card');
      if (!card) return;
      var id = card.dataset.id;
      if (actBtn) {
        handleTaskAction(id, actBtn.dataset.act);
        return;
      }
      var copyEl = ev.target.closest('[data-copy]');
      if (copyEl) copyText(copyEl.dataset.copy);
    });
    $('#btnPauseAll').addEventListener('click', function () {
      call('download.pause_all', {}).then(function (r) { toast('已暂停 ' + (r.count || 0) + ' 个任务'); }).catch(function (e) { toast(errMsg(e), 'err'); });
    });
    $('#btnResumeAll').addEventListener('click', function () {
      call('download.resume_all', {}).then(function (r) { toast('已开始 ' + (r.count || 0) + ' 个任务'); }).catch(function (e) { toast(errMsg(e), 'err'); });
    });
    $('#btnClearDone').addEventListener('click', function () {
      confirmModal('清除已完成', '将移除所有已完成任务的记录（已下载的文件保留）。', '清除', function () {
        call('download.clear_done', {}).then(function (r) { toast('已清除 ' + (r.count || 0) + ' 条记录'); }).catch(function (e) { toast(errMsg(e), 'err'); });
      });
    });
    $('#taskEmpty').addEventListener('click', function (ev) {
      var b = ev.target.closest('[data-goto]');
      if (b) switchTab(b.dataset.goto);
    });

    // 新建
    $('#btnParse').addEventListener('click', doParse);
    $('#btnDirect').addEventListener('click', function () {
      var url = ($('#urlInput').value || '').trim();
      if (!/^https?:\/\//i.test(url)) { toast('请先输入 http(s) 直链', 'err'); return; }
      var connRaw = $('#connInput').value;
      var conn = connRaw ? Math.max(1, Math.min(32, parseInt(connRaw, 10) || 0)) : null;
      state.context = { kind: 'direct', url: url, conn: conn };
      renderDirectResult(url);
    });
    $('#urlInput').addEventListener('keydown', function (ev) {
      if (ev.key === 'Enter' && (ev.ctrlKey || ev.metaKey)) { ev.preventDefault(); doParse(); }
    });
    $('#parseArea').addEventListener('click', onParseAreaClick);

    // 账号
    $('#authList').addEventListener('click', onAuthClick);

    // 设置
    $('#setConns').addEventListener('input', function () { $('#setConnsVal').textContent = this.value; });
    $('#btnSaveSettings').addEventListener('click', saveSettings);
    $('#btnReloadSettings').addEventListener('click', function () { renderSettings(); toast('已恢复为当前生效设置'); });
    $('#btnStorage').addEventListener('click', function () {
      if (window.XD && window.XD.openStorageSettings) window.XD.openStorageSettings();
      else toast('该功能仅在 Android 上可用');
    });

    // 应用更新
    var btnUpdateNow = $('#btnUpdateNow');
    if (btnUpdateNow) btnUpdateNow.addEventListener('click', startUpdate);
    var btnUpdateLater = $('#btnUpdateLater');
    if (btnUpdateLater) btnUpdateLater.addEventListener('click', function () {
      if (state.updateInfo) state.updateDismissed = state.updateInfo.latest || '';
      renderUpdateBanner();
      toast('已推迟，下次打开时再提醒');
    });
    var btnCheckUpdate = $('#btnCheckUpdate');
    if (btnCheckUpdate) btnCheckUpdate.addEventListener('click', function () { checkUpdate(true); });

    // 支持开发者
    var supportEntry = $('#supportEntry');
    if (supportEntry) {
      supportEntry.addEventListener('click', function () { switchTab('support'); });
      supportEntry.addEventListener('keydown', function (ev) {
        if (ev.key === 'Enter' || ev.key === ' ') { ev.preventDefault(); switchTab('support'); }
      });
    }
    var supportBack = $('#btnSupportBack');
    if (supportBack) supportBack.addEventListener('click', function () { switchTab('settings'); });
    var saveQr = $('#btnSaveQr');
    if (saveQr) saveQr.addEventListener('click', function () {
      if (window.XD && window.XD.saveSupportQr) window.XD.saveSupportQr();
      else toast('请在 XDowloader 内保存，或截图后在微信「扫一扫 → 相册」中识别');
    });
    var supportToggle = $('#supportPromptToggle');
    if (supportToggle) supportToggle.addEventListener('change', function () {
      var on = !!supportToggle.checked;
      if (on) state.supportShownFor = null;
      setSupportDismissed(!on);
      toast(on ? '已开启下载完成后的支持提示' : '已关闭支持提示，不再显示');
    });

    // 滚动顶栏阴影
    window.addEventListener('scroll', function () {
      var tb = $('.topbar');
      if (tb) tb.classList.toggle('scrolled', window.scrollY > 4);
    }, { passive: true });
  }

  /* ============================ 启动 ============================ */

  function boot() {
    if (!hasNative) {
      $('#offlineBanner').classList.remove('hidden');
      $('#appVer').textContent = 'v0.1.0 · 预览';
      var av = $('#aboutVer'); if (av) av.textContent = '预览模式';
      // 预览模式也渲染设置默认值
      state.settings = { connections: 8, max_concurrent_tasks: 3, speed_limit_kb: 0, chunk_size_kb: 0, github_mirror_auto: true, github_probe_timeout_ms: 6000, github_mirrors: [], xunlei_restore_dir: '', download_dir: '' };
      renderSettings();
      renderAuth();
      refreshEmptyState();
      return;
    }
    try {
      if (window.XD.deviceInfo) {
        state.device = JSON.parse(window.XD.deviceInfo());
        renderStorage();
      }
    } catch (e) { /* ignore */ }
    call('sys.info', {}).then(function (info) {
      state.info = info;
      state.settings = info.settings || {};
      $('#appVer').textContent = 'v' + (info.version || '');
      var av = $('#aboutVer'); if (av) av.textContent = 'v' + (info.version || '') + ' · ' + (info.author || '');
      var ac = $('#aboutCore');
      if (ac) ac.textContent = '核心 ' + (info.version || '') + ' · ' + (info.platform || '') + '/' + (info.arch || '') + ' · 数据目录 ' + (info.home || '');
      renderSettings();
      // 每次打开 APK：首屏渲染完成后用镜像源检查更新（不阻塞启动）
      setTimeout(function () { checkUpdate(false); }, 500);
      return Promise.all([refreshTasks(), refreshAuth()]);
    }).catch(function (e) {
      toast('初始化失败：' + errMsg(e), 'err');
      $('#offlineBanner').classList.remove('hidden');
    });
  }

  function init() {
    applyTheme();
    try {
      window.matchMedia('(prefers-color-scheme: dark)').addEventListener('change', function () {
        if (currentThemePref() === 'auto') applyTheme();
      });
    } catch (e) { /* ignore */ }
    bindEvents();
    boot();
  }

  if (document.readyState === 'loading') document.addEventListener('DOMContentLoaded', init);
  else init();
})();
