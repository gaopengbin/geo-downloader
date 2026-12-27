// Resolve the same preference as ThemeProvider before React and i18n load.
(() => {
  try {
    const mode = localStorage.getItem('gd:theme-mode')
    const dark = mode === 'dark' || (mode === 'system' && matchMedia('(prefers-color-scheme: dark)').matches)
    document.documentElement.classList.toggle('dark', dark)
  } catch { /* Local preferences can be disabled. */ }

  const boot = document.getElementById('geod-startup')
  const root = document.getElementById('root')
  if (!boot || !root) return
  // The native G is already visible. Tell Windows to reveal the app only
  // after React has replaced the bootstrap surface. Hidden WebViews may
  // suspend rAF, so this signal also has a bounded, one-shot timer.
  const nativeIntro = window.__GEOD_DESKTOP_INTRO__ === true;
  const showContent = () => new Promise(resolve => {
    let sent = false;
    const send = () => {
      if (sent) return;
      sent = true;
      try {
        void window.__TAURI_INTERNALS__?.invoke('desktop_boot_ready', {})?.catch(() => {});
      } finally { resolve(); }
    };
    requestAnimationFrame(() => requestAnimationFrame(send));
    setTimeout(send, 80);
  });
  if (nativeIntro) {
    boot.setAttribute('data-native-intro', '');
    setTimeout(() => {
      if (!boot.isConnected || boot.inert) return;
      const button = document.createElement('button');
      button.type = 'button';
      button.className = 'startup-reload';
      button.textContent = !navigator.language.toLowerCase().startsWith('zh') ? 'Taking longer than usual. Reload' : '启动时间较长，重新加载';
      button.onclick = () => location.reload();
      boot.appendChild(button);
    }, 10500);
  }
  const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches
  const started = performance.now()
  boot.setAttribute('data-hold', '')
  // A committed app, including its error boundary, can take over on the
  // next paint. Do not wait for external tiles, network or update checks.
  const observer = new MutationObserver(() => {
    if (!root.firstElementChild) return
    observer.disconnect()
    if (nativeIntro) {
      boot.remove()
      void showContent()
      return
    }
    const remaining = reduced ? 0 : Math.max(0, 1650 - (performance.now() - started))
    setTimeout(() => {
      boot.inert = true
      boot.removeAttribute('data-hold')
      setTimeout(() => boot.remove(), reduced ? 0 : 140)
    }, remaining)
  })
  observer.observe(root, { childList: true })
})()
