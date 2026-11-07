# LoL Switcher

Kleiner Windows-Tray-Switcher für League-of-Legends-Accounts (Tauri 2 + Rust, UI in Vanilla HTML/CSS/JS).
Startet minimiert im Tray; öffnen per Tray-Klick oder `Strg+Alt+L`.

## Funktionsweise
- Accounts liegen lokal in `%APPDATA%\de.local.lolswitcher\accounts.json`; Passwörter und Sitzungen sind per Windows DPAPI verschlüsselt. Kein Netzwerkzugriff.
- Wechsel, Weg 1: gespeicherte Sitzung (`RiotGamesPrivateSettings.yaml`) einspielen – kein Tippen, kein Fokus nötig.
- Wechsel, Weg 2 (Fallback): Riot Client starten und Zugangsdaten per SendInput tippen – nur solange das Riot-Fenster im Vordergrund ist.
- Läuft ein Spiel (`League of Legends.exe`), wird abgebrochen.

## Bauen (Windows)
Voraussetzungen: Rust (rustup), Visual Studio Build Tools (C++-Workload), WebView2.

```powershell
# kurzer Zielordner, sonst scheitert der Linker an der MAX_PATH-Grenze bei langen Projektpfaden
$env:CARGO_TARGET_DIR = "C:\lolsw-target"
cd src-tauri
cargo build --release
# -> C:\lolsw-target\release\lol-switcher.exe
```

## Status / offene Punkte
- Login-Ablauf mit echten Accounts noch nicht getestet; vor allem das Speichern/Einspielen der Sitzungsdatei.
- Die Riot-Client-API hat keinen Endpunkt mehr für Login per Benutzername/Passwort (geprüft über `/swagger/v3/openapi.json` des laufenden Clients); `login_via_api` in `src-tauri/src/main.rs` ist toter Code und kann weg.
- Mac/Linux: nicht implementiert (Login-Teil ist Windows-spezifisch).
