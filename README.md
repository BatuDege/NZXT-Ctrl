# NZXT Ctrl

NZXT Ctrl ist eine Windows-Desktopanwendung zur Steuerung der RGB-Beleuchtung und der Lüfter an ausgewählten NZXT-Controllern. Die Anwendung ist in Rust geschrieben, nutzt eine native Win32-Oberfläche und kommuniziert direkt per USB-HID mit den Controllern.

## Funktionen

- Statische RGB-Farben mit Farbauswahl, Palette und Hex-Eingabe einstellen.
- Beleuchtung je Kanal dimmen und ein- oder ausschalten. Farben lassen sich auch für einen ganzen Controller oder für alle erkannten Kanäle setzen.
- Belegte RGB-Anschlüsse und erkanntes Zubehör anzeigen sowie Kanäle benennen.
- Beleuchtungsprofile mit Farbe, Helligkeit und Ein-/Aus-Zustand speichern und laden.
- Beim RGB & Fan Controller V2 die aktuelle Drehzahl und den Ansteuerungswert in Prozent auslesen sowie einen manuellen Sollwert pro Lüfterkanal setzen.

## Unterstützte Controller

| Controller | USB-ID (VID:PID) | RGB-Kanäle | Lüfterkanäle |
| --- | --- | ---: | ---: |
| NZXT RGB & Fan Controller V2 | `1E71:2020` | 6 | 3 |
| NZXT RGB Controller | `1E71:2012`, `1E71:2021` | 3 | – |

## Build und Start

Vorausgesetzt werden Windows, eine aktuelle Rust-Toolchain mit Cargo und bei Verwendung der MSVC-Toolchain die Visual Studio Build Tools mit C++-Unterstützung und Windows SDK. Für die Gerätesteuerung muss ein unterstützter Controller per USB mit dem PC verbunden sein.

So baust und startest du die Anwendung in PowerShell.

```powershell
git clone https://github.com/BatuDege/NZXT-Ctrl.git
cd NZXT-Ctrl
cargo build --release --locked
.\target\release\NZXT-Ctrl.exe
```

## Bedienung

1. Öffne **Beleuchtung**, um Farben und Helligkeit einzustellen. Mit **Neu suchen** kannst du die Geräteliste nach dem Anschließen eines Controllers aktualisieren.
2. Gib unter **Beleuchtungsprofil** einen Namen ein und klicke auf **Speichern**. Wähle anschließend ein gespeichertes Profil aus und klicke auf **Laden**, um es anzuwenden.
3. Öffne für den RGB & Fan Controller V2 den Bereich **Lüfter**. **Status lesen** zeigt die aktuelle Drehzahl in U/min und die Ansteuerung in Prozent an. Gib einen Sollwert von 0 bis 100 Prozent ein und bestätige ihn mit **Setzen**.

Beleuchtungsprofile und Kanalnamen werden lokal unter `%LOCALAPPDATA%\NZXT-Ctrl\profiles.json` gespeichert.

## Tests

```powershell
cargo test --locked
```

Die Hardwaretests werden standardmäßig übersprungen. Für alle Hardwaretests müssen die Controller mit den USB-IDs `1E71:2012` und `1E71:2020` angeschlossen sein und der HID-Zugriff muss verfügbar sein.

```powershell
cargo test --locked -- --ignored
```
