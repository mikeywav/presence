<p align="center">
  <img src="assets/icon.png" width="128" alt="Presence icon">
</p>

<h1 align="center">Presence</h1>
<p align="center"><b>Custom Discord Game Status – with music mode</b><br>
made by <b>mikey.wav</b> · Discord <code>@mikey.wav</code> · <a href="https://github.com/mikeywav">github.com/mikeywav</a></p>

<p align="center">
  <a href="../../releases/latest"><img src="https://img.shields.io/github/v/release/mikeywav/presence?label=download&style=for-the-badge" alt="Download"></a>
  <img src="https://img.shields.io/badge/Windows-10%20%7C%2011-0078D6?style=for-the-badge&logo=windows" alt="Windows">
  <img src="https://img.shields.io/github/license/mikeywav/presence?style=for-the-badge" alt="License">
</p>

## 📸 Screenshots

| Custom Game Status | 🎵 Music mode | 🎵 Music mode + album cover |
|:---:|:---:|:---:|
| <img src="assets/screenshots/game-status.png" width="280"> | <img src="assets/screenshots/music-mode.png" width="280"> | <img src="assets/screenshots/music-cover.png" width="280"> |
| `777:26:03` elapsed | your own image | cover found automatically |

[🇩🇪 Deutsch](#-deutsch) · [🇺🇸 English](#-english)

---

## 🇩🇪 Deutsch

Setz dir einen eigenen Discord-Status – mit Bildern, Buttons, ausgedachter Laufzeit (z.B. `777:00:00`),
Presets und einem **Musik-Modus**, der automatisch deinen aktuellen Song aus Spotify, Mintify & Co. anzeigt.
Läuft leise im Tray und startet auf Wunsch mit Windows.

### Download & Start
1. Unter **[Releases](../../releases/latest)** den Installer **`Presence-x.y.z-x64.msi`** herunterladen und starten.
   Keine Admin-Rechte nötig – Startmenü- und Desktop-Verknüpfung werden angelegt, Deinstallation über *Apps & Features*.
   (Portable ohne Installation: einfach `Presence.exe` laden.)
2. SmartScreen-Warnung? → *Weitere Informationen* → *Trotzdem ausführen*.
3. [Discord Developer Portal](https://discord.com/developers/applications) → **New Application**.
   Der Name der Application steht fett im Status.
4. **Application ID** kopieren, in Presence einfügen, Felder ausfüllen → **▶ Status setzen**.

### Features
- Details, State, großes + kleines Bild, bis zu 2 Buttons mit Links
- Laufzeit mit eigener Startzeit (z.B. 777 Std), Party-Anzeige
- 🎵 **Musik-Modus**: Song, Künstler, Album-Cover und Fortschritt – Vorlagen mit `{title}` `{artist}` `{album}` `{app}`
- Presets, Tray, Autostart, nur eine Instanz, Application ID zensierbar
- Deutsch / English (US)

### Hinweise
- Die Discord-**Desktop-App** muss laufen (nicht Browser/Vesktop, nicht als Admin).
- Discord → *Aktivitätsprivatsphäre* → „Aktivitätsstatus teilen“ an.
- Eigene Buttons siehst du selbst nicht – nur andere.
- Einstellungen: `%APPDATA%\presence\config.json`

---

## 🇺🇸 English

Set your own Discord status – with images, buttons, a custom elapsed time (e.g. `777:00:00`),
presets and a **music mode** that automatically shows the song playing in Spotify, Mintify & co.
Runs quietly in the tray and can start with Windows.

### Download & run
1. Download the installer **`Presence-x.y.z-x64.msi`** from **[Releases](../../releases/latest)** and run it.
   No admin rights needed – creates Start menu + desktop shortcuts, uninstall via *Apps & Features*.
   (Portable without installing: just grab `Presence.exe`.)
2. SmartScreen warning? → *More info* → *Run anyway*.
3. [Discord Developer Portal](https://discord.com/developers/applications) → **New Application**.
   The application name is the bold title in your status.
4. Copy the **Application ID**, paste it into Presence, fill in the fields → **▶ Set status**.
   Switch the language to English (US) in the top right.

### Features
- Details, state, large + small image, up to 2 link buttons
- Elapsed timer with a custom start (e.g. 777 h), party size
- 🎵 **Music mode**: song, artist, album cover and progress – templates with `{title}` `{artist}` `{album}` `{app}`
- Presets, tray, autostart, single instance, hideable Application ID
- German / English (US)

### Notes
- The Discord **desktop app** must be running (not browser/Vesktop, not as admin).
- Discord → *Activity Privacy* → "Share your activity status" on.
- You can't see your own buttons – only others can.
- Settings: `%APPDATA%\presence\config.json`

---

## 🛠 Build from source

```
cargo build --release
```
→ `target\release\presence.exe` (standalone, no DLLs). Custom icon: replace `assets/icon.png` (+ `assets/icon.ico` for the installer) and rebuild.

**MSI installer locally:** `powershell -ExecutionPolicy Bypass -File .\build-msi.ps1` → `dist\Presence-x.y.z-x64.msi`

**Release:** push a tag – GitHub Actions builds the exe and attaches it to a release:
```
git tag v1.3.0
git push origin v1.3.0
```

---
© 2026 mikey.wav – Discord `@mikey.wav` – [github.com/mikeywav](https://github.com/mikeywav) · MIT License
