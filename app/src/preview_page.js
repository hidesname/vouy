(function () {
  if (window.__vouySetInspect) return;
  var post = window.chrome && window.chrome.webview
    ? function (m) { window.chrome.webview.postMessage(m); }
    : null;
  function send(level, args) {
    if (!post) return;
    try {
      var text = Array.prototype.slice.call(args).map(function (a) {
        if (typeof a === 'string') return a;
        if (a instanceof Error) return a.message;
        try { return JSON.stringify(a); } catch (e) { return String(a); }
      }).join(' ');
      post({ level: level, text: text.slice(0, 500) });
    } catch (e) {}
  }
  if (post) {
    ['log', 'warn', 'error'].forEach(function (level) {
      var orig = console[level];
      console[level] = function () { send(level, arguments); if (orig) return orig.apply(console, arguments); };
    });
    window.addEventListener('error', function (ev) {
      send('error', [(ev.message || 'Error') + ' (' + (ev.filename || '') + ':' + (ev.lineno || 0) + ')']);
    });
    window.addEventListener('unhandledrejection', function (ev) {
      send('error', ['Unhandled rejection: ' + (ev.reason && ev.reason.message ? ev.reason.message : String(ev.reason))]);
    });
  }
  var box = null, active = false;
  function cssPath(el) {
    if (el.id) return '#' + el.id;
    var parts = [], cur = el;
    while (cur && cur.nodeType === 1 && parts.length < 4) {
      if (cur.id) { parts.unshift('#' + cur.id); break; }
      var tag = cur.tagName.toLowerCase();
      var cls = typeof cur.className === 'string' ? cur.className.trim().split(/\s+/).slice(0, 2).join('.') : '';
      parts.unshift(cls ? tag + '.' + cls : tag);
      cur = cur.parentElement;
    }
    return parts.join(' > ');
  }
  function onMove(ev) {
    var el = document.elementFromPoint(ev.clientX, ev.clientY);
    if (!el || el === box) return;
    if (!box) {
      box = document.createElement('div');
      box.style.cssText = 'position:fixed;pointer-events:none;z-index:2147483647;border:2px solid #3b82f6;background:rgba(59,130,246,0.12);border-radius:4px';
      document.documentElement.appendChild(box);
    }
    var r = el.getBoundingClientRect();
    box.style.display = 'block';
    box.style.left = r.left + 'px'; box.style.top = r.top + 'px';
    box.style.width = r.width + 'px'; box.style.height = r.height + 'px';
  }
  function onClick(ev) {
    if (!active) return;
    ev.preventDefault(); ev.stopPropagation();
    var el = document.elementFromPoint(ev.clientX, ev.clientY);
    window.__vouySetInspect(false);
    if (!el) return;
    var info = JSON.stringify({
      selector: cssPath(el),
      tag: el.tagName.toLowerCase(),
      text: (el.innerText || el.getAttribute('aria-label') || el.textContent || '').trim().slice(0, 160)
    });
    if (post) post({ inspected: info }); else console.log('__vouy_inspected__' + info);
  }
  Object.defineProperty(window, '__vouySetInspect', {
    value: function (on) {
      active = !!on;
      var act = active ? 'addEventListener' : 'removeEventListener';
      document[act]('mousemove', onMove, true);
      document[act]('click', onClick, true);
      if (!active && box) box.style.display = 'none';
    }
  });
})();
