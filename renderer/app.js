/* ==========================================================================
   LoL Switcher – Renderer-Logik (Vanilla JS, keine Abhängigkeiten)
   ========================================================================== */
(() => {
  'use strict';

  /* ------------------------------------------------------------------------
     Mock-API für die Vorschau ohne Electron
     (?empty = leerer Zustand, ?fail = Wechsel schlägt fehl, ?slow = langsame Schritte)
     ------------------------------------------------------------------------ */
  function createMock() {
    const params = new URLSearchParams(location.search);
    const now = Date.now();
    let accounts = params.has('empty') ? [] : [
      { id: 'a1', label: 'Main', username: 'chris.mein', lastUsed: now - 2 * 3600e3 },
      { id: 'a2', label: 'Smurf EUW', username: 'smurfy_euw', lastUsed: null },
      { id: 'a3', label: 'ARAM Only', username: 'aram.gott99', lastUsed: now - 3 * 86400e3 },
    ];
    let settings = { launchAtStartup: false, hotkey: 'Control+Alt+L' };
    let statusCb = null;
    let shownCb = null;
    const delay = (ms) => new Promise((r) => setTimeout(r, ms));
    const emit = (s) => statusCb && statusCb(s);

    return {
      list: async () => accounts.map((a) => ({ ...a })),
      add: async ({ label, username, password }) => {
        await delay(250);
        if (!label || !username || !password) return { ok: false, error: 'Bitte alle Felder ausfüllen.' };
        const account = { id: 'm' + Date.now(), label, username, lastUsed: null };
        accounts.push(account);
        return { ok: true, account };
      },
      update: async (id, d) => {
        await delay(250);
        const a = accounts.find((x) => x.id === id);
        if (!a) return { ok: false, error: 'Account nicht gefunden.' };
        a.label = d.label; a.username = d.username;
        return { ok: true };
      },
      remove: async (id) => { accounts = accounts.filter((a) => a.id !== id); return { ok: true }; },
      switchTo: async (id) => {
        const steps = ['Riot Client wird beendet…', 'Riot Client wird gestartet…', 'Anmeldedaten werden eingegeben…'];
        const stepMs = params.has('slow') ? 4000 : 900;
        for (const step of steps) { emit({ state: 'working', step }); await delay(stepMs); }
        if (params.has('fail')) {
          emit({ state: 'error', step: 'Anmeldung fehlgeschlagen', message: 'Riot Client hat nicht geantwortet (Timeout).' });
          return { ok: false, error: 'Timeout' };
        }
        const a = accounts.find((x) => x.id === id);
        if (a) a.lastUsed = Date.now();
        emit({ state: 'done', step: 'Angemeldet' });
        return { ok: true };
      },
      getSettings: async () => ({ ...settings }),
      setSettings: async (s) => { Object.assign(settings, s); return { ok: true, settings: { ...settings } }; },
      hide: () => { console.log('[mock] hide()'); setTimeout(() => shownCb && shownCb(), 700); },
      quit: () => console.log('[mock] quit()'),
      onStatus: (cb) => { statusCb = cb; },
      onShown: (cb) => { shownCb = cb; },
    };
  }

  const isMock = !window.api;
  if (isMock) {
    window.api = createMock();
    document.body.classList.add('preview');
  }
  const api = window.api;

  /* ------------------------------------------------------------------------
     DOM
     ------------------------------------------------------------------------ */
  const $ = (sel, root = document) => root.querySelector(sel);
  const el = {
    app: $('#app'),
    content: $('.content'),
    search: $('#search'),
    searchKbd: $('#search-kbd'),
    searchClear: $('#search-clear'),
    list: $('#list'),
    empty: $('#empty'),
    noMatch: $('#no-match'),
    noMatchTerm: $('#no-match-term'),
    btnAdd: $('#btn-add'),
    btnSettings: $('#btn-settings'),
    emptyAdd: $('#empty-add'),
    toast: $('#toast'),

    sheetAccount: $('#sheet-account'),
    accountForm: $('#account-form'),
    accountTitle: $('#account-title'),
    fLabel: $('#f-label'),
    fUsername: $('#f-username'),
    fPassword: $('#f-password'),
    btnEye: $('#btn-eye'),
    accountError: $('#account-error'),
    btnDelete: $('#btn-delete'),
    btnSave: $('#btn-save'),
    confirmDelete: $('#confirm-delete'),
    confirmName: $('#confirm-name'),
    btnDeleteCancel: $('#btn-delete-cancel'),
    btnDeleteConfirm: $('#btn-delete-confirm'),

    sheetSettings: $('#sheet-settings'),
    swStartup: $('#sw-startup'),
    hotkey: $('#hotkey'),
    hotkeyState: $('#hotkey-state'),
    settingsError: $('#settings-error'),
    btnQuit: $('#btn-quit'),
  };

  const reducedMotion = window.matchMedia('(prefers-reduced-motion: reduce)');

  /* ------------------------------------------------------------------------
     State
     ------------------------------------------------------------------------ */
  const state = {
    accounts: [],
    filter: '',
    selectedId: null,
    switching: null,     // { id, state, step, message }
    sheet: null,         // 'account' | 'settings' | null
    editingId: null,
    lastFocus: null,
  };

  /* ------------------------------------------------------------------------
     Helfer
     ------------------------------------------------------------------------ */
  function hueFromString(str) {
    let h = 0;
    for (let i = 0; i < str.length; i++) h = (h * 31 + str.charCodeAt(i)) >>> 0;
    return h % 360;
  }

  function initials(label) {
    const parts = label.trim().split(/[\s._-]+/).filter(Boolean);
    if (!parts.length) return '?';
    if (parts.length === 1) return parts[0].slice(0, 2).toUpperCase();
    return (parts[0][0] + parts[1][0]).toUpperCase();
  }

  function relativeTime(ts) {
    if (!ts) return '';
    const diff = Math.max(0, Date.now() - ts);
    const min = Math.round(diff / 60e3);
    if (min < 1) return 'gerade eben';
    if (min < 60) return `vor ${min} Min.`;
    const h = Math.round(min / 60);
    if (h < 24) return `vor ${h} Std.`;
    const d = Math.round(h / 24);
    if (d < 7) return d === 1 ? 'gestern' : `vor ${d} Tagen`;
    return new Date(ts).toLocaleDateString('de-DE');
  }

  function lastUsedId(accounts) {
    let best = null;
    for (const a of accounts) if (a.lastUsed && (!best || a.lastUsed > best.lastUsed)) best = a;
    return best ? best.id : null;
  }

  function visibleAccounts() {
    const q = state.filter.trim().toLowerCase();
    if (!q) return state.accounts;
    return state.accounts.filter((a) =>
      a.label.toLowerCase().includes(q) || a.username.toLowerCase().includes(q));
  }

  function svg(name) {
    switch (name) {
      case 'edit':
        return '<svg viewBox="0 0 20 20" aria-hidden="true" focusable="false"><path d="m13.2 3.8 3 3L7 16H4v-3l9.2-9.2Z" fill="none" stroke="currentColor" stroke-width="1.5" stroke-linejoin="round"/></svg>';
      case 'check':
        return '<svg viewBox="0 0 20 20" aria-hidden="true" focusable="false"><path d="m4.5 10.5 3.5 3.5 7.5-8" fill="none" stroke="currentColor" stroke-width="2.2" stroke-linecap="round" stroke-linejoin="round"/></svg>';
      case 'alert':
        return '<svg viewBox="0 0 20 20" aria-hidden="true" focusable="false"><path d="M10 5.5v5M10 13.6v.4" stroke="currentColor" stroke-width="2" stroke-linecap="round"/></svg>';
      case 'close':
        return '<svg viewBox="0 0 20 20" aria-hidden="true" focusable="false"><path d="m6 6 8 8M14 6l-8 8" stroke="currentColor" stroke-width="1.7" stroke-linecap="round"/></svg>';
      default: return '';
    }
  }

  let toastTimer = null;
  function toast(msg) {
    el.toast.textContent = msg;
    el.toast.classList.add('is-visible');
    clearTimeout(toastTimer);
    toastTimer = setTimeout(() => el.toast.classList.remove('is-visible'), 1800);
  }

  /* ------------------------------------------------------------------------
     Rendering
     ------------------------------------------------------------------------ */
  function render() {
    const visible = visibleAccounts();
    const lastId = lastUsedId(state.accounts);
    const hasFilter = state.filter.trim().length > 0;

    // Auswahl absichern
    if (!visible.some((a) => a.id === state.selectedId)) {
      state.selectedId = visible.length ? visible[0].id : null;
    }

    el.empty.hidden = state.accounts.length > 0;
    el.noMatch.hidden = !(state.accounts.length > 0 && visible.length === 0);
    el.noMatchTerm.textContent = `„${state.filter.trim()}“`;
    el.searchClear.hidden = !hasFilter;
    el.searchKbd.classList.toggle('is-hidden', hasFilter || document.activeElement === el.search);

    const frag = document.createDocumentFragment();
    visible.forEach((a, i) => {
      const li = document.createElement('li');
      li.className = 'row';
      li.id = 'acc-' + a.id;
      li.dataset.id = a.id;
      li.setAttribute('role', 'option');
      li.setAttribute('aria-selected', a.id === state.selectedId ? 'true' : 'false');
      li.style.setProperty('--i', String(i));
      const isLast = a.id === lastId;
      const ariaLabel = `${a.label}, ${a.username}${isLast ? ', zuletzt genutzt' : ''}${!hasFilter && i < 9 ? `, Taste ${i + 1}` : ''}`;
      li.setAttribute('aria-label', ariaLabel);

      const avatar = document.createElement('span');
      avatar.className = 'avatar';
      avatar.setAttribute('aria-hidden', 'true');
      avatar.style.setProperty('--hue', String(hueFromString(a.label)));
      avatar.textContent = initials(a.label);

      const meta = document.createElement('span');
      meta.className = 'meta';
      const label = document.createElement('span');
      label.className = 'label';
      const labelText = document.createElement('span');
      labelText.className = 'label-text';
      labelText.textContent = a.label;
      label.appendChild(labelText);
      if (isLast) {
        const badge = document.createElement('span');
        badge.className = 'badge';
        badge.textContent = 'Zuletzt';
        badge.title = 'Zuletzt genutzt ' + relativeTime(a.lastUsed);
        label.appendChild(badge);
      }
      if (a.hasSession) {
        const sb = document.createElement('span');
        sb.className = 'badge';
        sb.textContent = 'Sitzung';
        sb.title = 'Wechsel ohne Passwort-Eingabe möglich';
        label.appendChild(sb);
      }
      const user = document.createElement('span');
      user.className = 'user';
      user.textContent = a.username;
      meta.append(label, user);

      const edit = document.createElement('button');
      edit.className = 'row-edit';
      edit.type = 'button';
      edit.dataset.edit = a.id;
      edit.setAttribute('aria-label', `${a.label} bearbeiten`);
      edit.title = 'Bearbeiten (Strg+E)';
      edit.tabIndex = -1;
      edit.innerHTML = svg('edit');

      const hint = document.createElement('kbd');
      hint.className = 'hint' + (hasFilter || i >= 9 ? ' is-hidden' : '');
      hint.setAttribute('aria-hidden', 'true');
      hint.textContent = i < 9 ? String(i + 1) : '';

      li.append(avatar, meta, edit, hint);

      if (state.switching && state.switching.id === a.id) {
        li.classList.add('is-busy');
        li.appendChild(buildStatus(state.switching));
      }
      frag.appendChild(li);
    });

    el.list.replaceChildren(frag);
    el.search.setAttribute('aria-activedescendant', state.selectedId ? 'acc-' + state.selectedId : '');
    scrollSelectedIntoView();
  }

  function buildStatus(s) {
    const box = document.createElement('div');
    box.className = 'status' + (s.state === 'error' ? ' is-error' : '');
    box.setAttribute('role', 'status');
    box.setAttribute('aria-live', 'polite');

    const icon = document.createElement('span');
    icon.className = 'status-icon';
    const text = document.createElement('span');
    text.className = 'status-text';
    const step = document.createElement('span');
    step.className = 'status-step';
    step.textContent = s.step || '';
    const msg = document.createElement('span');
    msg.className = 'status-msg';
    text.append(step, msg);
    box.append(icon, text);

    if (s.state === 'working') {
      icon.innerHTML = '<span class="spinner"></span>';
      msg.textContent = s.message || 'Bitte warten…';
      const bar = document.createElement('span');
      bar.className = 'status-progress';
      box.appendChild(bar);
    } else if (s.state === 'done') {
      icon.innerHTML = `<span class="check">${svg('check')}</span>`;
      msg.textContent = s.message || 'Fenster schließt sich.';
    } else if (s.state === 'error') {
      icon.innerHTML = `<span class="err-icon">${svg('alert')}</span>`;
      msg.textContent = s.message || 'Unbekannter Fehler';
      msg.title = msg.textContent;
      const actions = document.createElement('span');
      actions.className = 'status-actions';
      const retry = document.createElement('button');
      retry.type = 'button';
      retry.className = 'btn btn-sm btn-primary';
      retry.dataset.retry = s.id;
      retry.textContent = 'Erneut versuchen';
      const close = document.createElement('button');
      close.type = 'button';
      close.className = 'btn btn-sm btn-ghost';
      close.dataset.dismiss = '1';
      close.textContent = 'Schließen';
      close.title = 'Fehler ausblenden (Esc)';
      actions.append(close, retry);
      box.appendChild(actions);
    }
    return box;
  }

  function updateStatusDOM() {
    const s = state.switching;
    if (!s) return;
    const li = el.list.querySelector(`[data-id="${CSS.escape(s.id)}"]`);
    if (!li) return;
    const old = li.querySelector('.status');
    if (old && old.dataset.state === s.state) {
      old.querySelector('.status-step').textContent = s.step || '';
      if (s.state === 'working') old.querySelector('.status-msg').textContent = s.message || 'Bitte warten…';
      return;
    }
    const fresh = buildStatus(s);
    fresh.dataset.state = s.state;
    if (old) old.replaceWith(fresh); else li.appendChild(fresh);
    li.classList.add('is-busy');
  }

  function scrollSelectedIntoView() {
    if (!state.selectedId) return;
    const li = el.list.querySelector(`[data-id="${CSS.escape(state.selectedId)}"]`);
    if (li) li.scrollIntoView({ block: 'nearest', behavior: reducedMotion.matches ? 'auto' : 'smooth' });
  }

  function select(id) {
    if (state.selectedId === id) return;
    const prev = el.list.querySelector('[aria-selected="true"]');
    if (prev) prev.setAttribute('aria-selected', 'false');
    state.selectedId = id;
    const next = el.list.querySelector(`[data-id="${CSS.escape(id)}"]`);
    if (next) next.setAttribute('aria-selected', 'true');
    el.search.setAttribute('aria-activedescendant', id ? 'acc-' + id : '');
    scrollSelectedIntoView();
  }

  function moveSelection(delta) {
    const visible = visibleAccounts();
    if (!visible.length) return;
    const idx = visible.findIndex((a) => a.id === state.selectedId);
    const next = idx < 0 ? 0 : (idx + delta + visible.length) % visible.length;
    select(visible[next].id);
  }

  /* ------------------------------------------------------------------------
     Daten laden
     ------------------------------------------------------------------------ */
  async function reload({ selectLast = false } = {}) {
    try {
      state.accounts = await api.list();
    } catch (e) {
      state.accounts = [];
      toast('Accounts konnten nicht geladen werden.');
    }
    if (selectLast || !state.selectedId) {
      state.selectedId = lastUsedId(state.accounts) || (state.accounts[0] && state.accounts[0].id) || null;
    }
    render();
  }

  /* ------------------------------------------------------------------------
     Wechseln
     ------------------------------------------------------------------------ */
  async function switchTo(id) {
    if (state.switching && state.switching.state === 'working') return;
    const acc = state.accounts.find((a) => a.id === id);
    if (!acc) return;
    select(id);
    state.switching = { id, state: 'working', step: 'Wechsel wird vorbereitet…', message: '' };
    render();

    let res;
    try {
      res = await api.switchTo(id);
    } catch (e) {
      res = { ok: false, error: String(e && e.message || e) };
    }
    if (!state.switching || state.switching.id !== id) return;

    if (!res || !res.ok) {
      if (state.switching.state !== 'error') {
        setStatus({ state: 'error', step: 'Wechsel fehlgeschlagen', message: (res && res.error) || 'Unbekannter Fehler' });
      }
    } else if (state.switching.state === 'working') {
      // Backend hat kein 'done'-Event geschickt → selbst abschließen
      setStatus({ state: 'done', step: 'Angemeldet' });
    }
  }

  let doneTimer = null;
  function setStatus(s) {
    if (!state.switching) return;
    state.switching = { ...state.switching, ...s };
    updateStatusDOM();
    if (s.state === 'done') {
      const acc = state.accounts.find((a) => a.id === state.switching.id);
      if (acc) acc.lastUsed = Date.now();
      clearTimeout(doneTimer);
      doneTimer = setTimeout(() => {
        state.switching = null;
        api.hide();
        render();
      }, reducedMotion.matches ? 500 : 900);
    }
  }

  function dismissStatus() {
    if (!state.switching || state.switching.state === 'working') return;
    state.switching = null;
    render();
    el.search.focus();
  }

  /* ------------------------------------------------------------------------
     Sheets
     ------------------------------------------------------------------------ */
  function sheetEl(name) { return name === 'account' ? el.sheetAccount : el.sheetSettings; }

  function openSheet(name) {
    if (state.sheet) return;
    state.sheet = name;
    state.lastFocus = document.activeElement;
    clearTimeout(toastTimer);
    el.toast.classList.remove('is-visible');
    const sheet = sheetEl(name);
    sheet.hidden = false;
    sheet.classList.remove('is-closing');
    el.search.setAttribute('aria-expanded', 'false');
    const first = sheet.querySelector('input:not([readonly]), button:not([data-close])');
    requestAnimationFrame(() => (first || sheet).focus());
  }

  function closeSheet() {
    if (!state.sheet) return;
    const sheet = sheetEl(state.sheet);
    state.sheet = null;
    stopRecording(false);
    const finish = () => {
      sheet.hidden = true;
      sheet.classList.remove('is-closing');
      el.search.setAttribute('aria-expanded', 'true');
      el.search.focus();
      render();
    };
    if (reducedMotion.matches) finish();
    else {
      sheet.classList.add('is-closing');
      setTimeout(finish, 180);
    }
  }

  // --- Account-Sheet
  function openAccountSheet(id = null) {
    if (state.switching && state.switching.state === 'working') return;
    state.editingId = id;
    const acc = id ? state.accounts.find((a) => a.id === id) : null;
    el.accountTitle.textContent = acc ? 'Account bearbeiten' : 'Account hinzufügen';
    el.fLabel.value = acc ? acc.label : '';
    el.fUsername.value = acc ? acc.username : '';
    el.fPassword.value = '';
    el.fPassword.placeholder = acc ? 'Leer lassen = unverändert' : '••••••••';
    el.fPassword.required = !acc;
    el.fPassword.type = 'password';
    el.btnEye.setAttribute('aria-pressed', 'false');
    el.btnEye.setAttribute('aria-label', 'Passwort anzeigen');
    el.btnDelete.hidden = !acc;
    el.confirmDelete.hidden = true;
    const sf = document.getElementById('session-field');
    sf.hidden = !acc || typeof api.saveSession !== 'function';
    if (acc) updateSessionStatus(acc);
    el.btnSave.disabled = false;
    el.btnSave.textContent = 'Speichern';
    el.accountError.hidden = true;
    for (const f of [el.fLabel, el.fUsername, el.fPassword]) f.removeAttribute('aria-invalid');
    openSheet('account');
  }

  function updateSessionStatus(acc) {
    document.getElementById('session-status').textContent = acc.hasSession ? 'Sitzung gespeichert ✓' : 'Noch keine Sitzung';
  }

  async function saveSession() {
    const id = state.editingId;
    if (!id) return;
    const btn = document.getElementById('btn-session');
    btn.disabled = true;
    let res;
    try { res = await api.saveSession(id); } catch (err) { res = { ok: false, error: String(err && err.message || err) }; }
    btn.disabled = false;
    if (!res || !res.ok) return showAccountError((res && res.error) || 'Sitzung konnte nicht gespeichert werden.');
    el.accountError.hidden = true;
    await reload();
    const acc = state.accounts.find((a) => a.id === id);
    if (acc) updateSessionStatus(acc);
    toast('Sitzung gespeichert');
  }

  function showAccountError(msg, field) {
    el.accountError.textContent = msg;
    el.accountError.hidden = false;
    if (field) { field.setAttribute('aria-invalid', 'true'); field.focus(); }
  }

  async function submitAccount(e) {
    e.preventDefault();
    if (!el.confirmDelete.hidden) return;
    const label = el.fLabel.value.trim();
    const username = el.fUsername.value.trim();
    const password = el.fPassword.value;
    el.accountError.hidden = true;
    for (const f of [el.fLabel, el.fUsername, el.fPassword]) f.removeAttribute('aria-invalid');

    if (!label) return showAccountError('Bitte eine Bezeichnung angeben.', el.fLabel);
    if (!username) return showAccountError('Bitte den Riot-Benutzernamen angeben.', el.fUsername);
    if (!state.editingId && !password) return showAccountError('Bitte ein Passwort angeben.', el.fPassword);

    el.btnSave.disabled = true;
    el.btnSave.textContent = 'Speichern…';
    let res;
    try {
      if (state.editingId) {
        const payload = { label, username };
        if (password) payload.password = password;
        res = await api.update(state.editingId, payload);
      } else {
        res = await api.add({ label, username, password });
      }
    } catch (err) {
      res = { ok: false, error: String(err && err.message || err) };
    }
    el.btnSave.disabled = false;
    el.btnSave.textContent = 'Speichern';

    if (!res || !res.ok) return showAccountError((res && res.error) || 'Speichern fehlgeschlagen.');

    const wasEditing = !!state.editingId;
    const newId = !wasEditing && res.account ? res.account.id : state.editingId;
    el.fPassword.value = '';
    closeSheet();
    await reload();
    if (newId && state.accounts.some((a) => a.id === newId)) select(newId);
    toast(wasEditing ? 'Änderungen gespeichert' : `„${label}“ hinzugefügt`);
  }

  async function confirmDelete() {
    const id = state.editingId;
    if (!id) return;
    const acc = state.accounts.find((a) => a.id === id);
    el.btnDeleteConfirm.disabled = true;
    try { await api.remove(id); } catch (e) { /* ignorieren, Liste wird neu geladen */ }
    el.btnDeleteConfirm.disabled = false;
    closeSheet();
    state.selectedId = null;
    await reload({ selectLast: true });
    toast(acc ? `„${acc.label}“ gelöscht` : 'Account gelöscht');
  }

  // --- Einstellungen
  const MOD_ORDER = ['Control', 'Alt', 'Shift', 'Super'];
  let recording = false;
  let hotkeyBefore = '';

  function displayAccelerator(acc) {
    if (!acc) return '';
    return acc.split('+').map((p) => {
      if (p === 'Control' || p === 'CommandOrControl' || p === 'CmdOrCtrl') return 'Strg';
      if (p === 'Super') return 'Win';
      return p;
    }).join(' + ');
  }

  function keyFromEvent(e) {
    const code = e.code || '';
    if (/^(Control|Shift|Alt|Meta)(Left|Right)?$/.test(code) || ['Control', 'Shift', 'Alt', 'Meta', 'OS'].includes(e.key)) return null;
    if (/^Key[A-Z]$/.test(code)) return code.slice(3);
    if (/^Digit[0-9]$/.test(code)) return code.slice(5);
    if (/^Numpad[0-9]$/.test(code)) return 'num' + code.slice(6);
    if (/^F([1-9]|1[0-9]|2[0-4])$/.test(code)) return code;
    const map = {
      Space: 'Space', Enter: 'Enter', Tab: 'Tab', Backspace: 'Backspace', Delete: 'Delete', Insert: 'Insert',
      Home: 'Home', End: 'End', PageUp: 'PageUp', PageDown: 'PageDown',
      ArrowUp: 'Up', ArrowDown: 'Down', ArrowLeft: 'Left', ArrowRight: 'Right',
      NumpadAdd: 'numadd', NumpadSubtract: 'numsub', NumpadMultiply: 'nummult', NumpadDivide: 'numdiv', NumpadDecimal: 'numdec',
      Minus: '-', Equal: '=', BracketLeft: '[', BracketRight: ']', Semicolon: ';', Quote: "'", Backquote: '`',
      Backslash: '\\', Comma: ',', Period: '.', Slash: '/',
    };
    if (map[code]) return map[code];
    if (e.key && e.key.length === 1 && e.key.trim()) return e.key.toUpperCase();
    return null;
  }

  function modsFromEvent(e) {
    const mods = [];
    if (e.ctrlKey) mods.push('Control');
    if (e.altKey) mods.push('Alt');
    if (e.shiftKey) mods.push('Shift');
    if (e.metaKey) mods.push('Super');
    return mods.sort((a, b) => MOD_ORDER.indexOf(a) - MOD_ORDER.indexOf(b));
  }

  function startRecording() {
    if (recording) return;
    recording = true;
    hotkeyBefore = el.hotkey.value;
    el.hotkey.classList.add('is-recording');
    el.hotkeyState.classList.add('is-recording');
    el.hotkeyState.textContent = 'Aufnahme…';
    el.hotkey.value = 'Kombination drücken';
    el.settingsError.hidden = true;
  }

  function stopRecording(restore = true) {
    if (!recording) return;
    recording = false;
    el.hotkey.classList.remove('is-recording');
    el.hotkeyState.classList.remove('is-recording');
    el.hotkeyState.textContent = '';
    if (restore) el.hotkey.value = hotkeyBefore;
  }

  async function onHotkeyKeydown(e) {
    if (!recording) {
      if (e.key === 'Enter' || e.key === ' ') { e.preventDefault(); startRecording(); }
      return; // Esc/Tab etc. normal weiterreichen
    }
    e.preventDefault();
    e.stopPropagation();
    if (e.key === 'Escape') { stopRecording(true); return; }
    const mods = modsFromEvent(e);
    const key = keyFromEvent(e);
    if (!key) {
      el.hotkey.value = mods.length ? displayAccelerator(mods.join('+')) + ' + …' : 'Kombination drücken';
      return;
    }
    if (!mods.length) {
      el.hotkey.value = 'Mit Strg, Alt oder Shift kombinieren';
      return;
    }
    const accelerator = [...mods, key].join('+');
    stopRecording(false);
    el.hotkey.value = displayAccelerator(accelerator);
    el.hotkey.dataset.accelerator = accelerator;
    await saveSettings({ hotkey: accelerator });
  }

  async function saveSettings(patch) {
    el.settingsError.hidden = true;
    let res;
    try { res = await api.setSettings(patch); }
    catch (err) { res = { ok: false, error: String(err && err.message || err) }; }
    if (!res || !res.ok) {
      el.settingsError.textContent = (res && res.error) || 'Einstellung konnte nicht gespeichert werden.';
      el.settingsError.hidden = false;
      await loadSettings();
      return false;
    }
    applySettings(res.settings);
    el.hotkeyState.textContent = 'Gespeichert';
    setTimeout(() => { if (!recording) el.hotkeyState.textContent = ''; }, 1500);
    return true;
  }

  function applySettings(s) {
    if (!s) return;
    el.swStartup.setAttribute('aria-checked', s.launchAtStartup ? 'true' : 'false');
    el.hotkey.value = displayAccelerator(s.hotkey || '');
    el.hotkey.dataset.accelerator = s.hotkey || '';
  }

  async function loadSettings() {
    try { applySettings(await api.getSettings()); }
    catch (e) { el.settingsError.textContent = 'Einstellungen konnten nicht geladen werden.'; el.settingsError.hidden = false; }
  }

  async function openSettingsSheet() {
    if (state.switching && state.switching.state === 'working') return;
    el.settingsError.hidden = true;
    el.hotkeyState.textContent = '';
    await loadSettings();
    openSheet('settings');
  }

  /* ------------------------------------------------------------------------
     Fokus-Falle im Sheet
     ------------------------------------------------------------------------ */
  function trapTab(e, sheet) {
    const focusables = [...sheet.querySelectorAll('button:not([hidden]):not(:disabled), input:not([hidden]), [tabindex]:not([tabindex="-1"])')]
      .filter((n) => n.offsetParent !== null);
    if (!focusables.length) return;
    const first = focusables[0];
    const last = focusables[focusables.length - 1];
    if (e.shiftKey && document.activeElement === first) { e.preventDefault(); last.focus(); }
    else if (!e.shiftKey && document.activeElement === last) { e.preventDefault(); first.focus(); }
  }

  /* ------------------------------------------------------------------------
     Tastatur
     ------------------------------------------------------------------------ */
  document.addEventListener('keydown', (e) => {
    // --- Sheet offen
    if (state.sheet) {
      const sheet = sheetEl(state.sheet);
      if (e.key === 'Escape') {
        e.preventDefault();
        if (!el.confirmDelete.hidden) { el.confirmDelete.hidden = true; el.btnDelete.focus(); }
        else closeSheet();
        return;
      }
      if (e.key === 'Tab') trapTab(e, sheet);
      return;
    }

    const busy = state.switching && state.switching.state === 'working';
    const ctrl = e.ctrlKey || e.metaKey;

    if (e.key === 'Escape') {
      e.preventDefault();
      if (state.switching && state.switching.state === 'error') return dismissStatus();
      if (busy) return;
      api.hide();
      return;
    }
    if (busy) { if (!e.key.startsWith('F') || e.key.length === 1) e.preventDefault(); return; }

    if (ctrl && (e.key === 'n' || e.key === 'N')) { e.preventDefault(); openAccountSheet(); return; }
    if ((ctrl && (e.key === 'e' || e.key === 'E')) || e.key === 'F2') {
      e.preventDefault();
      if (state.selectedId) openAccountSheet(state.selectedId);
      return;
    }
    if (ctrl && e.key === ',') { e.preventDefault(); openSettingsSheet(); return; }

    if (e.key === 'ArrowDown') { e.preventDefault(); moveSelection(1); return; }
    if (e.key === 'ArrowUp') { e.preventDefault(); moveSelection(-1); return; }
    if (e.key === 'Home') { e.preventDefault(); const v = visibleAccounts(); if (v.length) select(v[0].id); return; }
    if (e.key === 'End') { e.preventDefault(); const v = visibleAccounts(); if (v.length) select(v[v.length - 1].id); return; }

    if (e.key === 'Enter') {
      e.preventDefault();
      if (state.switching && state.switching.state === 'error') return switchTo(state.switching.id);
      if (state.selectedId) switchTo(state.selectedId);
      return;
    }

    // Ziffern 1–9: Direktwechsel, solange kein Filter aktiv ist
    if (/^[1-9]$/.test(e.key) && !ctrl && !e.altKey && !state.filter) {
      const v = visibleAccounts();
      const target = v[Number(e.key) - 1];
      if (target) { e.preventDefault(); switchTo(target.id); }
      return;
    }

    if (e.key === '/' && document.activeElement !== el.search) {
      e.preventDefault();
      el.search.focus();
      el.search.select();
      return;
    }

    // Tippen filtert – Fokus ins Suchfeld lenken
    if (!ctrl && !e.altKey && e.key.length === 1 && document.activeElement !== el.search) {
      el.search.focus();
    }
  });

  /* ------------------------------------------------------------------------
     Events
     ------------------------------------------------------------------------ */
  function setFilter(v) {
    state.filter = v;
    el.search.value = v;
    render();
  }

  el.search.addEventListener('input', () => {
    state.filter = el.search.value;
    const v = visibleAccounts();
    state.selectedId = v.length ? v[0].id : null;
    render();
  });
  el.search.addEventListener('focus', () => el.searchKbd.classList.add('is-hidden'));
  el.search.addEventListener('blur', () => { if (!state.filter) el.searchKbd.classList.remove('is-hidden'); });
  el.searchClear.addEventListener('click', () => { setFilter(''); el.search.focus(); });

  el.list.addEventListener('click', (e) => {
    const retry = e.target.closest('[data-retry]');
    if (retry) { e.stopPropagation(); switchTo(retry.dataset.retry); return; }
    if (e.target.closest('[data-dismiss]')) { e.stopPropagation(); dismissStatus(); return; }
    if (e.target.closest('.status')) return;
    const edit = e.target.closest('[data-edit]');
    if (edit) { e.stopPropagation(); openAccountSheet(edit.dataset.edit); return; }
    const row = e.target.closest('.row');
    if (row) switchTo(row.dataset.id);
  });
  el.list.addEventListener('mousemove', (e) => {
    const row = e.target.closest('.row');
    if (row && !row.classList.contains('is-busy') && !(state.switching && state.switching.state === 'working')) select(row.dataset.id);
  });
  el.list.addEventListener('contextmenu', (e) => {
    const row = e.target.closest('.row');
    if (row) { e.preventDefault(); openAccountSheet(row.dataset.id); }
  });

  el.btnAdd.addEventListener('click', () => openAccountSheet());
  el.emptyAdd.addEventListener('click', () => openAccountSheet());
  el.btnSettings.addEventListener('click', openSettingsSheet);

  for (const sheet of [el.sheetAccount, el.sheetSettings]) {
    sheet.addEventListener('click', (e) => {
      if (e.target.closest('[data-close]')) closeSheet();
    });
  }

  el.accountForm.addEventListener('submit', submitAccount);
  el.btnEye.addEventListener('click', () => {
    const show = el.fPassword.type === 'password';
    el.fPassword.type = show ? 'text' : 'password';
    el.btnEye.setAttribute('aria-pressed', show ? 'true' : 'false');
    el.btnEye.setAttribute('aria-label', show ? 'Passwort verbergen' : 'Passwort anzeigen');
    el.fPassword.focus();
  });
  document.getElementById('btn-session').addEventListener('click', saveSession);
  el.btnDelete.addEventListener('click', () => {
    const acc = state.accounts.find((a) => a.id === state.editingId);
    el.confirmName.textContent = acc ? acc.label : '';
    el.confirmDelete.hidden = false;
    el.btnDeleteCancel.focus();
  });
  el.btnDeleteCancel.addEventListener('click', () => { el.confirmDelete.hidden = true; el.btnDelete.focus(); });
  el.btnDeleteConfirm.addEventListener('click', confirmDelete);

  el.swStartup.addEventListener('click', async () => {
    const next = el.swStartup.getAttribute('aria-checked') !== 'true';
    el.swStartup.setAttribute('aria-checked', next ? 'true' : 'false');
    await saveSettings({ launchAtStartup: next });
  });
  el.hotkey.addEventListener('click', startRecording);
  el.hotkey.addEventListener('keydown', onHotkeyKeydown);
  el.hotkey.addEventListener('blur', () => stopRecording(true));
  el.btnQuit.addEventListener('click', () => api.quit());

  // Fokusverlust: Suchfeld behält Fokus, wenn ins Leere geklickt wird
  el.app.addEventListener('mousedown', (e) => {
    if (state.sheet) return;
    if (e.target.closest('button, input, .row')) return;
    e.preventDefault();
    el.search.focus();
  });

  /* ------------------------------------------------------------------------
     Backend-Events
     ------------------------------------------------------------------------ */
  api.onStatus((s) => {
    if (!s || !state.switching) return;
    setStatus({ state: s.state, step: s.step, message: s.message || '' });
  });

  api.onShown(async () => {
    clearTimeout(doneTimer);
    state.switching = null;
    if (state.sheet) { const sh = sheetEl(state.sheet); state.sheet = null; sh.hidden = true; sh.classList.remove('is-closing'); stopRecording(false); }
    state.filter = '';
    el.search.value = '';
    state.selectedId = null;
    el.content && (el.content.scrollTop = 0);
    // Einblend-Animation erneut abspielen
    el.app.classList.add('is-replaying');
    void el.app.offsetWidth;
    el.app.classList.remove('is-replaying');
    await reload({ selectLast: true });
    el.search.focus();
  });

  /* ------------------------------------------------------------------------
     Start
     ------------------------------------------------------------------------ */
  (async () => {
    await reload({ selectLast: true });
    el.search.focus();
  })();
})();
