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
  // The instance's name (cached by state/instance.svelte.js), so the tab
  // doesn't show the default brand before the app writes the real title.
  try {
    var name = localStorage.getItem('oxidocket.instanceName');
    if (name) document.title = name;
  } catch (e) {
    /* storage blocked: keep the default title */
  }
})();
