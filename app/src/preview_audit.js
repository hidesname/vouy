(function () {
  var root = document.documentElement || {};
  var imgs = Array.prototype.slice.call(document.querySelectorAll('img'));
  var broken = imgs.filter(function (i) { return i.complete && i.naturalWidth === 0; }).map(function (i) { return i.getAttribute('src') || i.alt || '(empty)'; }).slice(0, 10);
  var hs = Array.prototype.slice.call(document.querySelectorAll('h1,h2,h3')).slice(0, 12).map(function (h) { return h.tagName.toLowerCase() + ': ' + (h.innerText || '').trim().slice(0, 80); });
  var fonts = [], seen = {};
  try {
    document.fonts.forEach(function (f) { if (f.status === 'loaded' && !seen[f.family]) { seen[f.family] = true; fonts.push(f.family); } });
  } catch (e) {}
  return JSON.stringify({
    url: location.href || '',
    title: document.title || '',
    overflowX: Math.max(0, Math.round((root.scrollWidth || 0) - (window.innerWidth || 0))),
    scrollHeight: Math.round(root.scrollHeight || 0),
    brokenImages: broken,
    headings: hs,
    loadedFonts: fonts.slice(0, 12)
  });
})();
