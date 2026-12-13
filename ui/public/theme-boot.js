// SPDX-License-Identifier: MPL-2.0

// Runs synchronously before first paint (the CSP forbids inline scripts) so the
// cached theme is applied with no flash. Mirrors src/lib/theme.js; the unit
// tests assert both agree.
(function () {
  var pref = 'dark';
  try {
    var cached = localStorage.getItem('oxidocket.theme');
    if (cached === 'light' || cached === 'system' || cached === 'dark') pref = cached;
  } catch (e) {
    /* storage blocked: keep the dark default */
  }
  var theme = pref;
  if (pref === 'system') {
    theme = typeof matchMedia === 'function' && matchMedia('(prefers-color-scheme: light)').matches ? 'light' : 'dark';
  }
  var root = document.documentElement;
  root.dataset.theme = theme;
  root.dataset.themePref = pref;
  root.style.colorScheme = theme;
  // This page's last final title (src/lib/tabTitle.js, so a reload is right
  // from the first frame), else the instance's name (state/instance.svelte.js),
  // so the tab doesn't show the default brand before the app writes the title.
  try {
    var name = localStorage.getItem('oxidocket.instanceName');
    if (name) document.title = name;
    var titles = JSON.parse(sessionStorage.getItem('oxidocket.titles') || '{}');
    var here = titles && titles[location.pathname];
    if (typeof here === 'string' && here) document.title = here;
  } catch (e) {
    /* storage blocked or corrupt: keep what we have */
  }
})();
