(function () {
  var hs = Array.prototype.slice.call(document.querySelectorAll('h1,h2,h3')).slice(0, 12).map(function (h) { return h.tagName.toLowerCase() + ': ' + (h.innerText || '').trim().slice(0, 80); });
  var txt = (document.body && document.body.innerText ? document.body.innerText : '').replace(/\s+/g, ' ').trim().slice(0, 1200);
  return JSON.stringify({ url: location.href, title: document.title || '', headings: hs, text: txt, links: document.links ? document.links.length : 0 });
})();
