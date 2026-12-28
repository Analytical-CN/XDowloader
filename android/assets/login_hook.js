/* XDowloader 登录页注入钩子（LoginActivity 在页面开始/完成时注入）
 * 目的：捕获迅雷网页端自己生成的 captcha/init 身份（client_id + device_id + meta.captcha_sign）
 * 与真实 Authorization 头。网页端 captcha_sign 算法混淆且随版本变化，直接复用网页生成的身份最稳。
 * 结果写入 localStorage 的 __xd_xunlei_cap / __xd_xunlei_auth，点击「完成登录」时由原生读取。 */
(function () {
  if (window.__xdHooked) return;
  window.__xdHooked = true;
  try {
    var WEB_CID = 'Xqp0kJBXWhwaTpB6';
    function record(url, headers, body) {
      try {
        if (!url) return;
        url = String(url);
        if (url.indexOf('/shield/captcha/init') >= 0 && body) {
          var txt = typeof body === 'string' ? body : String(body);
          var b = JSON.parse(txt);
          if (b && b.client_id === WEB_CID && b.meta && b.meta.captcha_sign) {
            localStorage.setItem('__xd_xunlei_cap', JSON.stringify({
              client_id: b.client_id, device_id: b.device_id, action: b.action,
              meta: b.meta, redirect_uri: b.redirect_uri || 'xlaccsdk01://xunlei.com/callback?state=harbor',
              t: Date.now()
            }));
          }
        }
        if (url.indexOf('api-pan.xunlei.com') >= 0 && headers) {
          var auth = headers.authorization || headers.Authorization;
          if (auth && String(auth).toLowerCase().indexOf('bearer ') === 0) {
            localStorage.setItem('__xd_xunlei_auth', JSON.stringify({ authorization: String(auth), t: Date.now() }));
          }
        }
      } catch (e) {}
    }
    var XO = XMLHttpRequest.prototype.open, XS = XMLHttpRequest.prototype.send, XH = XMLHttpRequest.prototype.setRequestHeader;
    XMLHttpRequest.prototype.open = function (m, u) {
      try { this.__xd = { u: String(u), h: {} }; } catch (e) {}
      return XO.apply(this, arguments);
    };
    XMLHttpRequest.prototype.setRequestHeader = function (k, v) {
      try { if (this.__xd) this.__xd.h[String(k).toLowerCase()] = v; } catch (e) {}
      return XH.apply(this, arguments);
    };
    XMLHttpRequest.prototype.send = function (body) {
      try { record(this.__xd && this.__xd.u, this.__xd && this.__xd.h, body); } catch (e) {}
      return XS.apply(this, arguments);
    };
    if (window.fetch) {
      var F = window.fetch;
      window.fetch = function (input, init) {
        try {
          var u = typeof input === 'string' ? input : (input && input.url) || '';
          var h = {};
          if (init && init.headers) {
            if (typeof init.headers.forEach === 'function') init.headers.forEach(function (v, k) { h[String(k).toLowerCase()] = v; });
            else for (var k in init.headers) h[String(k).toLowerCase()] = init.headers[k];
          }
          if (input && input.headers && typeof input.headers.forEach === 'function') {
            input.headers.forEach(function (v, k) { h[String(k).toLowerCase()] = v; });
          }
          record(u, h, init && init.body);
        } catch (e) {}
        return F.apply(this, arguments);
      };
    }
  } catch (e) {}
})();
