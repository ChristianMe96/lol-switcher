// Verbindet die UI (window.api) mit dem Rust-Backend (Tauri). Ohne Tauri bleibt der Mock der UI aktiv.
(function () {
  const t = window.__TAURI__;
  if (!t) return;
  const { invoke } = t.core;
  const { listen } = t.event;
  window.api = {
    list: () => invoke('list_accounts'),
    add: (a) => invoke('add_account', { a }),
    update: (id, a) => invoke('update_account', { id, a }),
    saveSession: (id) => invoke('save_session', { id }),
    remove: (id) => invoke('remove_account', { id }),
    switchTo: (id) => invoke('switch_to', { id }),
    getSettings: () => invoke('get_settings'),
    setSettings: (s) => invoke('set_settings', { s }),
    hide: () => { invoke('hide_window'); },
    quit: () => { invoke('quit_app'); },
    onStatus: (cb) => { listen('status', (e) => cb(e.payload)); },
    onShown: (cb) => { listen('shown', () => cb()); },
  };
})();
