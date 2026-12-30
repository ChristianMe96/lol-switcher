# LoL Switcher

Kleiner Windows-Tray-Switcher für League-of-Legends-Accounts (Tauri 2 + Rust, UI in Vanilla HTML/CSS/JS).
Startet minimiert im Tray; öffnen per Tray-Klick oder `Strg+Alt+L`.

## Funktionsweise
- Accounts liegen lokal in `%APPDATA%\de.local.lolswitcher\accounts.json`; Passwörter und Sitzungen sind per Windows DPAPI verschlüsselt. Kein Netzwerkzugriff.
- Ablauf beim Wechsel (Status über die lokale Riot-Client-API, Lockfile in `%LOCALAPPDATA%\Riot Games\Riot Client\Config`):
  1. Riot Client läuft nicht → starten; liegt eine gespeicherte Sitzung (`RiotGamesPrivateSettings.yaml`) vor, wird sie vorher eingespielt. Läuft er nur im Hintergrundmodus → in den vollen Modus holen. Ein laufender Riot Client wird nie beendet.
  2. Richtiger Account schon angemeldet → nur League starten. Anderer Account → League-Client über den Riot-Launcher schließen und abmelden (`DELETE /player-session-lifecycle/v1/session`, Fallbacks über `rso-auth`).
  3. Warten, bis das Formular wirklich gerendert ist (der Client meldet sich bis zu mehrere Sekunden vorher bereit). Felder `username`/`password` über Windows UI Automation setzen, zurücklesen und erst dann absenden – ohne Tippen und ohne Fensterfokus.
  4. Warten, bis der richtige Account angemeldet ist (2FA-Hinweis, Fehler wie falsches Passwort werden erkannt), dann League über `/product-launcher` starten (die Startargumente allein öffnen bei laufendem Client nur die League-Seite).
- Protokoll zur Fehlersuche (ohne Zugangsdaten): `%APPDATA%\de.local.lolswitcher\switch.log`.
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
- Mit echten Accounts getestet (30.12.2026): Kaltstart, Hintergrundmodus, minimiertes Fenster, Wechsel mit offenem League. Nicht getestet: falsches Passwort, 2FA, Captcha, Speichern/Einspielen der Sitzungsdatei.
- Login per API (`/rso-authenticator/v1/authentication/riot-identity/complete`) verlangt ein Captcha-Token und wird deshalb bewusst nicht genutzt; eingeloggt wird immer über das echte Riot-Login-Fenster.
- Nach einem Abmelden per API sind gespeicherte Sitzungen des abgemeldeten Accounts serverseitig ungültig; sie helfen also vor allem beim Kaltstart.
- Mac/Linux: nicht implementiert (Login-Teil ist Windows-spezifisch).
