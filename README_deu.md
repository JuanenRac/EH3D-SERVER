<!-- =============================================================================
EH3D-SERVER
Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/EH3D_BANNER.svg" alt="EH3D-SERVER banner" width="100%">
</p>

# <img src="images/brand/png/icon-64.png" alt="" width="40" height="40" align="absmiddle"> EH3D-SERVER

<p align="center"><a href="README.md">🇺🇸 English</a> | <a href="README_spa.md">🇪🇸 Español</a> | <a href="README_fra.md">🇫🇷 Français</a> | <a href="README_ita.md">🇮🇹 Italiano</a> | 🇩🇪 <b>Deutsch</b> | <a href="README_zho.md">🇨🇳 中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | <a href="README_por.md">🇵🇹 Português</a></p>

### Das Zentrum der EH3D-Programme: Es nimmt Aufträge von DRILLPRO, ROUTEPRO und den künftigen Clients an, plant sie, führt sie über den Knoten auf der Maschine aus und berichtet allen, wie sie laufen

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Stack-Rust-DEA587.svg" alt="Rust">
  <img src="https://img.shields.io/badge/Languages-8-00E5FF.svg" alt="Languages">
  <img src="https://img.shields.io/badge/Version-0.5.0-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-4CAF50.svg" alt="Maturity">
</p>

---

**Ehrlichkeitscheck - was heute tatsächlich läuft:** ein Rust-Server (axum) mit REST- und Websocket-Schnittstelle, der Benutzer, Maschinen und Aufträge verwaltet, einen Bohr- oder Fräsauftrag (Bohrungen und Pfade oder eine Excellon- oder HP-GL-Datei mit ihrer Werkzeugtabelle) mit den Bibliotheken von EH3D-DRILLPRO und EH3D-ROUTEPRO plant, eine Vorschau zeigt und ihn über den EH3D-NODE-BUNGARD oder in einem Simulator auf einer Maschine ausführt, mit den Dialogen des Bedieners, einem Stopp und jeder Änderung, die sofort gemeldet wird. 1898 Tests laufen auf einem Computer, die Aufträge gegen den Simulator. **Über ihn lief noch nichts auf einer echten Maschine**, er beendet kein TLS, und von den Clients neben den Programmen gibt es EH3D-STUDIO (nie an einer echten Maschine probiert), die Android-App und das Panel an der Maschine gibt es noch nicht. Er ist auch der Server jeder EH3D-Anwendung, mit vier gemeinsamen Diensten (ein Projektspeicher, gemeinsame Kataloge, Maschinen-Plugins mit Auftragswarteschlange und Ereignisstrom und eine einheitliche Anmeldung); sie laufen nur in den Tests, und keine Anwendung nutzt sie bisher.

---

> **Stand von Sicherheit und IT-Sicherheit:** dies ist kein Sicherheitssystem (Safety). Ein Auftrag startet nie von selbst: Eine Person mit der Rolle Bediener startet ihn, jeweils ein Auftrag pro Maschine, und die Planung weist Bohrungen und Pfade außerhalb des Tisches sowie fehlende oder außerhalb des Bereichs liegende Werkzeuge ab. Jede Anfrage braucht ein Token (ein Betrachter liest, ein Bediener führt Aufträge aus, ein Administrator verwaltet Benutzer, Tokens und Maschinen); Passwörter werden als Argon2-Hashes gespeichert, Sitzungs- und Programm-Tokens nur als SHA-256, und das Token eines Knotens zeigt die API nie. Der Server ist für das Haus oder ein VPN dorthin: Setze HTTPS davor, bevor etwas von außen ihn erreicht. Der Stopp der Maschine hängt nicht allein vom Server ab: Der Knoten stoppt von selbst, wenn seine Verbindung still wird. Das Projekt ist unabhängig: Es wird nicht von Bungard Elektronik hergestellt, empfohlen oder unterstützt.

## 📋 Auf einen Blick

| | |
|---|---|
| Version | `0.5.0` |
| Reifegrad | Funktionsfähig |
| Tests | 1898 |
| Technologie-Stack | Rust (axum, tokio) |
| Auf echter Hardware | Nein: gegen den Simulator getestet; über den Server lief noch nichts auf einer echten Maschine |

**Springe zu:** [Überblick](#-überblick) · [Architektur](#-architektur) · [Schnellstart](#-schnellstart) · [Tests](#-tests) · [Struktur](#-struktur-des-repositorys) · [Verwandte](#-verwandte-projekte)

## 🚦 Projektstatus

Jede Zeile ist ein Teil dieses Repositorys, und die Ampel sagt, wie weit er heute ist. Sie beruht auf dem, was das Repository zeigen kann (Tests, Builds, Läufe), nicht auf dem, was geplant ist.

🟢 Fertig und überprüft · 🟡 Funktioniert, mit bekannten Grenzen · 🟠 Teilweise fertig oder noch nicht überprüft · 🔴 Nicht gemacht oder funktioniert nicht

| Bereich | Stand | Was das hier bedeutet |
|---|---|---|
| Software | 🟡 | Ein Rust-Server (axum) verwaltet Benutzer, Maschinen und Aufträge, plant Bohr- und Fräsaufträge mit den Bibliotheken von EH3D-DRILLPRO und EH3D-ROUTEPRO, zeigt eine Vorschau und führt den Auftrag mit Bedienerdialogen und einem Stopp aus. |
| Tests | 🟡 | 1898 Tests bestehen (`cargo test`): 942 in den Modulen und 956 an der Schnittstelle von Ende zu Ende, mit Aufträgen im Simulator (55 in `tests/api.rs`, 7 mit den echten Programmen in `tests/programs.rs`). |
| Schnittstelle für Clients (API) | 🟡 | Die REST-Anfragen und die Websocket-Ereignisse sind in `docs/API.md` (die Routen außerdem im OpenAPI-Vertrag `docs/openapi.yaml`) beschrieben und von den Tests abgedeckt; bisher nutzt sie nur die Serververbindung der Programme selbst. |
| Gemeinsame Dienste | 🟠 | Projektspeicher, gemeinsame Kataloge, Maschinen-Plugins mit Warteschlange und Ereignissen und die einheitliche Anmeldung laufen in den Tests auf einem Rechner; keine Anwendung nutzt sie bisher, über die Warteschlange lief nichts auf einer echten Maschine, und die Kataloge wurden nicht mit den echten Daten ihrer Programme gefüllt. |
| Clients | 🔴 | EH3D-STUDIO und die Android-App nutzen ihn (keine an einer echten Maschine probiert); die iOS-App und die Touch-Panels an den Maschinen sind in Entwicklung und liefen noch nicht auf Hardware. |
| Sicherheit | 🟡 | Jede Anfrage braucht ein Token mit einer von drei Rollen, Passwörter sind Argon2-Hashes und falsche Passwörter werden ausgebremst; der Server beendet kein TLS (setze HTTPS davor) und wurde nicht unabhängig geprüft. |
| Echte Hardware | 🟠 | Die Aufträge liefen nur gegen den Simulator: Über den Server lief nichts auf einer echten Maschine. |
| Bereitstellung | 🟠 | Eine systemd-Unit und `docs/DEPLOY.md` beschreiben den Dienst auf der CM5; dieses Repository verzeichnet keine Bereitstellung als erledigt. |
| Integration | 🟠 | Er plant mit denselben Bibliotheken wie EH3D-DRILLPRO und EH3D-ROUTEPRO (deren Ordner müssen neben diesem liegen) und spricht mit der Verbindung von EH3D-NODE-BUNGARD, die er nur über den Simulator erreicht hat. |
| Dokumentation | 🟡 | README in acht Sprachen, die API-Referenz und die Anleitung, ihn als Dienst zu betreiben. |

## 🎯 Überblick

* Die **Aufträge**: ein Bohrauftrag (Bohrungen und Werkzeuge oder eine `.NCD`-Datei mit ihrer Werkzeugtabelle) oder ein Fräsauftrag (Pfade und Werkzeuge oder eine `.PLT`-Datei mit ihrer Werkzeugtabelle), mit den Bibliotheken der Programme geplant, sodass ein Client zeichnet und die Maschine genau dasselbe tut; mit einem Code abgewiesen, wenn eine Bohrung außerhalb des Tisches liegt oder ein Werkzeug fehlt.
* **Freie G-Code-Aufträge:** Ein Auftrag `kind: gcode` trägt den Text eines Programms; der Server bereinigt ihn (keine Kommentare, keine Einstellungsbefehle des Controllers), beurteilt `S` und `F` gegen die Spindel der Maschine und führt ihn Zeile für Zeile am Simulator oder an einem GRBL-Controller an einer seriellen Schnittstelle des Servers aus (`connection.kind = grbl`, ein Build mit `--features serial`). Der Auftrag kann angehalten (`pause`), freigegeben (`resume`) und gestoppt (`cancel`) werden. Ein Stopp hält die Bewegung an und setzt den Controller erst zurück, wenn dieser den Stillstand der Maschine meldet. Ein gestoppter Auftrag macht ab der erreichten Zeile weiter, nachdem der Bediener bestätigt hat: auf eine sichere Höhe, Spindel ein mit Anlaufzeit, zum Punkt, hinunter und weiter. Bevor Spindel oder Laser wieder eingeschaltet werden, fragt der Auftrag ein zweites Mal mit eigener Frage, außer die Maschine ist als Spindelmaschine angegeben (`tool_head`); ein Laser wird erst eingeschaltet, wenn der Kopf wieder über dem Punkt steht. Bevor das Werkzeug wieder ins Werkstück eintaucht, der Kopf über dem Punkt steht und die Spindel, die das Programm eingeschaltet hatte, schon läuft, fragt jede Maschine, die nicht als Lasermaschine angegeben ist, noch einmal mit eigener Frage (`pause.plunge`). Sind Zustand des Controllers oder Position nicht sicher, wird er mit Begründung abgelehnt. Nur am Simulator geprüft, nie an einem echten GRBL-Controller. Ein Programm, das der Controller anders lesen würde als der Server (ein unlesbares oder doppeltes Wort, ein Controllerbefehl mitten in einer Zeile, Code nach `M2`/`M30`, ein Warten auf den Bediener bei laufender Spindel), wird mit Zeile und Grund abgelehnt.
* Die **Vorschau**: die Arbeit in der Reihenfolge, in der die Maschine sie ausführt, die Werkzeuge mit ihrer Anzahl, der Hüllquader, eine Zeitschätzung und das Element, bei dem jede Bohrung fertig ist - was ein Bildschirm braucht, um die Platine zu zeichnen und den Auftrag zu verfolgen.
* Der **Lauf**: Ein Auftrag ist bereit, bis eine Person ihn startet; er läuft auf der Bibliothek der Programme (Handshake, Scharfschalten, Referenzfahrt, Bohrungen, Stopp), wartet an den Dialogen des Bedieners (Werkzeug wechseln, Spindel bestätigen), bis jemand bestätigt, und kann gestoppt werden; die Maschine stoppt mit abgeschalteten Treibern.
* Die **Maschinen**: zu jeder, wie man sie erreicht (ein EH3D-NODE-BUNGARD über das Netz oder der Simulator), der Text ihrer Konfigurationsdateien und die an ihr abgestimmten Werte, sodass die Kalibrierung einer Maschine für alle Clients an einer Stelle liegt.
* Die **Flotte und die Stationen**: jede Maschine gehört zu einer Station (die Werkbank, der Raum, die Werkstatt), und `GET /api/v1/fleet` antwortet für alle auf einmal, nach Stationen gruppiert, mit dem, was jede tut (frei, beschäftigt, wartet auf den Bediener), ihrem Auftrag mit dem Fortschritt und der Zahl der bereiten Aufträge; die Maschinen laufen gleichzeitig, ein Auftrag auf jeder.
* Die **Menschen und die Programme**: Benutzer mit drei Rollen, Tokens für Programme, die nur einmal angezeigt werden, eine Bremse bei falschen Passwörtern und ein Einrichtungscode auf der Konsole für den ersten Administrator.
* Die **Ereignisse**: ein Websocket, der jede Änderung eines Auftrags sofort sendet.
* Der **Dienst**: eine Binärdatei und eine kleine Einstellungsdatei, standardmäßig auf Port 18200 (nicht der von ARMOR oder HYDRA-UMC), mit einer systemd-Unit für die CM5.
* **Geplant, noch nicht gebaut**: HTTPS im Server selbst und die Nutzung der Lampen und des Puffers des Knotens, um einen festgehaltenen Auftrag zu beenden, wenn der Server wegfällt.
* **Ein Trockenlauf des genauen Plans und Plausibilitätsprüfungen in der Ansicht jedes Auftrags:** die Schritte eines Bohr- oder Fräsauftrags werden auf dem Papier verfolgt, so wie die Steuereinheit sie liest, und die Ansicht trägt `dry_run` (wie weit jede Achse von ihren Endschaltern fährt, wo der Plan endet, die Schritte und die Sekunden) und `warnings` (eine wahrscheinlich falsche Einheit, eine Arbeit größer als der Tisch, ein Maßstab ungleich 1). Ein Plan, der eine Achse über den Verfahrweg der Maschinendatei hinausführt, wird mit `outside_course` abgelehnt oder nur aufgelistet, wenn die Abstimmung der Maschine `dry_run = warn` sagt; `dry_run_margin_mm`, `sanity_tiny_mm` und `sanity_far_mm` sind Schlüssel derselben Abstimmung. Die Messung und die Zusammenfassung stammen aus `eh3d-summary` in EH3D-COMMON, sodass jedes Programm dasselbe sagt.
* **Der Fräserradius bei Fräsaufträgen:** gibt die Abstimmung einer Maschine den Durchmesser ihres Fräsers an (`cutter_mm`, `cutter_mm_tN`), wird eine Plotdatei mit der Korrektur von EH3D-ROUTEPRO gefräst (Außenkonturen nach außen, Ausschnitte nach innen, offene Bahnen wie gezeichnet, abgelehnt, wenn der Fräser nicht hineinpasst), und die Ansicht zeigt den wirklich gefrästen Weg. Bereits berechnet gesendete Bahnen bleiben wie gesendet, außer die Anfrage sagt `compensate_paths`. Ohne Durchmesser ändert sich nichts. Nicht an einer Maschine erprobt.
* **Einige Einstellungen lassen sich aus einem Programm ändern:** ein Administrator schreibt mit `PUT /api/v1/settings/values` die Einstellungen, die keinen Schutz lockern können (aufbewahrter Verlauf, Abfragen, die Rechenaufgaben) und, nur auf einen strengeren (niedrigeren) Wert, die Grenzen (Größen, Anzahlen und Zeiten dessen, was der Server annimmt: ein höherer Wert wird mit `setting_not_stricter` abgelehnt); die Kommentare von `server.cfg` bleiben, die Änderung steht im Audit, und ein Neustart ist nötig. `settings_write = false` schaltet es aus; die systemd-Unit lässt den Server den Ordner seiner Einstellungen beschreiben (`docs/DEPLOY.md`). Noch nutzt es kein Client.
* **Die vier gemeinsamen Dienste, für jede EH3D-Anwendung:** ein **Projektspeicher** (Dateien mit allen Versionen, geprüft aufbewahrt, `If-Match`, damit sich zwei Personen nie überschreiben, eine Bearbeitungssperre, Import und Export des `.eh3dproj`-Containers), **gemeinsame Kataloge** (Materialien, Werkzeuge, Maschinenprofile, Bibliotheken und die Bauteilbasis, mit Suche und `ETag`), **Maschinen-Plugins** (jede Art von Maschine hinter einer Schnittstelle, eine Auftragswarteschlange mit Verlauf, ein Strom von Server-Sent Events und Benachrichtigungen) und **eine einzige Anmeldung** (Anwendung und Rolle als Angaben der Sitzung, auflistbare und schließbare Sitzungen, eine Richtlinie für Passwörter und Sperren). Siehe [docs/SERVICES.md](docs/SERVICES.md).
* **Zurückgezogene Revisionen:** Der Eigentümer oder ein Administrator kann eine Revision eines Projekts zurückziehen, ohne ihre Datei zu löschen, und sie später wiederherstellen. Festgehalten wird, wer und wann; sie bleibt verborgen, solange man nicht danach fragt, und nichts Neues kann aus ihr erstellt werden.

## 🧩 Rolle in EH3D

EH3D-SERVER ist das Zentrum der EH3D-Familie: Die Programme schicken ihm ihre Aufträge, er spricht über deren Knoten mit den Maschinen, und die anderen Clients sehen und senden dieselben Aufträge über dieselbe Schnittstelle. Er nutzt die Bibliotheken von [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) und [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) und spricht mit [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD).

## 🏛️ Architektur

<p align="center">
  <img src="images/architecture.svg" alt="Architektur von EH3D-SERVER: wer es nutzt, was es enthält und wovon es abhängt" width="100%">
</p>

Wie die Teile dieses Repositorys zusammenpassen: wer es nutzt, was es enthält und wovon es abhängt. Das Bild wird aus `docs/architecture.json` gezeichnet und gegen den Code geprüft.

## ✨ Funktionen

* **Eine Vorschau, die der Plan ist:** Vorschau und echter Lauf stammen aus derselben Planung, sodass ein Client zeichnet, was die Maschine tut.
* **Ein Auftrag startet nie von selbst:** Er wird bereit angelegt, und nur ein Bediener startet ihn; ein Auftrag pro Maschine (`409 machine_busy`).
* **Bedienerdialoge über das Netz:** Der Auftrag pausiert beim Werkzeugwechsel und bei der Spindelbestätigung, bis ein Client bestätigt.
* **Ein Bohr- oder Fräsauftrag lässt sich anhalten (nur im Simulator erprobt, nicht an einer Maschine):** `pause` hält ihn am Ende des laufenden Lochs oder Pfads an, mit dem Kopf frei über dem Werkstück. Hat die Pause die Spindel angehalten (`pause_spindle = stop`), startet eine Antwort, die ihre Frage nennt, die Spindel, und eine zweite lässt den Kopf weiterfahren; nichts bestätigt sie von selbst.
* **Das Ende einer Pause am Laser wird extra bestätigt:** beim Fortsetzen schaltet die Steuerung den Strahl wieder ein. Auf einer Maschine mit `tool_head: "laser"` fragt daher das erste Fortsetzen nur, und der Auftrag läuft erst weiter, wenn jemand diese Frage mit ihrer Kennung bestätigt (`grbl_laser_pause_confirm`, standardmäßig ein). Nur im Simulator erprobt, nicht an einer Maschine.
* **Stege, Perforation und Anpassen eines laufenden Laserauftrags (standardmäßig aus, nur Simulator, an keiner Maschine erprobt):** mit `laser_vector_bridges` darf ein Schnitt eines Vektorauftrags Stege oder Striche stehen lassen; mit `laser_live_adjust` darf eine Person Leistung und Geschwindigkeit eines laufenden Auftrags ändern (`POST /work/machines/{id}/laser/adjust`), nie über die Grenzen des Servers hinaus (`laser_live_adjust_power_max_pct` und `laser_live_adjust_speed_min_pct`: standardmäßig wird die Leistung nur gesenkt und die Geschwindigkeit nur erhöht) und nie über die der Maschine.
* **Schnittfuge, Schraffur und gemeinsame Aufzeichnungen für PNP und LASER (nur im Simulator, nicht an einer Maschine erprobt):** mit `laser_vector_shape` (standardmäßig aus) kann ein Vektorschnitt die Breite des Strahls ausgleichen und eine Gravur ihre geschlossenen Formen füllen, innerhalb derselben Grenzen für Leistung, Vorschub und Tisch; außerdem bewahrt der Server die Phasen von Bestückungsplatinen und die Ergebnisse von Laser-Materialtests auf (nur Aufzeichnungen: nichts bewegt sich).
* **Ereignisse live:** Ein Websocket meldet jede Änderung eines Auftrags sofort, beim Verbinden mit den Zusammenfassungen der Aufträge.
* **Kalibrierung an einer Stelle:** Die Konfigurationsdateien und abgestimmten Werte jeder Maschine liegen auf dem Server, sodass alle Clients mit denselben Zahlen planen.
* **Ein Auftrag, der beim Stopp des Servers lief, wird als fehlgeschlagen markiert:** Niemand weiß, wo die Maschine war, daher setzt nichts von selbst fort.
* **Dauerhafte Dateien:** Benutzer, Token, Maschinen und Aufträge sind JSON-Dateien, die über eine temporäre Datei geschrieben werden, die auf die Platte geschrieben wird, bevor sie die alte ersetzt; danach wird der Ordner geschrieben; die ersetzte Datei bleibt einmal als `<Name>.bak` erhalten. Eine beschädigte Datei bleibt ein Fehler und nie ein stiller Neustart bei null, aber wenn die Kopie in Ordnung ist, nennt der Fehler sie und sagt, wie man wiederherstellt (sie über die Datei kopieren); sie wird nie von selbst geladen.
* **Aktualisierungen von GitHub:** mit `updates_dir` bietet der Server einem Administrator die Prüfung der neuesten Releases von sich selbst und von EH3D-STUDIO und deren Aktualisierung an (`/api/v1/updates`); ein kleiner, von systemd gestarteter Helfer (`deploy/eh3d-update.py`) lädt herunter, prüft den SHA-256 jeder Datei, lehnt ein Archiv mit Namen außerhalb seines Ordners ab, ersetzt den installierten Ordner (der alte bleibt als `.previous`) und startet den Dienst neu. Er verlangt eine Signatur: Der Rechner braucht die Datei `/etc/eh3d-update.signers` und das Release muss die OpenSSH-Signatur (`.sig`) jeder Datei veröffentlichen, die sich prüfen lassen muss; ohne die Datei oder ohne gültige `.sig` wird nichts installiert. Ein Release, das neuer ist als das letzte ohne ihn veröffentlichte, braucht außerdem seinen Release-Nachweis `eh3d-release.json` (Repository, Version sowie Name, Architektur und SHA-256 jeder Datei), auf dieselbe Weise signiert: Fehlt er, stammt die Signatur von einem anderen Schlüssel oder passt er nicht zum Download, wird nichts installiert. Die nur per Hash geprüfte Installation muss absichtlich erlaubt werden (der Schalter `update_allow_unsigned` der Sicherheitsseite von Studio, `require_signature` in den Einstellungen des Helfers oder seine Option `--allow-unsigned`), und selbst dann muss eine veröffentlichte Signatur stimmen. Er ersetzt sich selbst durch die Kopie aus dem Release. Getestet mit durch Attrappen ersetzten GitHub und systemd, nie an einer echten Installation. Ein Administrator kann außerdem die Version wiederherstellen, die die letzte Aktualisierung zurückgelassen hat, und den Verlauf der Aktualisierungen leeren.
* **Betrieb:** SIGTERM (`systemctl stop`) stoppt zuerst die laufenden Maschinen und dann den Server, der Reihe nach; die systemd-Unit ist gehärtet (`UMask=0077`, Gruppe `dialout`, keine Home-Ordner, keine neuen Rechte); `GET /api/v1/health` liefert die Version, die Revision der Schnittstelle und `ok` oder `degraded` (ein volles oder schreibgeschütztes Laufwerk oder ein Panic, der eine Sperre vergiftet hat, was der Server jetzt übersteht), und mehr für angemeldete Nutzer; ein nächtlicher Timer sichert den Datenordner (`deploy/eh3d-backup.py`); `deploy/Caddyfile.example` und `docs/DEPLOY.md` geben HTTPS mit Caddy. Diese Dateien sind nur als Dateien getestet, nie auf der CM5.
* **Zustand, Support und Sicherung:** Ein Administrator sieht Prozessor, Speicher, Datenträger und Temperatur des Rechners, lädt ein Supportpaket ohne Namen, Adressen oder Geheimnisse herunter und erstellt mit `backup_enabled` eine verschlüsselte Sicherung des Datenordners, die beim nächsten Start wiederhergestellt wird (`/api/v1/system`). Nur in den Tests erprobt.
* **Wer mehr nachweisen muss:** Eine Anmeldung an einer registrierten Station verlangt den Code der Zwei-Schritte-Anmeldung, außer diese Station darf darauf verzichten (standardmäßig aus); die Sicherung fragt erneut nach Passwort und Code; eine `.eh3d`-Datei mit Quellcode lädt nur ein Administrator herunter; die Passwörter eines Fabrikpakets gehen nur über HTTPS oder vom Rechner des Servers aus. Auch das Anlegen eines Benutzers, das Setzen eines Passworts, das Anheben einer Rolle, das Erstellen oder Erneuern eines Tokens und das Entfernen der Zwei-Schritte-Anmeldung einer anderen Person verlangen das Kontopasswort (und den Code, wenn die Zwei-Schritte-Anmeldung aktiv ist; niemand muss sie einschalten); ein Programmtoken darf nichts davon, außer `tokens_manage_accounts` ist eingeschaltet (standardmäßig aus). Studio und die mobilen Apps müssen diesen Regeln folgen ([docs/CLIENT_SYNC.md](docs/CLIENT_SYNC.md)). Nur in den Tests erprobt.
* **Der Knoten am Bohrkopf über den Server:** nennt die Konfiguration einer Maschine den Knoten (`head_address`, `head_token`), reicht der Server seinen Status weiter (`GET /api/v1/machines/:id/head/status`), seine Kamera als MJPEG (`.../head/stream`, für einen Browser mit dem Token in der Adresse) und eine Messung des Tisches (`POST .../head/measure`, Bediener), sodass ein Programm in einem anderen Netz ihn mit derselben Anmeldung erreicht. Getestet mit einem Ersatzknoten, nie mit einem echten.
* **Die Versionen der Knoten, nur lesend:** Mit `node_versions_enabled` stellt `GET /api/v1/nodes/versions` neben jeden Zuführer-, Kopf- und Bohrkopfknoten die gemeldete Version und die in `server.cfg` erwartete und markiert ältere und solche ohne Angabe. Diese Route liest nur. Standardmäßig aus; nur mit Knoten im Speicher erprobt.
* **Bohrknoten aktualisieren, standardmäßig aus:** Mit `node_update_enabled` sendet ein Administrator vom Server aus ein signiertes Firmware-Abbild an einen Bohrknoten, jedes Mal mit Bestätigung durch das Kennwort der Anmeldung (und den Code des zweiten Schritts) und bei stehender Maschine; jeder Knoten hat einen eigenen Schlüssel, den der Server erzeugt und nur einmal zeigt, und wird über HTTP oder über HTTPS angesprochen, wobei nur dem Zertifikat vertraut wird, dessen Fingerabdruck eine Person bestätigt hat (`docs/NODE_UPDATE.md`). Nur mit einem Knoten im Speicher erprobt, nie an einem echten Knoten.
* **Die Qualitätsprüfung mit der Kamera des Kopfes:** Der Server schaltet den LED-Ring ein, holt ein Bild vom Knoten, beurteilt es mit dem Analysator der Werkstatt (das Profil jeder Maschine verwahrt der Server), lässt den Ring zeigen, wie es ausging (grün oder rot blinkend), und behält die letzte Prüfung, damit der Bildschirm an der Maschine und die Telefone sie zeigen: `GET/POST .../head/light`, `GET .../head/snapshot`, `POST/GET .../head/inspect`, `GET/PUT .../head/inspect/profile` und `POST .../head/inspect/calibrate`.
* **Die Spindel der Maschine:** `GET` und `PUT /api/v1/machines/:id/spindle` nennen die Spindel, die die Maschine trägt (`original` oder `vfd`), und ihre Grenzen (Drehzahl, Vorschub im Schnitt, Eintauchvorschub, dickster Bohrer); ein Auftrag, der mehr verlangt, wird mit `spindle_limit` abgelehnt (der Sicherheitsschalter `guard` steht standardmäßig auf `reject`; mit `warn` läuft der Auftrag mit auf das Maximum der Spindel gekürzter Drehzahl durch und jede Überschreitung steht in `spindle_warnings`).
* **Fertigung (standardmäßig aus):** die Fertigungszweige einer `.eh3d`-Datei des Speichers (code, firmware, assembly, test, production, product), ein Paket für die Fabrik, das auf dem Rechner seines Besitzers signiert wird, sodass der Server den Schlüssel nie hat, und der Import der zurückkommenden Lose; ein Los eines anderen Projekts wird immer abgelehnt, und Ergebnisse ohne gültige Signatur werden abgelehnt, außer ein Administrator verlangt ausdrücklich ihre Annahme. Nur in den Tests erprobt. Siehe [docs/FABRICATION.md](docs/FABRICATION.md).
* **Ein Projektspeicher mit Versionen:** eine Datei wird nie überschrieben, jedes Schreiben ist eine neue Version mit ihrem SHA-256, ein Schreiben über eine vorhandene Datei muss angeben, von welcher Version es ausgeht (`If-Match`), die Bytes werden bei jedem Lesen gegen ihren Hash geprüft, und Namen, die den Ordner verlassen könnten oder Windows gehören, werden abgelehnt.
* **Maschinen hinter Plugins:** die Bungard-Maschinen sind das Plugin `bungard` (dieselben Maschinen, dieselben Aufträge, dieselben alten Routen), ein Plugin `demo` ohne Hardware dient den Tests, und die Simulatoren `laser` (Grenzen für Leistung und Vorschub, ein Not-Halt, der sperrt), `pnp` (Zuführer und Bestückungsaufträge) und `pcb` (Prüfungen und Berichte) dienen den Programmen für Laser, Bestückung und Platinen; `cnc` (ein auf den Verfahrweg begrenztes Programm, ein Jog mit Grenzen, ein Not-Halt, der sperrt, bis ein Administrator ihn freigibt), `gerber` und `cam` (Gerber-Prüfungen, G-Code für Bohren, Konturen und Isolation) und `printer3d` (Temperaturgrenzen je Modell, überwachte Heizungen, Treiber für Moonraker und OctoPrint) tun dasselbe für CNC-, Platinenwerkzeug- und 3D-Druck-Programme; eine generische Warteschlange führt den Verlauf jedes Auftrags, und ein Ereignisstrom (`GET /api/v1/events/stream`) lässt einen Client mit `Last-Event-ID` wieder anknüpfen, ohne etwas zu verlieren. Alle diese Plugins sind **nur Simulator**: ihre Fähigkeiten nennen `evidence: simulator`, das Detail jeder ihrer Maschinen nennt `simulator_only`, und über den Server lief noch nichts auf einem echten Laser, einer echten Fräse, einem Bestückungsautomaten, einer Platinenstation oder einem Drucker. Der Server kann sich im lokalen Netz ankündigen (`_eh3d._tcp`, standardmäßig aus), liefert seinen eigenen Vertrag unter `GET /api/v1/openapi.json` und beantwortet hinter einem standardmäßig ausgeschalteten Schalter und einem Schlüssel pro Maschine schreibgeschützte Routen für Moonraker- und OctoPrint-Clients. Ebenfalls simuliert: `vision` (die Ergebnisse der Kameraprogramme als Artefakte `vision-<kind>.json`) und `cad` (Prüfungen und Berichte der PHOENIX-CAD-Projektdatei), ein Marlin-Drucker an einer simulierten seriellen Leitung und, als Experiment, ein Bambu-Lab-Drucker im LAN-Modus, der nie ein Zertifikat akzeptiert, das nicht das festgelegte ist; eine Farm-Route verteilt einen Druck auf die freien Drucker und lässt jede Kopie auf einen Menschen warten; hinter zwei weiteren, standardmäßig ausgeschalteten Schaltern können die Kompatibilitätsrouten auch schreiben (in die Warteschlange hochladen, pausieren, abbrechen) und der Server kann ein Netz innerhalb der Grenzen eines Druckerprofils in G-Code schneiden. Die Slice-Route kann das Programm auch als binäre G-code-Datei (`.bgcode`) liefern und eine solche wieder lesen, und sie liest 3MF-Dateien, deren Modell mit Deflate komprimiert ist; hinter dem Schalter `bambu_lan_enabled`, standardmäßig aus, kann der Server einen echten Bambu-Lab-Drucker über TLS erreichen, dessen Zertifikat per Fingerabdruck fixiert ist, ein Experiment, das nur gegen einen Drucker im Speicher gelaufen ist. Beim Lesen eines Druckers ohne festgelegten Fingerabdruck speichert der Schalter `bambu_remember_certificate` (standardmäßig aus) das beim ersten Mal gezeigte Zertifikat und nimmt danach nur dieses an, bis ein Administrator es vergessen lässt. Mit dem Schalter `bambu_allow_files_read` (standardmäßig aus) kann ein Bediener außerdem die `.3mf`-Dateien auf dem Speicher eines solchen Druckers auflisten und herunterladen, nur lesend: Der Server kann nichts hochladen, löschen, umbenennen oder drucken, und erprobt ist es nur gegen einen von den Tests gebauten Drucker. Die Zuführer- und Kopfknoten einer Pick-and-place-Maschine (EH3D-NODE-PNP-FEEDER und EH3D-NODE-PNP-HEAD) lassen sich registrieren (`/api/v1/pnp/nodes`, standardmäßig aus mit `pnp_nodes_enabled`): Der Server fragt sie mit ihrem Token ab, zeigt ihren Zustand in der API und in der Flotte und behandelt Stille, ein abgelehntes Token oder einen Knoten, der sich im sicheren Zustand meldet, als nicht bereit; solange startet kein Auftrag dieser Maschine (nur Simulator: die Tests fragen Knoten im Speicher ab). Mit `pnp_head_outputs_enabled` (ab Werk aus) kann eine Person außerdem den Pastendispenser und die allgemeinen Aktoren eines Kopfknotens benutzen und seinen Selbsttest anordnen: Etwas einzuschalten verlangt die Rolle Bediener, nie ein Programm-Token oder ein Telefon, in Studio das erneut eingegebene Passwort, einen bereiten Knoten und keinen laufenden Auftrag auf seiner Maschine; Ausschalten und Stoppen bleiben offen, und der Stopp aller Maschinen schaltet diese Ausgänge ab (nur gegen einen Kopf im Speicher erprobt, nie an einem echten). Ein Auftrag für Laser, Pick-and-place oder CNC hat einen Hash, den eine Person freigeben kann (`/api/v1/work/jobs/{id}/authorize`); mit `work_require_authorization` startet er nur mit dieser Freigabe. Die Befehle an einen Drucker mit Klipper oder OctoPrint lassen sich abschalten (`printer3d_lan_enabled`, ab Werk an): Er wird dann gelesen, und gesendet werden nur Pause, Abbruch, Heizungen aus und der Not-Halt.
* **Beobachtete Drucker, nur lesend:** eine Liste von 3D-Druckern (Bambu Lab im LAN-Modus über TLS mit fixiertem Zertifikat, Klipper über Moonraker oder simuliert), deren Zustand der Server liest und unter `/api/v1/printers` zeigt: Temperaturen, Fortschritt, Restzeit, Schichten, Warnungen und ob es eine Kamera gibt. Er sendet einem Drucker nie einen Befehl, G-Code oder eine Datei, und keine Route könnte es. Aus bis `printers_enabled`; Zugangscode oder Schlüssel eines Druckers werden getrennt aufbewahrt und als `***` gezeigt. Nur mit Druckern im Speicher erprobt: nichts lief gegen einen echten Drucker. Jeder Drucker hat außerdem seinen Zustand und seine Meldungen in einfachen Worten in den acht Sprachen (`GET /api/v1/printers/{id}/access`, mit einem Ton, einem Sprechtext und einem Hinweis auf große Schrift für die Clients) und einen Verlauf, wie seine Drucke begannen und endeten (`GET /api/v1/printers/{id}/history`); die Übersetzungen hat kein Muttersprachler geprüft.
* **Eine Anmeldung für jede Anwendung:** die Anmeldung sagt, für welche Anwendung sie gilt, jede Person sieht und schließt ihre offenen Sitzungen, ein Administrator die jeder anderen, Passwörter und Sperre folgen den Einstellungen, und das Audit hält Anmeldungen, Ablehnungen und Schließungen fest, nie ein Geheimnis; `GET /api/v1/auth/policy` zeigt dem Studio die Sicherheitsschalter.
* **Handbetrieb aus Studio:** Tippbetrieb oder Testschuss aus Studio verlangen die erneute Eingabe des Passworts (vom Server geprüft, endet nach `motion_unlock_s` ohne Nutzung, standardmäßig 5 Minuten) und eine gehaltene Taste wie am Telefon; Loslassen oder der Verlust der Seite oder des Netzes stoppt die Maschine. Nur an den Simulatoren erprobt. Beides ist **standardmäßig aus**: Ein Administrator schaltet zuerst `hand_motion_enabled` ein.
* **Zustand über MQTT, standardmäßig aus:** mit `mqtt_publish_enabled` veröffentlicht der Server seinen Zustand, die Zahl der Aufträge sowie Zustand und Fortschritt jeder Maschine auf dem eigenen MQTT-Broker. Er sendet nur: keine Befehle, keine Namen, keine Geheimnisse. Nur gegen einen Broker im Speicher erprobt ([docs/MQTT.md](docs/MQTT.md)).
* **Programme vom Telefon für CNC und Laser, ab Werk aus:** eine kurze Liste dessen, was die Datei enthalten darf, danach die Grenzen der Maschine; der Auftrag bleibt immer zurückgehalten und wird nur in Studio oder an einem Bedienfeld gestartet, nie vom Telefon. Nur Simulator.

## 🔒 Sicherheit und Schutz

| Bedrohung | Abwehr |
|---|---|
| Jeder im Netz, der Anfragen sendet | jede Anfrage außer Gesundheitsprüfung, Ersteinrichtung und Anmeldung braucht ein Token (`Authorization: Bearer`, beim Websocket `?ticket=`); drei Rollen: Betrachter liest, Bediener führt Aufträge aus, Administrator verwaltet Benutzer, Tokens und Maschinen |
| Ein Passwort erraten | fünf falsche Passwörter sperren den Namen, 30 s und dann 60 s, 120 s und so weiter, solange sie anhalten (`429 throttled`); die Antwort sagt nicht, welcher Teil falsch war, und ein unbekannter Name kostet so viel wie ein bekannter |
| Eine Kopie des Datenordners | Passwörter sind Argon2id-Hashes; Sitzungs- und Programm-Tokens sind zufällig und nur ihr SHA-256 wird gespeichert, sodass eine Kopie des Ordners niemanden anmeldet; das Token eines Knotens zeigt die API nie |
| Übernahme eines frischen Servers | Der erste Administrator wird mit einem Einrichtungscode angelegt, den nur die Konsole ausgibt |
| Alle aussperren | Der letzte Administrator kann nicht gelöscht, deaktiviert oder herabgestuft werden (`409 last_admin`) |
| Ein Auftrag, der von selbst startet, oder ein zweiter Auftrag auf einer Maschine | Ein Auftrag wird bereit angelegt; nur ein Bediener startet ihn, und eine Maschine führt einen Auftrag zur Zeit aus |
| Ein Plan, der den Tisch träfe oder ein fehlendes Werkzeug nutzte | Die Planung weist Bohrungen und Pfade außerhalb des Tisches sowie fehlende oder außerhalb des Bereichs liegende Werkzeuge mit einem Code ab |
| Der Server stirbt, während die Maschine fährt | Der Knoten stoppt von selbst, wenn seine Verbindung still wird; der Auftrag wird als fehlgeschlagen markiert und setzt nie von selbst fort; der Dienst stoppt seine Aufträge bei SIGINT |
| Eine riesige Anfrage | Der Rumpf ist begrenzt (`max_body_mb`, standardmäßig 8 MB) |
| Nicht wissen, wer etwas getan hat | eine Audit-Zeile für jede Anmeldung (auch fehlgeschlagene), jeden Auftrag, Stopp und jede Änderung, auf der Konsole und in `audit.jsonl`; ein Auftrag sagt, wer ihn gestartet und wer ihn gestoppt hat; kein Geheimnis wird geschrieben |
| Ein Client, der seine eigene Adresse in den Proxy-Header schreibt | `X-Forwarded-For` wird nur mit aktiviertem `trust_forwarded_for` und nur bei einer Verbindung von 127.0.0.1 geglaubt; standardmäßig aus |
| Ein vergessenes Programm-Token auf einem geliehenen Laptop | Tokens können ablaufen (`days`, `token_default_days`), und die Liste zeigt, wann jedes zuletzt verwendet wurde |
| Ein Thread des Servers gerät in Panik | mit `exit_on_panic` (an) werden die laufenden Aufträge gestoppt und der Server beendet sich, damit systemd ihn neu startet |
| Eine beschädigte Datendatei | ein Fehler, nie ein stiller Start bei null |
| Ein Dienst mit zu vielen Rechten | Die systemd-Unit läuft unter eigenem Benutzer mit `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` und nur drei beschreibbaren Ordnern (Daten, Updates und Einstellungen) |
| Ein Auftrag, der von der Spindel mehr verlangt, als sie gibt | ist für die Maschine eine Spindel gewählt, lehnt die Planung Drehzahlen oder Vorschübe über ihren Grenzen ab (`422 spindle_limit`), sowohl beim Anlegen als auch beim Start; der Schalter steht auf `reject`, solange ein Administrator nicht `warn` setzt |

**Was nicht abgewehrt wird:** Der Server beendet kein TLS, daher laufen Tokens und Passwörter im Klartext durch das Netz, wenn man kein HTTPS davorsetzt; das Token des Websockets steht in der Adresse; er wurde nicht unabhängig geprüft. Melde eine Schwachstelle privat (siehe [SECURITY.md](SECURITY.md)).

## 🔌 Schnittstellen

| Schnittstelle | Was es ist | Wo |
|---|---|---|
| REST | `/api/v1/`: `health`, `setup`, `login`, `logout`, `session`, `account`, `users`, `tokens`, `updates`, `machines` (mit `preview` und `jobs`), `jobs` (mit `start`, `confirm`, `cancel`); JSON hinein und heraus, Fehler als `{"error","detail"}` | [docs/API.md](docs/API.md), `src/api.rs` |
| Websocket | `GET /api/v1/events?ticket=...`: ein `hello` mit den Zusammenfassungen der Aufträge, danach `job` und `job_removed` bei jeder Änderung | [docs/API.md](docs/API.md) |
| Zur Maschine | die `connection` einer Maschine ist `node` (ein EH3D-NODE-BUNGARD unter einer Adresse mit seinem Token) oder `demo` (der Simulator) | [docs/API.md](docs/API.md), `src/machines.rs` |
| Kommandozeile | `eh3d-server [--config DATEI] [--check]`; `--help` listet es auf; `--check` prüft die Einstellungen und den Datenordner, ohne zu starten (Exit-Code 1, wenn eine Prüfung fehlschlägt, 2 bei falschem Aufruf) | `src/main.rs` |
| Dienst | eine Binärdatei, standardmäßig Port 18200, eine systemd-Unit | [docs/DEPLOY.md](docs/DEPLOY.md), `deploy/eh3d-server.service` |
| Gemeinsame Dienste | `/api/v1/apps/{app}/projects`, `catalogs`, `plugins`, `work`, `notifications`, `auth`; `GET /api/v1/events/stream` sendet Server-Sent Events | [docs/SERVICES.md](docs/SERVICES.md), [docs/openapi.yaml](docs/openapi.yaml) |

## ⚙️ Konfiguration

`server.cfg` (oder die mit `--config` angegebene Datei) enthält 154 optionale Schlüssel; ein unbekannter Schlüssel oder ein Wert außerhalb des Bereichs ist beim Start ein Fehler. `server.cfg.example` erklärt sie.

| Schlüssel | Standard | Bereich | Was er bewirkt |
|---|---|---|---|
| `listen` | `127.0.0.1:18200` | eine Adresse und ein Port | wo der Server lauscht; standardmäßig nur dieser Rechner (18200 ist sein eigener Port) |
| `network_open` | `false` | true oder false | auf allen Adressen des Rechners lauschen, wenn `listen` nur dieser Rechner ist; ein Schalter der Sicherheitsseite, beim Start des Servers gelesen |
| `update_allow_unsigned` | `false` | true oder false | dem Update-Helfer erlauben, ein Release ohne Signatur zu installieren, wenn sein Hash stimmt; ein Schalter der Sicherheitsseite (aus: eine Signatur ist nötig) |
| `data_dir` | `data` | ein Ordner | wo Benutzer, Tokens, Maschinen und Aufträge liegen; sichern |
| `session_hours` | 12 | 1 bis 720 | wie lange eine Anmeldung gilt |
| `max_body_mb` | 8 | 1 bis 256 | die größte Anfrage in Megabyte |
| `keep_jobs` | 200 | 10 bis 100.000 | wie viele beendete Aufträge die Liste behält |
| `exit_on_panic` | `true` | true oder false | wenn ein Thread in Panik gerät: Maschinen stoppen und beenden, damit der Dienst neu startet (false: nur die Panik schreiben) |
| `backup_enabled` | `false` | true oder false | ob ein Administrator verschlüsselte Sicherungen des Datenordners erstellen und wiederherstellen darf |
| `tokens_manage_accounts` | `false` | true oder false | ob ein Programmtoken mit Administratorrechten Benutzer und Token anlegen, Passwörter setzen und Rollen anheben darf |
| `trust_forwarded_for` | `false` | true oder false | übernimmt die Adresse des Clients aus `X-Forwarded-For`, nur bei einer Verbindung von 127.0.0.1 (dem lokalen Proxy) |
| `persist_sessions` | `false` | true oder false | speichert die Anmeldungen auf dem Datenträger (nur den Hash jedes Tokens), damit ein Neustart niemanden abmeldet |
| `token_default_days` | 0 | 0 bis 3650 | Tage, die ein Programm-Token gültig ist, wenn keine angegeben werden (0: läuft nicht ab) |
| `events_ping_s` | 30 | 1 bis 3600 | Sekunden zwischen den Pings des Event-Websockets |
| `events_idle_s` | 90 | 2 bis 86400 | Sekunden ohne Lebenszeichen (ein Pong zählt), bevor dieser Websocket geschlossen wird |
| `audit_file` | `true` | true oder false | schreibt das Audit (wer was getan hat) zusätzlich zur Konsole in `audit.jsonl` |
| `job_log` | `true` | true oder false | schreibt zu Beginn und am Ende jedes Auftrags eine Zeile in `eh3d-jobs.log` |
| `log_max_kb` | 1024 | 16 bis 1048576 | Kilobyte, ab denen Audit und Auftragsprotokoll beiseitegelegt werden (eine ältere Kopie bleibt) |

Die Grenzen und Schalter der gemeinsamen Dienste (Speicher, Kataloge, Warteschlange, Ereignisstrom, Anmeldungen, Passwörter) sind Schlüssel derselben Datei, jeder in `server.cfg.example` erklärt; `GET /api/v1/auth/policy` zeigt einem Administrator die Sicherheitsschalter.

Namen von Benutzern und Tokens: Buchstaben, Ziffern, `.`, `_` und `-`, bis 32 Zeichen; Passwörter: 8 bis 128 Zeichen. Die an jeder Maschine abgestimmten Werte stehen nicht hier: Sie liegen im Datensatz der Maschine, im Format der Maschinendatei der Programme.

## 🚀 Schnellstart

Du brauchst eine stabile Rust-Toolchain sowie EH3D-DRILLPRO und EH3D-ROUTEPRO neben diesem Ordner (der Server nutzt ihre Bibliotheken).

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
python -I tools/ci_validate.py
```

Starte ihn mit `run.bat` (Windows) oder `./run.sh` (Linux); bei Bedarf baut er zuerst. Solange es keinen Benutzer gibt, zeigt die Konsole einen Einrichtungscode: Lege den Administrator mit `POST /api/v1/setup` an, melde dich an, füge die Maschine mit Adresse und Token ihres Knotens hinzu und erzeuge für jedes Programm ein Token. `server.cfg.example` listet die Einstellungen auf; `docs/DEPLOY.md` installiert ihn als Dienst auf der CM5.

## 🧪 Tests

Die Suite hat 1898 Tests (`cargo test`, in der CI unter Windows und Linux mit COMMON, DRILLPRO und ROUTEPRO neben dem Server ausgeführt): 942 in den Modulen (Einstellungen und ihre Bereiche, Benutzer, Rollen, Tokens, die Bremse bei falschen Passwörtern, die Dateien und das Auftragsbuch, die Planung), 55 an der Schnittstelle von Ende zu Ende über den echten Router (`tests/api.rs`), 2 für die Beispiele der Antworten, die die Clients lesen (`tests/examples.rs`) und 7 mit den echten Programmen, die ihre Aufträge an einen echten Server auf einem echten Port schicken, mit der Maschine im Simulator (`tests/programs.rs`). Die übrigen Dateien von `tests/` bringen 890 weitere (die vier gemeinsamen Dienste mit ihren Dokumenten, Artefakte, Rechenaufgaben, Freigaben, Ereignisse, den Fehlerkatalog, die Routen des API-Dokuments, einen Stopp per Signal und eine Panik). Die CI führt außerdem `cargo fmt --all --check`, `cargo clippy` mit Warnungen als Fehlern und `python -I tools/ci_validate.py` aus. Nichts davon wurde gegen einen echten Knoten oder eine echte Maschine getestet. Der Helfer, der die Aktualisierungen macht, hat 74 weitere eigene Tests (`python -I tests/test_update_helper.py`, mit durch Attrappen ersetzten GitHub und systemd). Zwei weitere Testdateien prüfen, dass ein Panic, der eine Sperre vergiftet, den Server nicht anhält (`tests/poison.rs`), und dass das echte Binary bei SIGTERM stoppt (`tests/sigterm.rs`, unter Linux); die Sicherung und die Dateien der Bereitstellung haben 14 und 24 eigene Tests (`tests/test_backup.py`, `tests/test_deploy_files.py`). Zwei weitere Testdateien prüfen den Event-Websocket auf einem echten Socket (`tests/events.rs`, 3 Tests) und den Katalog der Fehlercodes gegen den Quelltext des Servers (`tests/errors.rs`, 3 Tests). Der Vertrag der Routen wird von `tests/openapi.rs` (6 Tests) und von `python -I tools/check_openapi.py` gegen den Router geprüft; Letzteres führt die CI ebenfalls aus.

## 🏗️ Build und Veröffentlichung

Die Version steht in `Cargo.toml` und in `eh3d.project.json`, und jede Version hat ihren Eintrag in [CHANGELOG.md](CHANGELOG.md). `build.sh` / `build.bat` bauen die Release-Binärdatei (`target/release/eh3d-server`) mit einem Live-Panel, und `test.sh` / `test.bat` führen nur die Tests aus; keines ändert die Version. Es wurde noch kein Release veröffentlicht. Auf einer CM5 (aarch64-Linux) baut man ihn auf der Maschine selbst; `docs/DEPLOY.md` installiert ihn als Dienst.

## 📂 Struktur des Repositorys

<p align="center">
  <img src="images/repository-structure.svg" alt="Struktur des Repositorys EH3D-SERVER" width="100%">
</p>

<details>
<summary>Textversion des Baums</summary>

```text
EH3D-SERVER/
├── src/
│   ├── api.rs                                                                                           die REST-Routen und der Websocket
│   ├── auth.rs                                                                                          Benutzer, Rollen, Tokens und die Bremse bei falschen Passwörtern
│   ├── plan.rs                                                                                          von der Anfrage zu den Elementen, die die Maschine ausführt
│   ├── jobs.rs state.rs                                                                                 die Aufträge und woraus der Server im Betrieb besteht
│   ├── audit.rs errors.rs panic.rs                                                                      Audit, Protokoll, Fehlercodes, Ausstieg bei Panik
│   ├── machines.rs store.rs                                                                             die Maschinen und die über eine temporäre Datei geschriebenen Dateien
│   ├── config.rs lib.rs main.rs                                                                         die Einstellungsdatei, die Bibliothekswurzel und das Programm
│   ├── settings.rs                                                                                      der Vertrag der Einstellungsschlüssel
│   ├── updates.rs  head.rs                                                                              die Aktualisierungen der Dienste
│   ├── inspect.rs                                                                                       die Qualitätsprüfung mit der Kamera des Kopfes
│   ├── gcode.rs gcode_run.rs                                                                            freier G-Code: Bereinigen, Lesen und Ausführen am Simulator oder an GRBL
│   ├── spindle.rs                                                                                       die Spindel einer Maschine, ihre Grenzen und der Sicherheitsschalter
│   ├── pstore.rs api_pstore.rs                                                                          der Projektspeicher: Versionen, Sperren, Container
│   ├── api_fabrication.rs                                                                               Fertigung: Zweige, Werkspaket, Lose
│   ├── catalogs.rs api_catalogs.rs                                                                      die gemeinsamen Kataloge: Materialien, Werkzeuge, Bibliotheken
│   ├── plugins.rs work.rs feed.rs api_work.rs                                                           Maschinen-Plugins, Auftragsschlange, Ereignisse, Meldungen
│   ├── laser.rs pnp.rs pcb.rs plugin_*.rs                                                               die simulierten Laser-, Bestückungs- und Platinenmaschinen
│   ├── printers.rs api_printers.rs printer_readers.rs printer_status.rs                                 die beobachteten 3D-Drucker, nur lesend
│   ├── printer_access.rs printer_history.rs                                                             die Drucker in einfachen Worten und der Verlauf ihrer Drucke
│   ├── bambu_state.rs bambu_source.rs bambu_net.rs bambu_command.rs bambu_files.rs                      der Zustand eines Bambu-Druckers, nur lesend
│   ├── pnp_nodes.rs api_pnp_nodes.rs                                                                    die Knoten der Pick-and-place-Maschinen
│   ├── pnp_head.rs api_pnp_head.rs                                                                      Dispenser, Aktoren und Selbsttest eines Kopfes, ab Werk aus
│   ├── node_versions.rs                                                                                 die Firmware-Versionen der Knoten, nur lesend
│   ├── node_update.rs api_node_update.rs                                                                die Firmware-Aktualisierung der Bohrknoten
│   ├── cnc.rs gerber.rs cam.rs                                                                          die simulierte CNC-Maschine und die Gerber- und CAM-Worker
│   ├── mdns.rs compat.rs                                                                                mDNS-Ankündigung und Kompatibilitätsschlüssel
│   ├── printer3d.rs printer_drivers.rs simjobs.rs simclock.rs secrets.rs                                die 3D-Drucker, ihre Treiber und was die Simulationen teilen
│   ├── marlin.rs bambu.rs bambu_mqtt.rs tls_pin.rs printer_lan.rs slicer.rs api_slice.rs multipart.rs   die Marlin- und Bambu-Lab-Drucker (simuliert) und der kleine Slicer
│   ├── bgcode.rs inflate.rs heatshrink.rs                                                               binäre G-code-Dateien (.bgcode) und die Kompression, die sie verwenden
│   ├── apps.rs api_auth.rs                                                                              die Anwendungen und die einmalige Anmeldung für alle
│   └── backup.rs health.rs api_system.rs                                                                Systemzustand, Supportpaket und verschlüsselte Sicherung
├── tests/                                                                                               die Schnittstelle von Ende zu Ende im Simulator und die echten Programme gegen einen echten Server
├── docs/                                                                                                die API, ihr OpenAPI-Vertrag, die Anleitung zum Betrieb des Servers und die Daten der beiden Bilder
├── deploy/                                                                                              die systemd-Units und Helfer des Dienstes
├── server.cfg.example                                                                                   die Einstellungsdatei mit jeder erklärten Taste
├── tools/                                                                                               CI- und README-Prüfung, OpenAPI, das Skript-Panel und die Bildwerkzeuge
├── images/                                                                                              Banner und die Bilder von Architektur und Repository-Struktur
├── .github/                                                                                             CI- und Release-Workflows, Vorlagen für Issues und Pull Requests
├── build.sh build.bat                                                                                   baut die Release-Binärdatei mit einem Live-Panel
├── run.sh run.bat                                                                                       startet den Server (baut bei Bedarf zuerst)
├── eh3d.project.json                                                                                    Manifest: Version, Rolle, Reifegrad und Build-Befehl
├── Cargo.toml Cargo.lock                                                                                das Rust-Paket, seine Abhängigkeiten und die Bibliotheken der beiden Programme
├── rust-toolchain.toml                                                                                  die festgelegte Rust-Toolchain
├── CHANGELOG.md                                                                                         was sich in jeder Version geändert hat
├── SECURITY.md SUPPORT.md                                                                               Schwachstellen melden und Fragen stellen
└── CONTRIBUTING.md CODE_OF_CONDUCT.md LICENSE                                                           Mitwirken, Verhaltenskodex und Lizenz
```

</details>

## 🗺️ Roadmap und bekannte Grenzen

**Bekannte Grenzen heute**

* Über den Server lief nichts auf einer echten Maschine: Die Aufträge liefen nur gegen den Simulator, und die Verbindung zum EH3D-NODE-BUNGARD wurde nie echt erreicht.
* Der Server beendet kein TLS; setze HTTPS davor, bevor etwas von außen ihn erreicht. Er wurde nicht unabhängig geprüft.
* Von den Clients neben den Programmen gibt es EH3D-STUDIO und die Android-App; die iOS-App und die Touch-Panels sind in Entwicklung. Keiner wurde an einer echten Maschine probiert.
* Er braucht die Ordner von EH3D-DRILLPRO und EH3D-ROUTEPRO neben sich, weil er ihre Bibliotheken nutzt.
* Ein Auftrag, der beim Stopp des Servers lief, wird als fehlgeschlagen markiert und setzt nicht fort.
* Keine Anwendung nutzt die gemeinsamen Dienste bisher (Projektspeicher, Kataloge, generische Warteschlange, einheitliche Anmeldung): sie sind beschrieben und auf einem Rechner getestet, nicht mit einem echten Client oder einer echten Maschine.

**Als Nächstes**

* Einen ganzen Auftrag über Server und Knoten auf einer echten Maschine ausführen.
* HTTPS im Server selbst.
* Die Lampen und den Puffer des Knotens nutzen, um einen festgehaltenen Auftrag zu beenden, wenn der Server wegfällt.
* Den ersten Client neben den Programmen bauen.

## 🌍 Sprachen

README und Texte gibt es auf Englisch, Spanisch, Französisch, Italienisch, Deutsch, Chinesisch, Japanisch und europäischem Portugiesisch.

## 🔗 Verwandte Projekte

* [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO): das Bohrprogramm; seine Bibliothek plant und führt die Bohraufträge aus
* [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO): das Fräsprogramm; seine Bibliothek plant die Fräsaufträge
* [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD): der Knoten im Gehäuse der Maschine, mit dem der Server spricht
* [EH3D-COMMON](https://github.com/JuanenRac/EH3D-COMMON): die gemeinsamen Teile der Familie

## 📚 Dokumentation

* [Die API](docs/API.md): jede Anfrage, der Auftrag und die Ansicht, die ein Client zeichnet, die Zustände und der Websocket.
* [Die Routen](docs/openapi.yaml): der OpenAPI-Vertrag jeder Route (Rolle, Scope, Schemas, Beispiele und Fehlercodes), mit ihrer Tabelle in [docs/ROUTES.md](docs/ROUTES.md).
* [Der Einstellungsvertrag](docs/CLIENT_SYNC.md): jeder Schlüssel von `server.cfg` mit Bereich, Standardwert, Änderungsweg und Texten in acht Sprachen (`docs/settings-contract.json`, geliefert von `GET /api/v1/settings/contract`) und wie Studio und die Apps damit Schritt halten. `GET /api/v1/settings/values` ist die leichte Nur-Lese-Ansicht für jede Anmeldung (einige KB, mit `ETag`, ohne Geheimnis, Text oder Pfad) für die Bildschirme der Maschinen.
* [Die gemeinsamen Dienste](docs/SERVICES.md): der Projektspeicher, die gemeinsamen Kataloge, die Maschinen-Plugins mit Warteschlange und Ereignissen und die einheitliche Anmeldung, jeder mit eigener Seite ([PROJECT_STORE.md](docs/PROJECT_STORE.md), [CATALOGS.md](docs/CATALOGS.md), [MACHINE_PLUGINS.md](docs/MACHINE_PLUGINS.md), [AUTH.md](docs/AUTH.md)).
* [Der Entwurfslauf, das Audit und die Sicherheitsschalter](docs/DESIGN_RUN.md): das installierte Entwurfsprogramm auf einer Platine eines Projekts ausführen, mit dem Bericht als Datei des Projekts, und was der Administrator bei laufendem Server liest und ändert ([AUTH.md](docs/AUTH.md)).
* [Den Server betreiben](docs/DEPLOY.md): der Build, der erste Start, der Dienst auf der CM5 und die Sicherheit der Bereitstellung.
* [Änderungsprotokoll](CHANGELOG.md)

## 🤝 Mitwirken und Community

* Führe vor einem Pull Request `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` und `python -I tools/ci_validate.py` aus: alles muss bestehen. Siehe [CONTRIBUTING.md](CONTRIBUTING.md) und den [Verhaltenskodex](CODE_OF_CONDUCT.md).
* Das README gibt es in acht Sprachen: Eine Textänderung wird in allen acht Dateien gemacht, und die beiden Bilder werden aus `docs/architecture.json` und `docs/structure.json` mit `tools/make_architecture.py` und `tools/make_structure.py` gezeichnet.
* Eine Änderung an einer Route der API braucht ihren Eintrag in `docs/API.md`, einen Test über den echten Router und, bei einer Anfrage, die etwas ändert, die Rolle, die sie ausführen darf. Sie braucht außerdem ihre Operation im OpenAPI-Dokument: `python tools/make_openapi.py` ausführen, das `docs/openapi.yaml`, `docs/openapi.json` und `docs/ROUTES.md` schreibt.
* Melde eine Schwachstelle privat: [SECURITY.md](SECURITY.md). Fragen, Ideen und Meldungen: electrohobby3d@gmail.com ([SUPPORT.md](SUPPORT.md)).

## 👤 AUTOR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LIZENZ

Software: GPL-3.0-or-later. Siehe [LICENSE](LICENSE). Die Hardware-Entwürfe der Suite verwenden die CERN OHL-S.
