#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

use std::{
    fs,
    os::windows::process::CommandExt,
    path::PathBuf,
    process::{Command, Stdio},
    sync::atomic::{AtomicBool, AtomicU64, Ordering},
    thread::sleep,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use serde::{Deserialize, Serialize};
use tauri::{
    menu::{Menu, MenuItem},
    tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent},
    AppHandle, Emitter, Manager, State, WindowEvent,
};
use tauri_plugin_autostart::ManagerExt as _;
use tauri_plugin_global_shortcut::{GlobalShortcutExt, ShortcutState};

const DEFAULT_HOTKEY: &str = "Control+Alt+L";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Default)]
struct AppState {
    switching: AtomicBool,
    ignore_blur_until: AtomicU64,
}

// ---------- Datenmodell ----------
#[derive(Serialize, Deserialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Account {
    id: String,
    label: String,
    username: String,
    /// DPAPI-verschlüsselt, Base64
    password: String,
    last_used: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicAccount {
    id: String,
    label: String,
    username: String,
    last_used: Option<u64>,
    has_session: bool,
}

impl From<&Account> for PublicAccount {
    fn from(a: &Account) -> Self {
        Self { id: a.id.clone(), label: a.label.clone(), username: a.username.clone(), last_used: a.last_used, has_session: false }
    }
}

#[derive(Deserialize)]
struct NewAccount {
    label: String,
    username: String,
    password: String,
}

#[derive(Deserialize)]
struct AccountPatch {
    label: Option<String>,
    username: Option<String>,
    password: Option<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Settings {
    hotkey: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SettingsPatch {
    launch_at_startup: Option<bool>,
    hotkey: Option<String>,
}

#[derive(Serialize, Clone)]
struct Status {
    state: &'static str,
    step: String,
    message: Option<String>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------- Speicher (nur lokal) ----------
fn data_dir(app: &AppHandle) -> PathBuf {
    let d = app.path().app_data_dir().unwrap_or_else(|_| PathBuf::from("."));
    let _ = fs::create_dir_all(&d);
    d
}
fn accounts_path(app: &AppHandle) -> PathBuf { data_dir(app).join("accounts.json") }
fn settings_path(app: &AppHandle) -> PathBuf { data_dir(app).join("settings.json") }

fn load_accounts(app: &AppHandle) -> Vec<Account> {
    fs::read_to_string(accounts_path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
fn save_accounts(app: &AppHandle, a: &[Account]) -> Result<(), String> {
    let s = serde_json::to_string_pretty(a).map_err(|e| e.to_string())?;
    fs::write(accounts_path(app), s).map_err(|e| e.to_string())
}
fn load_settings(app: &AppHandle) -> Settings {
    fs::read_to_string(settings_path(app)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default()
}
fn current_hotkey(app: &AppHandle) -> String {
    load_settings(app).hotkey.unwrap_or_else(|| DEFAULT_HOTKEY.to_string())
}

// ---------- Windows DPAPI (nur für diesen Windows-Benutzer entschlüsselbar) ----------
mod dpapi {
    use windows::Win32::{
        Foundation::{HLOCAL, LocalFree},
        Security::Cryptography::{CryptProtectData, CryptUnprotectData, CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN},
    };

    unsafe fn take(blob: CRYPT_INTEGER_BLOB) -> Vec<u8> {
        let v = std::slice::from_raw_parts(blob.pbData, blob.cbData as usize).to_vec();
        let _ = LocalFree(HLOCAL(blob.pbData as _));
        v
    }

    pub fn protect(data: &[u8]) -> Result<Vec<u8>, String> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB::default();
            CryptProtectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
                .map_err(|e| e.to_string())?;
            Ok(take(out))
        }
    }

    pub fn unprotect(data: &[u8]) -> Result<Vec<u8>, String> {
        unsafe {
            let input = CRYPT_INTEGER_BLOB { cbData: data.len() as u32, pbData: data.as_ptr() as *mut u8 };
            let mut out = CRYPT_INTEGER_BLOB::default();
            CryptUnprotectData(&input, None, None, None, None, CRYPTPROTECT_UI_FORBIDDEN, &mut out)
                .map_err(|e| e.to_string())?;
            Ok(take(out))
        }
    }
}

fn encrypt(s: &str) -> Result<String, String> { dpapi::protect(s.as_bytes()).map(|v| B64.encode(v)) }
fn decrypt(s: &str) -> Result<String, String> {
    let raw = B64.decode(s).map_err(|e| e.to_string())?;
    String::from_utf8(dpapi::unprotect(&raw)?).map_err(|e| e.to_string())
}

// ---------- Fenster ----------
fn show_window(app: &AppHandle) {
    let Some(w) = app.get_webview_window("main") else { return };
    if let (Some(m), Ok(size)) = (w.primary_monitor().ok().flatten(), w.outer_size()) {
        let sf = m.scale_factor();
        let x = m.position().x + m.size().width as i32 - size.width as i32 - (12.0 * sf) as i32;
        let y = m.position().y + m.size().height as i32 - size.height as i32 - (56.0 * sf) as i32;
        let _ = w.set_position(tauri::PhysicalPosition::new(x, y));
    }
    app.state::<AppState>().ignore_blur_until.store(now_ms() + 400, Ordering::SeqCst);
    let _ = w.show();
    let _ = w.set_focus();
    let _ = w.emit("shown", ());
}

fn toggle_window(app: &AppHandle) {
    match app.get_webview_window("main") {
        Some(w) if w.is_visible().unwrap_or(false) => { let _ = w.hide(); }
        _ => show_window(app),
    }
}

fn register_hotkey(app: &AppHandle, accel: &str) -> Result<(), String> {
    let gs = app.global_shortcut();
    let _ = gs.unregister_all();
    gs.on_shortcut(accel, |app, _, ev| {
        if ev.state == ShortcutState::Pressed { toggle_window(app); }
    })
    .map_err(|e| e.to_string())
}

// ---------- Riot Client ----------
fn riot_client_path() -> Option<PathBuf> {
    let pd = std::env::var("ProgramData").unwrap_or_else(|_| "C:\\ProgramData".into());
    let json: Option<serde_json::Value> = fs::read_to_string(format!("{pd}\\Riot Games\\RiotClientInstalls.json"))
        .ok()
        .and_then(|s| serde_json::from_str(&s).ok());
    let mut cands: Vec<PathBuf> = Vec::new();
    if let Some(j) = json {
        for k in ["rc_default", "rc_live"] {
            if let Some(p) = j.get(k).and_then(|v| v.as_str()) { cands.push(p.into()); }
        }
    }
    cands.push("C:\\Riot Games\\Riot Client\\RiotClientServices.exe".into());
    cands.into_iter().find(|p| p.exists())
}

fn process_running(name: &str) -> bool {
    Command::new("tasklist")
        .args(["/FI", &format!("IMAGENAME eq {name}"), "/NH"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains(name))
        .unwrap_or(false)
}

fn kill_riot() {
    for n in [
        "LeagueClient.exe", "LeagueClientUx.exe", "LeagueClientUxRender.exe", "League of Legends.exe",
        "RiotClientServices.exe", "RiotClientUx.exe", "RiotClientUxRender.exe", "RiotClientCrashHandler.exe",
    ] {
        let _ = Command::new("taskkill").args(["/F", "/IM", n]).creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    sleep(Duration::from_millis(1200));
}

/// Löscht die gespeicherte Riot-Sitzung, damit der Login-Bildschirm erscheint.
fn clear_riot_session() {
    if let Ok(l) = std::env::var("LOCALAPPDATA") {
        let _ = fs::remove_file(format!("{l}\\Riot Games\\Riot Client\\Data\\RiotGamesPrivateSettings.yaml"));
    }
}

mod input {
    use windows::Win32::{
        Foundation::{BOOL, HWND, LPARAM},
        UI::{
            Input::KeyboardAndMouse::*,
            WindowsAndMessaging::*,
        },
    };

    unsafe extern "system" fn enum_cb(hwnd: HWND, lp: LPARAM) -> BOOL {
        let found = &mut *(lp.0 as *mut Option<HWND>);
        if IsWindowVisible(hwnd).as_bool() {
            let mut buf = [0u16; 64];
            let n = GetWindowTextW(hwnd, &mut buf);
            if n > 0 && String::from_utf16_lossy(&buf[..n as usize]) == "Riot Client" {
                *found = Some(hwnd);
                return BOOL(0);
            }
        }
        BOOL(1)
    }

    pub fn find_riot_window() -> Option<HWND> {
        let mut found: Option<HWND> = None;
        unsafe { let _ = EnumWindows(Some(enum_cb), LPARAM(&mut found as *mut _ as isize)); }
        found
    }

    pub fn focus(h: HWND) {
        unsafe {
            let _ = ShowWindow(h, SW_RESTORE);
            let _ = SetForegroundWindow(h);
        }
    }

    fn key(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
        INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 { ki: KEYBDINPUT { wVk: VIRTUAL_KEY(vk), wScan: scan, dwFlags: flags, time: 0, dwExtraInfo: 0 } },
        }
    }
    fn send(inputs: &[INPUT]) {
        unsafe { SendInput(inputs, std::mem::size_of::<INPUT>() as i32); }
    }

    /// Wartet, bis `h` das Vordergrundfenster ist. Holt es einmal selbst nach vorn,
    /// danach wird nur noch gewartet (kein Fokus-Klau, wenn der Nutzer woanders arbeitet).
    pub fn wait_foreground(h: HWND, timeout: std::time::Duration) -> Result<(), String> {
        let end = std::time::Instant::now() + timeout;
        let mut asked = false;
        loop {
            if unsafe { GetForegroundWindow() } == h { return Ok(()); }
            if !asked { focus(h); asked = true; }
            if std::time::Instant::now() > end {
                return Err("Das Riot-Client-Fenster war nicht im Vordergrund. Es wurde nichts eingegeben.".into());
            }
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }

    /// Tippt Text als Unicode-Zeichen – aber nur, solange das Riot-Fenster im Vordergrund ist.
    pub fn type_text(h: HWND, s: &str) -> Result<(), String> {
        for u in s.encode_utf16() {
            wait_foreground(h, std::time::Duration::from_secs(30))?;
            send(&[key(0, u, KEYEVENTF_UNICODE), key(0, u, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP)]);
            std::thread::sleep(std::time::Duration::from_millis(8));
        }
        Ok(())
    }
    pub fn press(h: HWND, vk: VIRTUAL_KEY) -> Result<(), String> {
        wait_foreground(h, std::time::Duration::from_secs(30))?;
        send(&[key(vk.0, 0, KEYBD_EVENT_FLAGS(0)), key(vk.0, 0, KEYEVENTF_KEYUP)]);
        Ok(())
    }
    pub const TAB: VIRTUAL_KEY = VK_TAB;
    pub const ENTER: VIRTUAL_KEY = VK_RETURN;
}

fn emit_status(app: &AppHandle, state: &'static str, step: &str, message: Option<String>) {
    let _ = app.emit("status", Status { state, step: step.to_string(), message });
}

// ---------- Login über die lokale Riot-Client-API (kein Fenster/Fokus nötig) ----------
fn riot_lockfile() -> Option<(u16, String)> {
    let l = std::env::var("LOCALAPPDATA").ok()?;
    let s = fs::read_to_string(format!("{l}\\Riot Games\\Riot Client\\Config\\lockfile")).ok()?;
    let p: Vec<&str> = s.trim().split(':').collect();
    if p.len() < 5 { return None; }
    Some((p[2].parse().ok()?, p[3].to_string()))
}

fn curl_quote(s: &str) -> String {
    format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""))
}

/// Lokaler HTTPS-Aufruf per curl.exe (liegt in Windows 10/11). Zugangsdaten gehen über stdin,
/// nie über die Kommandozeile.
fn riot_api(port: u16, pw: &str, method: &str, path: &str, body: &serde_json::Value) -> Option<(u16, String)> {
    use std::io::Write;
    let mut cfg = format!(
        "user = {}\nurl = {}\nrequest = {}\nheader = \"Content-Type: application/json\"\n",
        curl_quote(&format!("riot:{pw}")),
        curl_quote(&format!("https://127.0.0.1:{port}{path}")),
        curl_quote(method),
    );
    if !body.is_null() {
        cfg.push_str(&format!("data = {}\n", curl_quote(&body.to_string())));
    }
    let mut ch = Command::new("curl.exe")
        .args(["-s", "-k", "-m", "10", "-w", "\n%{http_code}", "-K", "-"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().ok()?;
    ch.stdin.take()?.write_all(cfg.as_bytes()).ok()?;
    let out = ch.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (b, c) = text.rsplit_once('\n')?;
    Some((c.trim().parse().ok()?, b.to_string()))
}

/// Ok(true) = angemeldet, Ok(false) = API nicht erreichbar/unbekannt (→ Fallback), Err = abgelehnt.
#[allow(dead_code)] // Endpunkt existiert im aktuellen Riot Client nicht mehr
fn login_via_api(username: &str, password: &str) -> Result<bool, String> {
    let deadline = Instant::now() + Duration::from_secs(45);
    let ok = |r: &Option<(u16, String)>| matches!(r, Some((200..=299, _)));
    while Instant::now() < deadline {
        if let Some((port, pw)) = riot_lockfile() {
            let init = serde_json::json!({"clientId": "riot-client", "trustLevels": ["always_trusted"]});
            if ok(&riot_api(port, &pw, "POST", "/rso-auth/v2/authorizations", &init)) {
                let body = serde_json::json!({"username": username, "password": password, "persistLogin": false, "type": "auth"});
                let r = riot_api(port, &pw, "PUT", "/rso-auth/v2/authorizations/riot-identity", &body);
                if let Some((200..=299, b)) = &r {
                    if b.contains("auth_failure") || b.contains("\"error\":\"") {
                        return Err("Anmeldung abgelehnt – Benutzername oder Passwort falsch?".into());
                    }
                    return Ok(true);
                }
            }
            let body = serde_json::json!({"username": username, "password": password, "persistLogin": false});
            if ok(&riot_api(port, &pw, "PUT", "/rso-auth/v1/session/credentials", &body)) { return Ok(true); }
        }
        sleep(Duration::from_millis(1000));
    }
    Ok(false)
}

// ---------- Gespeicherte Sitzungen (lokal, DPAPI-verschlüsselt) ----------
fn riot_settings_file() -> Option<PathBuf> {
    let l = std::env::var("LOCALAPPDATA").ok()?;
    Some(PathBuf::from(format!("{l}\\Riot Games\\Riot Client\\Data\\RiotGamesPrivateSettings.yaml")))
}

fn session_path(app: &AppHandle, id: &str) -> PathBuf {
    data_dir(app).join("sessions").join(format!("{id}.bin"))
}

fn store_session(app: &AppHandle, id: &str) -> Result<(), String> {
    let (port, pw) = riot_lockfile().ok_or("Der Riot Client läuft nicht. Bitte zuerst im Riot Client anmelden.")?;
    if !matches!(riot_api(port, &pw, "GET", "/rso-auth/v1/authorization", &serde_json::Value::Null), Some((200..=299, _))) {
        return Err("Im Riot Client ist niemand angemeldet. Bitte mit „Angemeldet bleiben“ einloggen.".into());
    }
    let f = riot_settings_file().ok_or("LOCALAPPDATA nicht gefunden.")?;
    let raw = fs::read(&f).map_err(|_| "Keine Sitzungsdatei gefunden. Bitte mit „Angemeldet bleiben“ einloggen.".to_string())?;
    let enc = dpapi::protect(&raw)?;
    let p = session_path(app, id);
    if let Some(d) = p.parent() { let _ = fs::create_dir_all(d); }
    fs::write(p, B64.encode(enc)).map_err(|e| e.to_string())
}

fn load_session(app: &AppHandle, id: &str) -> Option<Vec<u8>> {
    let s = fs::read_to_string(session_path(app, id)).ok()?;
    dpapi::unprotect(&B64.decode(s.trim()).ok()?).ok()
}

fn write_riot_session(blob: &[u8]) -> Result<(), String> {
    let f = riot_settings_file().ok_or("LOCALAPPDATA nicht gefunden.")?;
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    fs::write(f, blob).map_err(|e| e.to_string())
}

fn launch_riot(rc: &PathBuf) -> Result<(), String> {
    Command::new(rc)
        .args(["--launch-product=league_of_legends", "--launch-patchline=live"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
}

/// Wartet, bis der Riot Client eine gültige Anmeldung meldet.
fn wait_logged_in(timeout: Duration) -> bool {
    let end = Instant::now() + timeout;
    while Instant::now() < end {
        if let Some((port, pw)) = riot_lockfile() {
            if matches!(riot_api(port, &pw, "GET", "/rso-auth/v1/authorization", &serde_json::Value::Null), Some((200..=299, _))) {
                return true;
            }
        }
        sleep(Duration::from_millis(1000));
    }
    false
}

fn do_switch(app: &AppHandle, id: &str) -> Result<(), String> {
    let mut accounts = load_accounts(app);
    let idx = accounts.iter().position(|a| a.id == id).ok_or("Account nicht gefunden.")?;
    let rc = riot_client_path().ok_or("Riot Client wurde nicht gefunden. Ist League of Legends installiert?")?;
    let password = decrypt(&accounts[idx].password)?;
    let username = accounts[idx].username.clone();

    if process_running("League of Legends.exe") {
        return Err("Du bist gerade in einem Spiel – bitte erst das Spiel beenden.".into());
    }

    // Weg 1: gespeicherte Sitzung einspielen (kein Tippen, kein Fenster im Vordergrund nötig)
    let mut launched = false;
    if let Some(blob) = load_session(app, id) {
        emit_status(app, "working", "Gespeicherte Sitzung wird geladen…", None);
        kill_riot();
        if write_riot_session(&blob).is_ok() {
            launch_riot(&rc)?;
            launched = true;
            emit_status(app, "working", "Anmeldung läuft…", None);
            if wait_logged_in(Duration::from_secs(40)) {
                sleep(Duration::from_secs(4));
                let _ = store_session(app, id); // frische Tokens übernehmen
                accounts[idx].last_used = Some(now_ms());
                save_accounts(app, &accounts)?;
                return Ok(());
            }
            emit_status(app, "working", "Sitzung abgelaufen – melde per Eingabe an…", None);
        }
    }

    // Weg 2: Riot Client läuft schon → nur League-Client schließen und abmelden
    let mut soft = false;
    if launched {
        // Riot Client wurde bereits gestartet (Sitzung abgelaufen) → direkt zur Eingabe
    } else if let Some((port, pw)) = riot_lockfile() {
        emit_status(app, "working", "Abmelden…", None);
        for n in ["LeagueClient.exe", "LeagueClientUx.exe", "LeagueClientUxRender.exe"] {
            let _ = Command::new("taskkill").args(["/F", "/IM", n]).creation_flags(CREATE_NO_WINDOW)
                .stdout(Stdio::null()).stderr(Stdio::null()).status();
        }
        sleep(Duration::from_millis(800));
        soft = matches!(
            riot_api(port, &pw, "DELETE", "/rso-auth/v1/session", &serde_json::json!({})),
            Some((200..=299, _))
        );
        if soft { sleep(Duration::from_millis(800)); }
    }

    if !launched {
        if !soft {
            emit_status(app, "working", "Riot-Prozesse werden beendet…", None);
            kill_riot();
            clear_riot_session();
        }
        emit_status(app, "working", if soft { "League wird gestartet…" } else { "Riot Client wird gestartet…" }, None);
        launch_riot(&rc)?;
    }

    // Eingabe im Login-Fenster (nur solange es im Vordergrund ist)
    emit_status(app, "working", "Anmeldung wird eingegeben…", None);
    let deadline = Instant::now() + Duration::from_secs(60);
    let hwnd = loop {
        if let Some(h) = input::find_riot_window() { break h; }
        if Instant::now() > deadline {
            return Err("Das Riot-Client-Fenster wurde nicht rechtzeitig gefunden.".into());
        }
        sleep(Duration::from_millis(500));
    };
    sleep(Duration::from_millis(3500)); // Login-Formular laden lassen
    emit_status(app, "working", "Warte auf Riot-Fenster im Vordergrund…", None);
    input::wait_foreground(hwnd, Duration::from_secs(60))?;
    sleep(Duration::from_millis(400));
    input::type_text(hwnd, &username)?;
    sleep(Duration::from_millis(150));
    input::press(hwnd, input::TAB)?;
    sleep(Duration::from_millis(150));
    input::type_text(hwnd, &password)?;
    sleep(Duration::from_millis(200));
    input::press(hwnd, input::ENTER)?;

    accounts[idx].last_used = Some(now_ms());
    save_accounts(app, &accounts)?;
    Ok(())
}

// ---------- Commands ----------
#[tauri::command]
fn list_accounts(app: AppHandle) -> Vec<PublicAccount> {
    load_accounts(&app)
        .iter()
        .map(|a| PublicAccount { has_session: session_path(&app, &a.id).exists(), ..PublicAccount::from(a) })
        .collect()
}

#[tauri::command]
async fn save_session(app: AppHandle, id: String) -> serde_json::Value {
    let r = tauri::async_runtime::spawn_blocking(move || store_session(&app, &id))
        .await
        .unwrap_or_else(|e| Err(e.to_string()));
    match r {
        Ok(_) => serde_json::json!({"ok": true}),
        Err(e) => serde_json::json!({"ok": false, "error": e}),
    }
}

#[tauri::command]
fn add_account(app: AppHandle, a: NewAccount) -> serde_json::Value {
    let (label, username) = (a.label.trim().to_string(), a.username.trim().to_string());
    if label.is_empty() || username.is_empty() || a.password.is_empty() {
        return serde_json::json!({"ok": false, "error": "Bitte alle Felder ausfüllen."});
    }
    let res = encrypt(&a.password).and_then(|pw| {
        let acc = Account { id: uuid::Uuid::new_v4().to_string(), label, username, password: pw, last_used: None };
        let mut all = load_accounts(&app);
        all.push(acc.clone());
        save_accounts(&app, &all).map(|_| acc)
    });
    match res {
        Ok(acc) => serde_json::json!({"ok": true, "account": PublicAccount::from(&acc)}),
        Err(e) => serde_json::json!({"ok": false, "error": e}),
    }
}

#[tauri::command]
fn update_account(app: AppHandle, id: String, a: AccountPatch) -> serde_json::Value {
    let mut all = load_accounts(&app);
    let Some(acc) = all.iter_mut().find(|x| x.id == id) else {
        return serde_json::json!({"ok": false, "error": "Account nicht gefunden."});
    };
    if let Some(l) = a.label.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) { acc.label = l; }
    if let Some(u) = a.username.map(|s| s.trim().to_string()).filter(|s| !s.is_empty()) { acc.username = u; }
    if let Some(p) = a.password.filter(|s| !s.is_empty()) {
        match encrypt(&p) { Ok(e) => acc.password = e, Err(e) => return serde_json::json!({"ok": false, "error": e}) }
    }
    match save_accounts(&app, &all) {
        Ok(_) => serde_json::json!({"ok": true}),
        Err(e) => serde_json::json!({"ok": false, "error": e}),
    }
}

#[tauri::command]
fn remove_account(app: AppHandle, id: String) -> serde_json::Value {
    let mut all = load_accounts(&app);
    all.retain(|a| a.id != id);
    let _ = fs::remove_file(session_path(&app, &id));
    let _ = save_accounts(&app, &all);
    serde_json::json!({"ok": true})
}

#[tauri::command]
async fn switch_to(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<serde_json::Value, ()> {
    if state.switching.swap(true, Ordering::SeqCst) {
        return Ok(serde_json::json!({"ok": false, "error": "Es läuft bereits ein Wechsel."}));
    }
    let app2 = app.clone();
    let res = tauri::async_runtime::spawn_blocking(move || do_switch(&app2, &id)).await.unwrap_or_else(|e| Err(e.to_string()));
    state.switching.store(false, Ordering::SeqCst);
    Ok(match res {
        Ok(_) => { emit_status(&app, "done", "Angemeldet", None); serde_json::json!({"ok": true}) }
        Err(e) => { emit_status(&app, "error", "Fehler", Some(e.clone())); serde_json::json!({"ok": false, "error": e}) }
    })
}

#[tauri::command]
fn get_settings(app: AppHandle) -> serde_json::Value {
    serde_json::json!({
        "launchAtStartup": app.autolaunch().is_enabled().unwrap_or(false),
        "hotkey": current_hotkey(&app),
    })
}

#[tauri::command]
fn set_settings(app: AppHandle, s: SettingsPatch) -> serde_json::Value {
    if let Some(on) = s.launch_at_startup {
        let al = app.autolaunch();
        let _ = if on { al.enable() } else { al.disable() };
    }
    if let Some(hk) = s.hotkey {
        let old = current_hotkey(&app);
        if hk != old {
            if let Err(_) = register_hotkey(&app, &hk) {
                let _ = register_hotkey(&app, &old);
                return serde_json::json!({"ok": false, "error": "Dieser Hotkey ist ungültig oder bereits belegt."});
            }
            let _ = fs::write(settings_path(&app), serde_json::to_string(&Settings { hotkey: Some(hk) }).unwrap_or_default());
        }
    }
    serde_json::json!({"ok": true, "settings": get_settings(app)})
}

#[tauri::command]
fn hide_window(app: AppHandle) {
    if let Some(w) = app.get_webview_window("main") { let _ = w.hide(); }
}

#[tauri::command]
fn quit_app(app: AppHandle) { app.exit(0); }

// ---------- Start ----------
fn main() {
    tauri::Builder::default()
        .plugin(tauri_plugin_single_instance::init(|app, _, _| show_window(app)))
        .plugin(tauri_plugin_global_shortcut::Builder::new().build())
        .plugin(tauri_plugin_autostart::init(tauri_plugin_autostart::MacosLauncher::LaunchAgent, None))
        .manage(AppState::default())
        .invoke_handler(tauri::generate_handler![
            list_accounts, save_session, add_account, update_account, remove_account, switch_to,
            get_settings, set_settings, hide_window, quit_app
        ])
        .on_window_event(|window, event| {
            if let WindowEvent::Focused(false) = event {
                let st = window.state::<AppState>();
                if !st.switching.load(Ordering::SeqCst) && now_ms() > st.ignore_blur_until.load(Ordering::SeqCst) {
                    let _ = window.hide();
                }
            }
        })
        .setup(|app| {
            let handle = app.handle().clone();
            let menu = Menu::with_items(
                app,
                &[
                    &MenuItem::with_id(app, "open", "Öffnen", true, None::<&str>)?,
                    &MenuItem::with_id(app, "quit", "Beenden", true, None::<&str>)?,
                ],
            )?;
            TrayIconBuilder::new()
                .icon(app.default_window_icon().cloned().ok_or("kein Icon")?)
                .tooltip("LoL Switcher")
                .menu(&menu)
                .show_menu_on_left_click(false)
                .on_menu_event(|app, ev| match ev.id.as_ref() {
                    "open" => show_window(app),
                    "quit" => app.exit(0),
                    _ => {}
                })
                .on_tray_icon_event(|tray, ev| {
                    if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = ev {
                        toggle_window(tray.app_handle());
                    }
                })
                .build(app)?;
            let _ = register_hotkey(&handle, &current_hotkey(&handle));
            Ok(()) // Fenster bleibt versteckt (visible: false) → läuft minimiert im Tray
        })
        .run(tauri::generate_context!())
        .expect("Fehler beim Start");
}
