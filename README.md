# NZXT Ctrl

NZXT Ctrl ist eine Windows-Desktopanwendung zur Steuerung der RGB-Beleuchtung und der Lüfter an ausgewählten NZXT-Controllern. Die Anwendung ist in Rust geschrieben, nutzt eine native Win32-Oberfläche und kommuniziert direkt per USB-HID mit den Controllern.

## Funktionen

- Statische RGB-Farben mit Farbauswahl, Palette und Hex-Eingabe einstellen.
- Beleuchtung je Kanal dimmen und ein- oder ausschalten. Farben lassen sich auch für einen ganzen Controller oder für alle erkannten Kanäle setzen.
- Belegte RGB-Anschlüsse und erkanntes Zubehör anzeigen sowie Kanäle benennen.
- Beleuchtungsprofile mit Farbe, Helligkeit und Ein-/Aus-Zustand speichern und laden.
- Beim RGB & Fan Controller V2 pro Lüfterkanal Drehzahl und Ansteuerung anzeigen und einen manuellen Sollwert oder eine temperaturgesteuerte CPU- oder GPU-Lüfterkurve wählen.
- Die Kopfzeile zeigt die erkannten NZXT-Controller und den Verbindungsstatus der Maus in jedem Tab. **Neu suchen** aktualisiert beide. Die Maus wird schon beim Öffnen der App gesucht.
- Unter **Lüfter → Lüfter-Agent** siehst du den aktuellen Prozessstatus und den Windows-Autostart-Eintrag getrennt. Der Schalter **Hintergrundbetrieb** steuert den Agenten und seinen Autostart für dein Windows-Konto. Bei der Anmeldung startet der eingeschaltete Agent im Hintergrund und übernimmt die gespeicherten Lüfterwerte und Kurven. Das App-Fenster bleibt geschlossen. Per Rechtsklick auf das Symbol im Infobereich kannst du NZXT Ctrl öffnen oder den Agenten beenden. Ausschalten und Beenden deaktivieren den Autostart. Die zuletzt gesetzten Lüfterwerte bleiben dabei aktiv.
- **Systeminfo** zeigt oben CPU- und GPU-Temperatur, drehende Lüfterkanäle und den Mausakku. Darunter stehen die Auslastung von CPU, GPU und RAM sowie Takt, Leistung und Windows-Systemcache. Das gemeinsame Symbol für CPU, GPU und RAM lässt sich dort für den Windows-Infobereich einschalten.
- Unter **Netzwerk** stehen lokale IP-Adressen und Übertragungsraten aktiver Adapter. **Laufwerke** zeigt belegten und freien Platz sowie SSD oder HDD, wenn Windows die Geräteart meldet. **Sensor-Setup** zeigt den Status der Temperatursensoren und bietet bei Bedarf die Einrichtung an.
- Akku und Ladestatus der **NZXT Lift Elite Wireless** werden über den 2,4-GHz-Dongle (USB-ID 1E71:2101) oder das USB-Kabel (USB-ID 1E71:2129) gelesen. Der Tab **Maus** zeigt Ladestand, Spannung, Restzeitschätzung, den Verlauf der letzten 24 Stunden und die Diagnose. Dort lassen sich Abfrageintervall und Warnschwelle einstellen. Ein Klick auf das optionale Akkusymbol im Windows-Infobereich öffnet den Tab. Bei ausgeblendetem Akkusymbol erscheint für die Warnung kurz ein Symbol. Mit einer Warnschwelle von 0 % lassen sich Warnungen ausschalten. NZXT Ctrl speichert den Verlauf unter `%LOCALAPPDATA%\NZXT-Ctrl\Battery-history.txt`.
- **Maus → Einstellungen → Akku im Hintergrund überwachen** hält die Messung und die Warnungen nach dem Schließen des Hauptfensters aktiv. Der Akku-Agent startet dann auch bei der nächsten Windows-Anmeldung. Ist der Schalter aus, endet die Akkuüberwachung kurz nach dem Schließen des letzten NZXT-Ctrl-Fensters.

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

### Windows-Setup bauen

Der Rust-Builder erstellt das Setup mit der x64-MSVC-Toolchain. Führe im Projektordner folgenden Befehl aus.

```powershell
cargo run --release --example build-setup
```

Die Datei `target\installer\NZXT-Ctrl-Setup.exe` installiert die App unter Windows x64 für alle Benutzer in `%ProgramFiles%\NZXT-Ctrl` (normalerweise `C:\Program Files\NZXT-Ctrl`). Installation, Updates und Deinstallation benötigen Administratorrechte. Beim Wechsel von einer Benutzerinstallation unter `%LOCALAPPDATA%\Programs` deinstalliere zuerst die alte Version und behalte deine Profile. Spätere Updates installierst du direkt mit der neuen EXE.

Im Assistenten kannst du PawnIO und den NZXT Ctrl Sensordienst als Zusatzkomponenten auswählen. Falls PawnIO fehlt, lädt das Setup den Treiber herunter. Windows fragt für die Einrichtung der Zusatzkomponenten nach Administratorrechten.

Über **Einstellungen → Apps → Installierte Apps** kannst du NZXT Ctrl deinstallieren. Der Assistent beendet dabei die installierte App und ihren Lüfter-Agenten. Er fragt separat nach dem Sensordienst, nach PawnIO und nach den lokalen Profilen. Wenn du den Sensordienst behältst, bleibt auch sein benötigter PawnIO-Treiber installiert. Andere Programme können PawnIO ebenfalls verwenden. Die Profile unter `%LOCALAPPDATA%\NZXT-Ctrl` werden nur nach Bestätigung gelöscht.

### Hardware-Sensoren

Auf unterstützten Intel-x64-Prozessoren liest der **NZXT Ctrl Sensor Service** die CPU-Pakettemperatur und die RAPL-Paketenergie über den installierten [PawnIO-Treiber](https://pawnio.eu/) und das mitgelieferte, signierte IntelMSR-Modul. Die mittlere Paketleistung wird aus zwei Energiemessungen berechnet. Der Dienst startet automatisch mit Windows. Die Desktop-App und der Lüfter-Agent lesen seine Messwerte mit normalen Benutzerrechten. Fehlt die Temperatur der aktiven CPU- oder GPU-Kurve, fordert der Agent für diesen Kanal 100 % an.

Unter **Systeminfo → Sensor-Setup** stehen **PawnIO installieren** und **Lüfter-Agent installieren** nebeneinander. Wähle für PawnIO im Installer die signierte Standardversion. Die App prüft die SHA-256-Prüfsumme vor dem Start des Installers. Den NZXT-Sensordienst kannst du auf unterstützten Intel-Systemen unter **Lüfter** einrichten.

Für bereits eingerichtete Komponenten wechseln die Buttons zu **PawnIO neu installieren** und **Lüfter-Agent neu installieren**. PawnIO lässt sich damit auch bei vorhandenem Treiberdienst erneut installieren. Bei der Neuinstallation des mitgelieferten Lüfter-Agenten beendet NZXT-Ctrl den laufenden Agenten, aktualisiert den Windows-Autostart und startet den Agenten aus der aktuellen Programmdatei. Bei der Einrichtung des Agenten startet die App auf unterstützten Intel-Systemen auch das Setup des NZXT-Sensordienstes. Fehlt PawnIO, installiert dieses Setup zuerst den benötigten Treiber.

Nach dem Release-Build kannst du den Sensor-Dienst bei installiertem PawnIO auch per Skript einrichten.

```powershell
powershell.exe -NoProfile -ExecutionPolicy Bypass -File .\integration\install-sensor-service.ps1
```

Für ein Update des Dienstes führst du das Setup erneut aus. Mit `-Uninstall` entfernst du den Sensor-Dienst. PawnIO bleibt für andere Programme installiert.

Bei Nvidia-Grafikkarten liefert NVML die GPU-Temperatur, den Grafiktakt und die Leistungsaufnahme der Karte. Der CPU-**Ø-Takt** ist eine Schätzung aus dem Windows-Leistungszähler und dem CPU-Nenntakt. Ein Gedankenstrich zeigt einen fehlenden Messwert an.

## Bedienung

1. Öffne **Beleuchtung**, um Farbe, Helligkeit und Ein/Aus je Kanal einzustellen. Die Sammelaktionen stehen unter **Alle Controller** oder direkt im jeweiligen Controller. Der Farbdialog zeigt, welche Kanäle die Auswahl betrifft.
2. Gib unter **Beleuchtungsprofil** einen Namen ein und klicke auf **Speichern**. Wähle ein gespeichertes Profil aus und klicke auf **Laden**, um es anzuwenden. Unter der Profilauswahl stehen das aktive Profil und der Status der aktuellen Einstellungen.
3. Öffne für den RGB & Fan Controller V2 den Bereich **Lüfter**. Die Kanalliste zeigt Drehzahl, Ansteuerung und den gespeicherten Modus. Klicke auf eine Kanalnummer, um rechts **Manuell**, **CPU-Kurve** oder **GPU-Kurve** zu wählen. Im Kurvenmodus zeigt das Diagramm die vier eingegebenen Punkte und markiert bei verfügbaren Sensordaten die aktuelle Temperatur auf der Kurve. Übernimm den Sollwert oder die Kurve mit **Setzen**.

Zwischen zwei Kurvenpunkten berechnet die App den Sollwert linear. Unterhalb und oberhalb der Kurve gilt der jeweils nächste Endpunkt. Fehlt die gewählte Temperatur, setzt die App den Kanal auf 100 %, bis wieder ein Messwert vorliegt. Die Kurvensteuerung läuft in allen Tabs, solange NZXT Ctrl geöffnet ist.

Beleuchtungsprofile, Kanalnamen und Lüftereinstellungen werden lokal unter `%LOCALAPPDATA%\NZXT-Ctrl\profiles.json` gespeichert. Beim App-Start überträgt NZXT Ctrl das aktive Beleuchtungsprofil an die erkannten Controller. Der Schalter **Profil beim App-Start anwenden** ist standardmäßig eingeschaltet und lässt sich unter **Beleuchtung** dauerhaft ausschalten. NZXT Ctrl wendet gespeicherte Lüftereinstellungen beim Start und nach **Neu suchen** an.

Mit **Profil bei Windows-Anmeldung anwenden** kannst du zusätzlich den Beleuchtungs-Autostart einschalten. Bei jeder Anmeldung überträgt NZXT Ctrl die gespeicherten LED-Einstellungen des aktiven Profils im Hintergrund und beendet sich danach. Der Schalter ist standardmäßig aus.

## Tests

```powershell
cargo test --locked
```

Die Hardwaretests werden standardmäßig übersprungen. Für alle Hardwaretests müssen die Controller mit den USB-IDs `1E71:2012` und `1E71:2020` angeschlossen sein und der HID-Zugriff muss verfügbar sein.

```powershell
cargo test --locked -- --ignored
```

## Lizenz

Der eigene Code von NZXT Ctrl steht unter der [MIT-Lizenz](LICENSE). Für das eingebettete PawnIO-Modul IntelMSR, die Rust-Abhängigkeiten und die mitgelieferten Schriften gelten die jeweiligen [Drittanbieterhinweise](THIRD-PARTY-NOTICES.md).

Bei einem Windows-Release gehören `LICENSE`, `THIRD-PARTY-NOTICES.md` sowie `assets/pawnio/NOTICE.md` und `assets/pawnio/COPYING` ins Downloadpaket. Stelle am selben Downloadort auch den vollständigen Quellstand des [verwendeten Moduls](https://github.com/namazso/PawnIO.Modules/tree/0.2.12) und den zugehörigen NZXT-Ctrl-Quellstand zum Neubauen der EXE bereit.
