# NZXT Ctrl

NZXT Ctrl ist eine Windows-Desktopanwendung zur Steuerung der RGB-Beleuchtung und der Lüfter an ausgewählten NZXT-Controllern. Die Anwendung ist in Rust geschrieben, nutzt eine native Win32-Oberfläche und kommuniziert direkt per USB-HID mit den Controllern.

## Funktionen

- Statische RGB-Farben mit Farbauswahl, Palette und Hex-Eingabe einstellen.
- Beleuchtung je Kanal dimmen und ein- oder ausschalten. Farben lassen sich auch für einen ganzen Controller oder für alle erkannten Kanäle setzen.
- Belegte RGB-Anschlüsse und erkanntes Zubehör anzeigen sowie Kanäle benennen.
- Beleuchtungsprofile mit Farbe, Helligkeit und Ein-/Aus-Zustand speichern und laden.
- Beim RGB & Fan Controller V2 pro Lüfterkanal Drehzahl und Ansteuerung anzeigen und einen manuellen Sollwert oder eine temperaturgesteuerte CPU- oder GPU-Lüfterkurve wählen.
- Unter **Lüfter → Lüfter-Agent** steuerst du auch den Autostart für dein Windows-Konto. Bei der Anmeldung startet der eingeschaltete Agent im Hintergrund und übernimmt die gespeicherten Lüfterwerte und Kurven. Das App-Fenster bleibt geschlossen. Per Rechtsklick auf das Symbol im Infobereich kannst du NZXT Ctrl öffnen oder den Agenten beenden. Ausschalten und Beenden deaktivieren den Autostart. Die zuletzt gesetzten Lüfterwerte bleiben dabei aktiv.
- Unter **Systeminfo** die aktuelle Auslastung von CPU, GPU und RAM anzeigen. Im Abschnitt **Taskleiste** lassen sich **CPU, GPU und RAM** gemeinsam und der **Mausakku** separat einschalten. Wenn das System-Widget keinen Platz findet, zeigt BatteryHub die Auslastung im Infobereich der Taskleiste an. Solange mindestens ein BatteryHub-Widget aktiv ist, nutzt auch der Tab die Messwerte von BatteryHub. Beim Beenden von NZXT Ctrl verschwinden beide Widgets.
- Der Tab zeigt Auslastungsringe, CPU- und GPU-Sensordaten, belegten und verfügbaren RAM sowie den Windows-Systemcache. Darunter stehen die lokalen IP-Adressen und Übertragungsraten aktiver Netzwerkadapter sowie belegter und freier Platz lokaler Laufwerke. SSD und HDD werden gekennzeichnet, wenn Windows die Geräteart meldet.
- Akku und Ladestatus der **NZXT Lift Elite Wireless** über den 2,4-GHz-Dongle (`1E71:2101`) oder das USB-Kabel (`1E71:2129`) unter **Systeminfo** anzeigen. **Akkuübersicht öffnen** zeigt auch bei ausgeschaltetem Taskleisten-Widget Geräteinformationen, Verlauf und Statistik. Das HID-Telemetrieprotokoll ist bei [HaloBattery](https://github.com/HeyOkay/HaloBattery/blob/main/docs/protocols.md#nzxt-lift-elite-wireless-1e712101) dokumentiert.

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

### Taskleistenanzeige bauen

```powershell
.\integration\build-batteryhub.ps1
```

Das Skript baut [BatteryHub v2.6](https://github.com/ferloom/Wireless-Device-Battery-Monitor/tree/v2.6) als separaten Begleitprozess und legt `batteryhub-nzxt.exe` neben NZXT Ctrl in `target\debug` und `target\release` ab. Mit `-SourceRepository <Pfad>` kann ein vorhandener BatteryHub-Clone verwendet werden. Die Optionen dieses Begleitprozesses liegen unter `HKCU\Software\BatteryHub\NZXT-Ctrl`. Der BatteryHub-Quellcode steht unter GPL-3.0-or-later. Der genaue Quellstand ist im Build-Skript verankert, und [batteryhub.patch](integration/batteryhub.patch) enthält die Änderungen für NZXT Ctrl.

### Hardware-Sensoren

Auf unterstützten Intel-x64-Prozessoren liest der **NZXT Ctrl Sensor Service** die CPU-Pakettemperatur und die RAPL-Paketenergie über den installierten [PawnIO-Treiber](https://pawnio.eu/) und das mitgelieferte, signierte IntelMSR-Modul. Die mittlere Paketleistung wird aus zwei Energiemessungen berechnet. Der Dienst startet automatisch mit Windows. Die Desktop-App und der Lüfter-Agent lesen seine Messwerte mit normalen Benutzerrechten. Fehlt die Temperatur der aktiven CPU- oder GPU-Kurve, fordert der Agent für diesen Kanal 100 % an.

Nach dem Release-Build und mit installiertem PawnIO richtest du den Dienst mit einer einmaligen Admin-Bestätigung ein.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\integration\install-sensor-service.ps1
```

Für ein Update des Dienstes führst du das Setup erneut aus. Mit `-Uninstall` entfernst du den Sensor-Dienst. PawnIO bleibt für andere Programme installiert.

Bei Nvidia-Grafikkarten liefert NVML die GPU-Temperatur, den Grafiktakt und die Leistungsaufnahme der Karte. Der CPU-**Ø-Takt** ist eine Schätzung aus dem Windows-Leistungszähler und dem CPU-Nenntakt. Ein Gedankenstrich zeigt einen fehlenden Messwert an.

## Bedienung

1. Öffne **Beleuchtung**, um Farben und Helligkeit einzustellen. Mit **Neu suchen** kannst du die Geräteliste nach dem Anschließen eines Controllers aktualisieren.
2. Gib unter **Beleuchtungsprofil** einen Namen ein und klicke auf **Speichern**. Wähle anschließend ein gespeichertes Profil aus und klicke auf **Laden**, um es anzuwenden.
3. Öffne für den RGB & Fan Controller V2 den Bereich **Lüfter**. Die App zeigt die aktuelle Drehzahl in U/min und die Ansteuerung in Prozent an. Wähle pro Kanal **Manuell**, **CPU-Kurve** oder **GPU-Kurve**. Gib den festen Sollwert oder vier Kurvenpunkte in °C und Prozent ein und bestätige mit **Setzen**.

Zwischen zwei Kurvenpunkten berechnet die App den Sollwert linear. Unterhalb und oberhalb der Kurve gilt der jeweils nächste Endpunkt. Fehlt die gewählte Temperatur, setzt die App den Kanal auf 100 %, bis wieder ein Messwert vorliegt. Die Kurvensteuerung läuft in allen Tabs, solange NZXT Ctrl geöffnet ist.

Beleuchtungsprofile, Kanalnamen und Lüftereinstellungen werden lokal unter `%LOCALAPPDATA%\NZXT-Ctrl\profiles.json` gespeichert. NZXT Ctrl wendet gespeicherte Lüftereinstellungen beim Start und nach **Neu suchen** an.

## Tests

```powershell
cargo test --locked
```

Die Hardwaretests werden standardmäßig übersprungen. Für alle Hardwaretests müssen die Controller mit den USB-IDs `1E71:2012` und `1E71:2020` angeschlossen sein und der HID-Zugriff muss verfügbar sein.

```powershell
cargo test --locked -- --ignored
```
