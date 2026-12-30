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
    let _ = w.unminimize();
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

/// Schließt nur den League-Client (nicht den Riot Client, nicht das Spiel).
fn close_league_client() {
    if !process_running("LeagueClient.exe") { return; }
    // Sauber über den Riot Client schließen – hart beendet blockiert League das Abmelden sekundenlang.
    let _ = rc_call("DELETE", LEAGUE_LAUNCHER, &serde_json::Value::Null);
    let gone = || (!process_running("LeagueClient.exe")).then_some(());
    if wait_for(Duration::from_secs(5), Duration::from_millis(200), gone).is_some() { return; }
    for n in ["LeagueClient.exe", "LeagueClientUx.exe", "LeagueClientUxRender.exe"] {
        let _ = Command::new("taskkill").args(["/F", "/IM", n]).creation_flags(CREATE_NO_WINDOW)
            .stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
}

/// Zugriff auf das Login-Formular des Riot Clients über Windows UI Automation.
/// Felder werden gezielt gesetzt und zurückgelesen – kein Tippen, kein Fensterfokus nötig.
mod form {
    use windows::{
        core::{Interface, BSTR, VARIANT},
        Win32::{
            Foundation::{BOOL, HWND, LPARAM},
            System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED},
            UI::{Accessibility::*, WindowsAndMessaging::*},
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

    fn find_riot_window() -> Option<HWND> {
        let mut found: Option<HWND> = None;
        unsafe { let _ = EnumWindows(Some(enum_cb), LPARAM(&mut found as *mut _ as isize)); }
        found
    }

    /// Holt das Riot-Fenster nach vorn, damit z. B. ein Captcha oder 2FA sichtbar ist.
    pub fn focus() {
        if let Some(h) = find_riot_window() {
            unsafe {
                if IsIconic(h).as_bool() { let _ = ShowWindow(h, SW_RESTORE); }
                let _ = SetForegroundWindow(h);
            }
        }
    }

    pub struct LoginForm {
        uia: IUIAutomation,
        root: IUIAutomationElement,
        username: IUIAutomationElement,
        password: IUIAutomationElement,
    }

    fn by_id(uia: &IUIAutomation, root: &IUIAutomationElement, id: &str) -> Option<IUIAutomationElement> {
        unsafe {
            let c = uia.CreatePropertyCondition(UIA_AutomationIdPropertyId, &VARIANT::from(BSTR::from(id))).ok()?;
            root.FindFirst(TreeScope_Descendants, &c).ok()
        }
    }
    fn value_pattern(e: &IUIAutomationElement) -> Option<IUIAutomationValuePattern> {
        unsafe { e.GetCurrentPattern(UIA_ValuePatternId).ok()?.cast().ok() }
    }
    fn value(e: &IUIAutomationElement) -> Option<String> {
        unsafe { value_pattern(e)?.CurrentValue().ok().map(|v| v.to_string()) }
    }
    fn set(e: &IUIAutomationElement, v: &str) -> bool {
        value_pattern(e).is_some_and(|p| unsafe { p.SetValue(&BSTR::from(v)).is_ok() })
    }

    /// Some, sobald beide Eingabefelder wirklich gerendert sind.
    pub fn find() -> Option<LoginForm> {
        let h = find_riot_window()?;
        unsafe {
            let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
            let uia: IUIAutomation = CoCreateInstance(&CUIAutomation, None, CLSCTX_INPROC_SERVER).ok()?;
            let root = uia.ElementFromHandle(h).ok()?;
            let username = by_id(&uia, &root, "username")?;
            let password = by_id(&uia, &root, "password")?;
            Some(LoginForm { uia, root, username, password })
        }
    }

    impl LoginForm {
        pub fn fill(&self, user: &str, pw: &str) -> bool { set(&self.username, user) && set(&self.password, pw) }

        /// Stehen die Daten noch im Formular? (Das Passwort liefert Windows nur maskiert → Länge.)
        pub fn is_filled(&self, user: &str, pw: &str) -> bool {
            value(&self.username).as_deref() == Some(user)
                && value(&self.password).is_some_and(|v| v.encode_utf16().count() == pw.encode_utf16().count())
        }

        pub fn is_empty(&self) -> bool { value(&self.username).is_some_and(|v| v.is_empty()) }

        /// Drückt den Anmelde-Knopf: der erste Knopf nach „Angemeldet bleiben“.
        /// Er ist nur aktiv, wenn das Formular die Daten übernommen hat.
        pub fn submit(&self) -> bool {
            self.try_submit().unwrap_or(false)
        }
        fn try_submit(&self) -> Option<bool> {
            unsafe {
                let all = self.root.FindAll(TreeScope_Descendants, &self.uia.CreateTrueCondition().ok()?).ok()?;
                let mut after = false;
                for i in 0..all.Length().ok()? {
                    let Ok(e) = all.GetElement(i) else { continue };
                    if after && e.CurrentControlType().ok() == Some(UIA_ButtonControlTypeId) {
                        if !e.CurrentIsEnabled().ok()?.as_bool() { return Some(false); }
                        let p: IUIAutomationInvokePattern = e.GetCurrentPattern(UIA_InvokePatternId).ok()?.cast().ok()?;
                        return Some(p.Invoke().is_ok());
                    }
                    if e.CurrentAutomationId().is_ok_and(|id| id.to_string() == "remember-me") { after = true; }
                }
                None
            }
        }
    }
}

/// Protokoll zur Fehlersuche (`switch.log` im Datenordner). Niemals Zugangsdaten hineinschreiben.
fn log(app: &AppHandle, msg: &str) {
    use std::io::Write;
    let p = data_dir(app).join("switch.log");
    if fs::metadata(&p).is_ok_and(|m| m.len() > 200_000) { let _ = fs::remove_file(&p); }
    if let Ok(mut f) = fs::OpenOptions::new().create(true).append(true).open(p) {
        let _ = writeln!(f, "{} {msg}", now_ms());
    }
}

fn emit_status(app: &AppHandle, state: &'static str, step: &str, message: Option<String>) {
    log(app, &format!("[{state}] {step} {}", message.as_deref().unwrap_or_default()));
    let _ = app.emit("status", Status { state, step: step.to_string(), message });
}

// ---------- Lokale Riot-Client-API ----------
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
/// nie über die Kommandozeile. HTTP-Code 0 = nicht erreichbar.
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
        .args(["-s", "-k", "-m", "5", "-w", "\n%{http_code}", "-K", "-"])
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null())
        .spawn().ok()?;
    ch.stdin.take()?.write_all(cfg.as_bytes()).ok()?;
    let out = ch.wait_with_output().ok()?;
    let text = String::from_utf8_lossy(&out.stdout).to_string();
    let (b, c) = text.rsplit_once('\n')?;
    Some((c.trim().parse().ok()?, b.to_string()))
}

/// Aufruf gegen den gerade laufenden Riot Client (Port/Passwort jedes Mal frisch aus dem Lockfile).
fn rc_call(method: &str, path: &str, body: &serde_json::Value) -> Option<(u16, serde_json::Value)> {
    let (port, pw) = riot_lockfile()?;
    let (code, text) = riot_api(port, &pw, method, path, body)?;
    if code == 0 { return None; }
    Some((code, serde_json::from_str(&text).unwrap_or(serde_json::Value::Null)))
}
fn rc_get(path: &str) -> Option<(u16, serde_json::Value)> { rc_call("GET", path, &serde_json::Value::Null) }

const LEAGUE_LAUNCHER: &str = "/product-launcher/v1/products/league_of_legends/patchlines/live";
const PSL_SESSION: &str = "/player-session-lifecycle/v1/session";

/// Riot Client läuft (auch im Hintergrundmodus ohne Fenster).
fn rc_alive() -> bool { rc_get("/riotclient/app-name").is_some() }

/// Riot Client läuft im vollen Modus – nur dann sind die Login-Plugins geladen.
fn rc_full() -> bool {
    matches!(rc_get("/rso-auth/configuration/v3/ready-state"), Some((200, v)) if v["ready"] == true)
}

#[derive(Debug)]
enum Auth {
    LoggedIn(String),
    LoginForm,
    Multifactor,
    Busy,
}

fn auth_state() -> Auth {
    let state = match rc_get(PSL_SESSION) {
        Some((200, v)) => v["loginState"].as_str().unwrap_or_default().to_string(),
        _ => String::new(),
    };
    match state.as_str() {
        "PendingAuthentication" | "PendingSignInStrategy" | "PendingLoginStrategy" | "ReauthenticationRequired" => {
            return Auth::LoginForm
        }
        "PendingMultifactor" => return Auth::Multifactor,
        _ => {}
    }
    if let Some((200, v)) = rc_get("/riot-client-auth/v1/userinfo") {
        if let Some(u) = v["preferred_username"].as_str().filter(|u| !u.is_empty()) {
            return Auth::LoggedIn(u.to_string());
        }
    }
    if state.is_empty() && matches!(rc_get("/rso-auth/v1/session"), Some((200, v)) if v["type"] == "needs_credentials") {
        return Auth::LoginForm;
    }
    Auth::Busy
}

fn same_user(a: &str, b: &str) -> bool { a.trim().eq_ignore_ascii_case(b.trim()) }

/// Meldet ab, ohne den Riot Client zu beenden. Mehrere Wege, falls einer nicht greift.
fn logout(attempt: u32) {
    let path = match attempt {
        0 => PSL_SESSION,
        1 => "/rso-auth/v1/session",
        _ => "/rso-auth/v1/authorization",
    };
    let _ = rc_call("DELETE", path, &serde_json::Value::Null);
}

fn login_error() -> Option<String> {
    let (_, v) = rc_get("/rso-authenticator/v1/authentication")?;
    v["error"].as_str().filter(|e| !e.is_empty()).map(str::to_string)
}

fn login_error_text(e: &str) -> String {
    match e {
        "auth_failure" => "Anmeldung abgelehnt – Benutzername oder Passwort falsch.".into(),
        "rate_limited" => "Zu viele Anmeldeversuche – bitte kurz warten und erneut versuchen.".into(),
        _ => format!("Anmeldung fehlgeschlagen ({e})."),
    }
}

fn wait_for<T>(timeout: Duration, every: Duration, mut f: impl FnMut() -> Option<T>) -> Option<T> {
    let end = Instant::now() + timeout;
    loop {
        if let Some(v) = f() { return Some(v); }
        if Instant::now() > end { return None; }
        sleep(every);
    }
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
    if !rc_alive() { return Err("Der Riot Client läuft nicht. Bitte zuerst im Riot Client anmelden.".into()); }
    if !matches!(rc_get("/rso-auth/v1/authorization"), Some((200..=299, _))) {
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

/// Startet den Riot Client bzw. reicht die Argumente an die laufende Instanz weiter
/// (holt ihn dabei aus dem Hintergrundmodus).
fn start_riot(rc: &PathBuf, league: bool) -> Result<(), String> {
    let args: &[&str] = if league { &["--launch-product=league_of_legends", "--launch-patchline=live"] } else { &[] };
    Command::new(rc)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null())
        .spawn()
        .map(|_| ())
        .map_err(|e| e.to_string())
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

    // 1. Riot Client bereitstellen – ein laufender Client wird nie beendet.
    if !rc_alive() {
        emit_status(app, "working", "Riot Client wird gestartet…", None);
        // Kaltstart: gespeicherte Sitzung vorher einspielen, dann ist kein Tippen nötig.
        if let Some(blob) = load_session(app, id) { let _ = write_riot_session(&blob); }
        start_riot(&rc, false)?;
    } else if !rc_full() {
        emit_status(app, "working", "Riot Client wird geöffnet…", None);
        start_riot(&rc, false)?;
    }
    wait_for(Duration::from_secs(120), Duration::from_millis(400), || rc_full().then_some(()))
        .ok_or("Der Riot Client hat nicht rechtzeitig reagiert.")?;

    // 2. Anmeldestatus: richtiger Account → fertig, anderer Account → nur abmelden.
    emit_status(app, "working", "Anmeldestatus wird geprüft…", None);
    let deadline = Instant::now() + Duration::from_secs(45);
    let mut logout_attempts = 0;
    let mut last_logout: Option<Instant> = None;
    loop {
        match auth_state() {
            Auth::LoggedIn(u) if same_user(&u, &username) => return finish_switch(app, &rc, &mut accounts, idx),
            Auth::LoggedIn(_) | Auth::Multifactor => {
                if last_logout.map_or(true, |t| t.elapsed() > Duration::from_secs(6)) {
                    if logout_attempts >= 3 {
                        return Err("Abmelden im Riot Client hat nicht geklappt. Bitte manuell abmelden.".into());
                    }
                    emit_status(app, "working", "Abmelden…", None);
                    close_league_client();
                    logout(logout_attempts);
                    logout_attempts += 1;
                    last_logout = Some(Instant::now());
                }
            }
            Auth::LoginForm => break,
            Auth::Busy => {}
        }
        if Instant::now() > deadline {
            return Err("Der Riot Client hat den Login-Bildschirm nicht angezeigt. Bitte erneut versuchen.".into());
        }
        sleep(Duration::from_millis(300));
    }

    // 3. Zugangsdaten eintragen. Der Client meldet „bereit“, bevor sein Fenster das Formular
    //    zeigt – daher auf die echten Felder warten und nach dem Füllen zurücklesen.
    emit_status(app, "working", "Warte auf das Login-Formular…", None);
    let _ = rc_call("POST", "/riot-client-lifecycle/v1/show", &serde_json::Value::Null);
    let error_before = login_error();
    submit_login(app, &username, &password)?;
    form::focus();

    // 4. Warten, bis der Riot Client die Anmeldung bestätigt.
    emit_status(app, "working", "Anmeldung läuft…", None);
    let mut sent = Instant::now();
    let deadline = sent + Duration::from_secs(180);
    let mut hint_shown = false;
    let mut resubmitted = false;
    loop {
        match auth_state() {
            Auth::LoggedIn(u) if same_user(&u, &username) => break,
            Auth::LoggedIn(u) => return Err(format!("Angemeldet als „{u}“ statt „{username}“.")),
            Auth::Multifactor if !hint_shown => {
                emit_status(app, "working", "Bitte den 2FA-Code im Riot Client eingeben…", None);
                hint_shown = true;
            }
            Auth::LoginForm if sent.elapsed() > Duration::from_secs(2) => {
                // Ein unveränderter Fehler kann noch vom vorigen Versuch stammen → erst später werten.
                let settled = sent.elapsed() > Duration::from_secs(8);
                if let Some(e) = login_error().filter(|e| settled || Some(e) != error_before.as_ref()) {
                    return Err(login_error_text(&e));
                }
                // Formular wurde neu geladen und ist leer → einmal erneut eintragen.
                if !resubmitted && form::find().is_some_and(|f| f.is_empty()) {
                    log(app, "Formular war nach dem Absenden leer, zweiter Versuch");
                    resubmitted = true;
                    submit_login(app, &username, &password)?;
                    sent = Instant::now();
                } else if !hint_shown && sent.elapsed() > Duration::from_secs(10) {
                    emit_status(app, "working", "Bitte die Anmeldung im Riot Client abschließen…", None);
                    hint_shown = true;
                }
            }
            _ => {}
        }
        if Instant::now() > deadline {
            return Err("Die Anmeldung wurde nicht abgeschlossen.".into());
        }
        sleep(Duration::from_millis(400));
    }
    finish_switch(app, &rc, &mut accounts, idx)
}

/// Startet League über den Launcher des Riot Clients. Die Startargumente allein öffnen bei
/// laufendem Client nur die League-Seite. Direkt nach dem Login ist der Launcher kurz nicht bereit.
fn launch_league(app: &AppHandle) -> bool {
    if process_running("LeagueClient.exe") { return false; } // läuft schon → nur nach vorn holen
    let start = Instant::now();
    let ok = wait_for(Duration::from_secs(30), Duration::from_millis(500), || {
        if !matches!(rc_get(&format!("{LEAGUE_LAUNCHER}/eligibility")), Some((200, v)) if v == true) { return None; }
        let r = rc_call("POST", LEAGUE_LAUNCHER, &serde_json::json!({}));
        match r {
            // 423 = „already_launched“: der vorige Aufruf hat gegriffen, nur zu spät geantwortet
            Some((200..=299 | 423, _)) => Some(()),
            Some((code, v)) => { log(app, &format!("League-Start: HTTP {code} {}", v["message"])); None }
            None => None,
        }
    })
    .is_some();
    log(app, &format!("League-Start ok={ok} nach {} ms", start.elapsed().as_millis()));
    ok
}

/// Füllt das Login-Formular und schickt es erst ab, wenn die Daten nachweislich drinstehen.
fn submit_login(app: &AppHandle, username: &str, password: &str) -> Result<(), String> {
    let start = Instant::now();
    let mut filled = false;
    wait_for(Duration::from_secs(60), Duration::from_millis(250), || {
        let f = form::find()?;
        if !filled {
            filled = true;
            log(app, &format!("Formular da nach {} ms", start.elapsed().as_millis()));
            emit_status(app, "working", "Anmeldung wird eingegeben…", None);
        }
        if !f.fill(username, password) { return None; }
        sleep(Duration::from_millis(350)); // übersteht die Eingabe ein Neuladen des Formulars?
        if !f.is_filled(username, password) { log(app, "Eingabe nicht übernommen, neuer Versuch"); return None; }
        if !f.submit() { log(app, "Anmelde-Knopf nicht bereit, neuer Versuch"); return None; }
        Some(())
    })
    .ok_or("Das Login-Formular im Riot Client konnte nicht ausgefüllt werden.")?;
    log(app, &format!("Abgeschickt nach {} ms", start.elapsed().as_millis()));
    Ok(())
}

/// Angemeldet: League starten (bzw. nach vorn holen) und Sitzung/Zeitstempel aktualisieren.
fn finish_switch(app: &AppHandle, rc: &PathBuf, accounts: &mut [Account], idx: usize) -> Result<(), String> {
    emit_status(app, "working", "League wird gestartet…", None);
    if !launch_league(app) { start_riot(rc, true)?; }
    let id = accounts[idx].id.clone();
    let persisted = matches!(rc_get(PSL_SESSION), Some((200, v)) if v["config"]["persistLogin"] == true);
    if persisted && session_path(app, &id).exists() {
        let _ = store_session(app, &id); // frische Tokens übernehmen
    }
    accounts[idx].last_used = Some(now_ms());
    save_accounts(app, accounts)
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
