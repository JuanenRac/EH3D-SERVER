<!-- =============================================================================
EH3D-SERVER
Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
GPL-3.0-or-later - see LICENSE
============================================================================= -->

<p align="center">
  <img src="images/EH3D_BANNER.svg" alt="EH3D-SERVER banner" width="100%">
</p>

# <img src="images/brand/png/icon-64.png" alt="" width="40" height="40" align="absmiddle"> EH3D-SERVER

<p align="center"><a href="README.md">🇺🇸 English</a> | <a href="README_spa.md">🇪🇸 Español</a> | 🇫🇷 <b>Français</b> | <a href="README_ita.md">🇮🇹 Italiano</a> | <a href="README_deu.md">🇩🇪 Deutsch</a> | <a href="README_zho.md">🇨🇳 中文</a> | <a href="README_jpn.md">🇯🇵 日本語</a> | <a href="README_por.md">🇵🇹 Português</a></p>

### Le centre des programmes EH3D : il reçoit les travaux de DRILLPRO, de ROUTEPRO et des futurs clients, les planifie, les exécute sur la machine par son nœud et dit à tous où ils en sont

<p align="center">
  <img src="https://img.shields.io/badge/License-GPL%203.0--or--later-blue.svg" alt="GPL 3.0 or later">
  <img src="https://img.shields.io/badge/Stack-Rust-DEA587.svg" alt="Rust">
  <img src="https://img.shields.io/badge/Languages-8-00E5FF.svg" alt="Languages">
  <img src="https://img.shields.io/badge/Version-0.5.0-0f6cbd.svg" alt="Version">
  <img src="https://img.shields.io/badge/Maturity-functional-4CAF50.svg" alt="Maturity">
</p>

---

**Vérification d'honnêteté - ce qui tourne aujourd'hui :** un serveur Rust (axum) avec une interface REST et websocket qui garde utilisateurs, machines et travaux, planifie un travail de perçage ou de défonçage (trous et parcours, ou un fichier Excellon ou HP-GL avec sa table d'outils) avec les bibliothèques d'EH3D-DRILLPRO et d'EH3D-ROUTEPRO, montre un aperçu et l'exécute sur une machine par son EH3D-NODE-BUNGARD ou sur un simulateur, avec les dialogues de l'opérateur, un arrêt et chaque changement annoncé au fur et à mesure. 1907 tests tournent sur un ordinateur, les travaux contre le simulateur. **Rien n'a encore tourné sur une vraie machine par son intermédiaire**, il ne termine pas le TLS, et parmi les clients en plus des programmes, EH3D-STUDIO existe (jamais essayé avec une vraie machine) et l'application Android et le panneau à côté de la machine n'existent pas encore. C'est aussi le serveur de toute application d'EH3D, avec quatre services communs (un magasin de projets, des catalogues partagés, des plugins de machine avec une file de travaux et un flux d'événements, et une connexion unique) ; ils ne tournent que dans les tests et aucune application ne les utilise encore.

---

> **État de la sûreté et de la sécurité :** ceci n'est pas un système de sûreté. Un travail ne démarre jamais tout seul : une personne ayant le rôle d'opérateur le démarre, un seul travail à la fois sur une machine, et la planification refuse les trous et parcours hors de la table ainsi que les outils manquants ou hors plage. Chaque requête exige un jeton (un lecteur lit, un opérateur exécute des travaux, un administrateur gère utilisateurs, jetons et machines) ; les mots de passe sont conservés sous forme de hachages Argon2, les jetons de session et de programme seulement en SHA-256, et le jeton d'un nœud n'est jamais montré par l'API. Le serveur est fait pour la maison ou un VPN vers elle : mets du HTTPS devant avant que quoi que ce soit de l'extérieur l'atteigne. L'arrêt de la machine ne dépend pas du seul serveur : le nœud s'arrête de lui-même quand son lien se tait. Le projet est indépendant : il n'est ni fabriqué, ni approuvé, ni soutenu par Bungard Elektronik.

## 📋 En un coup d'œil

| | |
|---|---|
| Version | `0.5.0` |
| Maturité | Fonctionnel |
| Tests | 1907 |
| Pile technique | Rust (axum, tokio) |
| Sur du matériel réel | Non : testé contre le simulateur ; rien n'a encore tourné sur une vraie machine par le serveur |

**Aller à  :** [Présentation](#-présentation) · [Architecture](#-architecture) · [Démarrage rapide](#-démarrage-rapide) · [Tests](#-tests) · [Structure](#-structure-du-dépôt) · [Liés](#-projets-liés)

## 🚦 État du projet

Chaque ligne est une partie de ce dépôt et le feu dit où elle en est aujourd'hui. Elle est écrite d'après ce que le dépôt peut montrer (tests, compilations, exécutions), pas d'après ce qui est prévu.

🟢 Fait et vérifié · 🟡 Fonctionne, avec des limites connues · 🟠 À moitié fait ou pas encore vérifié · 🔴 Pas fait ou ne fonctionne pas

| Domaine | État | Ce que cela veut dire ici |
|---|---|---|
| Logiciel | 🟡 | Un serveur Rust (axum) garde utilisateurs, machines et travaux, planifie des travaux de perçage et de défonçage avec les bibliothèques d'EH3D-DRILLPRO et d'EH3D-ROUTEPRO, montre un aperçu et exécute le travail avec des dialogues d'opérateur et un arrêt. |
| Tests | 🟡 | 1907 tests réussissent (`cargo test`) : 949 dans les modules et 958 sur l'interface de bout en bout, avec des travaux sur le simulateur (55 dans `tests/api.rs`, 7 avec les vrais programmes dans `tests/programs.rs`). |
| Interface pour les clients (API) | 🟡 | Les requêtes REST et les événements websocket sont décrits dans `docs/API.md` (les routes aussi dans le contrat OpenAPI `docs/openapi.yaml`) et couverts par les tests ; seule la connexion au serveur des programmes eux-mêmes les utilise pour l'instant. |
| Services communs | 🟠 | Le magasin de projets, les catalogues partagés, les plugins de machine avec leur file et leurs événements, et la connexion unique tournent dans les tests sur un ordinateur ; aucune application ne les utilise encore, rien n'a tourné sur une vraie machine par la file et les catalogues n'ont pas été chargés avec les vraies données de leurs programmes. |
| Clients | 🔴 | EH3D-STUDIO et l'application Android l'utilisent (aucun essayé avec une vraie machine) ; l'application iOS et les panneaux tactiles à côté des machines sont en développement et n'ont pas tourné sur du matériel. |
| Sécurité | 🟡 | Chaque requête exige un jeton avec l'un de trois rôles, les mots de passe sont des hachages Argon2 et les mauvais mots de passe sont ralentis ; le serveur ne termine pas le TLS (mets du HTTPS devant) et n'a pas eu de revue indépendante. |
| Matériel réel | 🟠 | Les travaux n'ont tourné que contre le simulateur : rien n'a tourné sur une vraie machine par le serveur. |
| Déploiement | 🟠 | Une unité systemd et `docs/DEPLOY.md` décrivent le service sur la CM5 ; ce dépôt n'enregistre aucun déploiement comme fait. |
| Intégration | 🟠 | Il planifie avec les mêmes bibliothèques qu'EH3D-DRILLPRO et EH3D-ROUTEPRO (leurs dossiers doivent être à côté de celui-ci) et parle au lien d'EH3D-NODE-BUNGARD, qu'il n'a atteint que par le simulateur. |
| Documentation | 🟡 | README en huit langues, la référence de l'API et le guide pour l'exécuter comme service. |

## 🎯 Présentation

* Les **travaux** : un travail de perçage (trous et outils, ou un fichier `.NCD` avec sa table d'outils) ou de défonçage (parcours et outils, ou un fichier `.PLT` avec sa table d'outils), planifié avec les bibliothèques des programmes, si bien qu'un client dessine et qu'une machine fait exactement la même chose ; refusé avec un code quand un trou est hors de la table ou qu'un outil manque.
* **Travaux G-code libres :** un travail `kind: gcode` porte le texte d'un programme ; le serveur le nettoie (sans commentaires ni commandes de réglages du contrôleur), juge son `S` et son `F` par rapport à la broche de la machine et l'exécute ligne par ligne sur le simulateur ou sur un contrôleur GRBL d'un port série du serveur (`connection.kind = grbl`, une compilation avec `--features serial`). Le travail peut être mis en pause (`pause`), relâché (`resume`) et arrêté (`cancel`). Un arrêt retient le mouvement et ne réinitialise le contrôleur que lorsqu'il annonce que la machine est immobile. Un travail arrêté reprend à la ligne atteinte, après la confirmation de l'opérateur : montée à une hauteur sûre, broche démarrée avec son temps de mise en vitesse, retour au point, descente et suite. Avant de rallumer la broche ou le laser, le travail demande une seconde fois, avec sa propre question, sauf si la machine est déclarée à broche (`tool_head`) ; un laser n'est allumé qu'une fois la tête revenue au-dessus du point. Avant que l'outil ne redescende dans la pièce, la tête au-dessus du point et la broche que le programme avait en marche tournant déjà, toute machine qui n'est pas déclarée à laser demande une fois de plus, avec sa propre question (`pause.plunge`). Si l'état du contrôleur ou la position ne sont pas certains, il est refusé avec le motif. Essayé seulement sur le simulateur, jamais sur un vrai contrôleur GRBL. Un programme que le contrôleur lirait autrement que le serveur (un mot illisible ou répété, une commande du contrôleur au milieu d'une ligne, du code après `M2`/`M30`, une attente de l'opérateur broche en marche) est refusé avec la ligne et le motif.
* L'**aperçu** : le travail dans l'ordre où la machine le fait, les outils avec leur nombre, la boîte englobante, une estimation du temps et l'élément auquel chaque trou est terminé - ce dont un écran a besoin pour dessiner la carte et suivre le travail.
* L'**exécution** : un travail est prêt jusqu'à ce qu'une personne le démarre ; il tourne sur la bibliothèque des programmes (la poignée de main, l'armement, la référence, les trous, l'arrêt), attend aux dialogues de l'opérateur (changer l'outil, confirmer la broche) jusqu'à ce que quelqu'un confirme, et peut être arrêté ; la machine s'arrête drivers coupés.
* Les **machines** : pour chacune, comment l'atteindre (un EH3D-NODE-BUNGARD par le réseau, ou le simulateur), le texte de ses fichiers de configuration et les valeurs réglées dessus, de sorte que l'étalonnage d'une machine vit à un seul endroit pour tous les clients.
* La **flotte et les stations** : chaque machine appartient à une station (l'établi, la salle, l'atelier) et `GET /api/v1/fleet` répond pour toutes à la fois, groupées par station, avec ce que fait chacune (libre, occupée, en attente de l'opérateur), son travail avec la progression et le nombre de travaux prêts ; les machines travaillent en même temps, un travail sur chacune.
* Les **personnes et les programmes** : des utilisateurs avec trois rôles, des jetons pour les programmes montrés une seule fois, un ralentissement sur mauvais mot de passe et un code de mise en service sur la console pour le premier administrateur.
* Les **événements** : un websocket qui envoie chaque changement d'un travail au fur et à mesure.
* Le **service** : un binaire et un petit fichier de réglages texte, sur le port 18200 par défaut (pas celui d'ARMOR ni d'HYDRA-UMC), avec une unité systemd pour la CM5.
* **Prévu, pas encore construit** : HTTPS dans le serveur lui-même, et l'usage des voyants du nœud et de son tampon pour finir un travail retenu quand le serveur disparaît.
* **Un essai à blanc du plan exact et des contrôles de bon sens dans la vue de chaque travail :** les pas d'un travail de perçage ou de fraisage sont suivis sur le papier, comme l'unité de commande les lit, et la vue porte `dry_run` (jusqu'où va chaque axe depuis ses fins de course, où finit le plan, les pas et les secondes) et `warnings` (une unité probablement fausse, un travail plus grand que la table, une échelle différente de 1). Un plan qui mène un axe au-delà de la course du fichier de la machine est refusé avec `outside_course`, ou seulement listé quand le réglage de la machine dit `dry_run = warn` ; `dry_run_margin_mm`, `sanity_tiny_mm` et `sanity_far_mm` sont des clés du même réglage. La mesure et le résumé viennent de `eh3d-summary` dans EH3D-COMMON, si bien que tous les programmes disent la même chose.
* **Le rayon de la fraise dans les travaux de détourage :** quand le réglage d'une machine donne le diamètre de sa fraise (`cutter_mm`, `cutter_mm_tN`), un fichier de tracé est usiné avec la compensation d'EH3D-ROUTEPRO (contours vers l'extérieur, découpes vers l'intérieur, trajectoires ouvertes telles que dessinées, refusé si la fraise ne passe pas) et la vue montre le parcours réellement usiné. Les trajectoires envoyées déjà calculées restent telles quelles, sauf si la requête dit `compensate_paths`. Sans diamètre rien ne change. Pas essayé sur une machine.
* **Quelques réglages peuvent être modifiés depuis un client :** un administrateur écrit avec `PUT /api/v1/settings/values` les réglages qui ne peuvent assouplir aucune protection (historique conservé, interrogations, les tâches de calcul) et, seulement vers une valeur plus stricte (plus basse), les limites (tailles, nombres et durées de ce que le serveur accepte : une valeur plus haute est refusée avec `setting_not_stricter`) ; les commentaires de `server.cfg` restent, le changement est dans l'audit et un redémarrage est nécessaire. `settings_write = false` le désactive ; l'unité systemd laisse le serveur écrire le dossier de ses réglages (`docs/DEPLOY.md`). Aucun client ne l'utilise encore.
* **Les quatre services communs, pour toute application d'EH3D :** un **magasin de projets** (fichiers dont toutes les versions sont conservées et vérifiées, `If-Match` pour que deux personnes ne s'écrasent jamais, un verrou d'édition, import et export du conteneur `.eh3dproj`), des **catalogues partagés** (matériaux, outils, profils de machine, bibliothèques et base de composants, avec recherche et `ETag`), des **plugins de machine** (tout type de machine derrière une seule interface, une file de travaux avec historique, un flux d'événements serveur et des notifications) et **une seule connexion** (l'application et le rôle comme données de la session, sessions qu'on peut lister et fermer, une politique de mots de passe et de blocage). Voir [docs/SERVICES.md](docs/SERVICES.md).
* **Révisions retirées :** le propriétaire ou un administrateur peut retirer une révision d'un projet sans supprimer son fichier, et la rétablir ensuite. Il est noté qui et quand, elle reste masquée sauf demande et rien de nouveau ne peut être créé à partir d'elle.

## 🧩 Rôle dans EH3D

EH3D-SERVER est le centre de la famille EH3D : les programmes lui envoient leurs travaux, il parle aux machines par leurs nœuds, et les autres clients voient et envoient les mêmes travaux par la même interface. Il utilise les bibliothèques d'[EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) et d'[EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) et parle à [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD).

## 🏛️ Architecture

<p align="center">
  <img src="images/architecture.svg" alt="Architecture de EH3D-SERVER : qui l'utilise, ce qu'il contient et de quoi il dépend" width="100%">
</p>

Comment les parties de ce dépôt s'articulent : qui l'utilise, ce qu'il contient et de quoi il dépend. L'image est dessinée à partir de `docs/architecture.json` et vérifiée par rapport au code.

## ✨ Fonctionnalités

* **Un aperçu qui est le plan :** l'aperçu et l'exécution réelle viennent de la même planification, donc ce que dessine le client est ce que fait la machine.
* **Un travail ne démarre jamais tout seul :** il est créé prêt et seul un opérateur le démarre ; un travail à la fois sur une machine (`409 machine_busy`).
* **Dialogues de l'opérateur par le réseau :** le travail s'arrête au changement d'outil et à la confirmation de la broche jusqu'à ce qu'un client confirme.
* **Un travail de perçage ou de défonçage peut être mis en pause (essayé sur le simulateur seulement, pas sur une machine) :** `pause` l'arrête à la fin du trou ou du tracé en cours, la tête dégagée de la pièce. Si la pause a arrêté la broche (`pause_spindle = stop`), une réponse qui nomme sa question la relance et une seconde laisse la tête repartir ; rien ne les confirme tout seul.
* **La fin d'une pause au laser se confirme à part :** à la reprise, le contrôleur rallume le faisceau ; sur une machine avec `tool_head: "laser"`, la première reprise ne fait donc que demander, et le travail continue quand une personne confirme cette question en la nommant (`grbl_laser_pause_confirm`, activé par défaut). Essayé sur le simulateur seulement, pas sur une machine.
* **Ponts, perforation et ajustement d'un travail laser en cours (désactivé par défaut, simulateur seul, non essayé sur machine) :** avec `laser_vector_bridges`, une découpe d'un travail vectoriel peut laisser des ponts ou des tirets intacts ; avec `laser_live_adjust`, une personne peut changer la puissance et la vitesse d'un travail en cours (`POST /work/machines/{id}/laser/adjust`), jamais au-delà des limites du serveur (`laser_live_adjust_power_max_pct` et `laser_live_adjust_speed_min_pct` : par défaut la puissance ne fait que baisser et la vitesse que monter) ni de celles de la machine.
* **Trait de coupe, hachures et enregistrements partagés pour PNP et LASER (simulateur uniquement, non essayé sur une machine) :** avec `laser_vector_shape` (désactivé par défaut) une découpe vectorielle peut compenser la largeur du faisceau et une gravure peut remplir ses formes fermées, dans les mêmes limites de puissance, d'avance et de plateau ; le serveur conserve aussi les phases des cartes pick-and-place et les résultats des essais de matériaux au laser (de simples enregistrements : rien ne bouge).
* **Événements en direct :** un websocket annonce chaque changement d'un travail au fur et à mesure, avec les résumés des travaux à la connexion.
* **Étalonnage à un seul endroit :** les fichiers de configuration et les valeurs réglées de chaque machine sont gardés sur le serveur, donc tous les clients planifient avec les mêmes chiffres.
* **Un travail qui tournait quand le serveur s'est arrêté est marqué en échec :** personne ne sait où était la machine, donc rien ne reprend tout seul.
* **Fichiers durables :** les utilisateurs, les jetons, les machines et les travaux sont des fichiers JSON écrits par un fichier temporaire vidé sur le disque avant de remplacer l'ancien, puis le dossier est vidé ; le fichier remplacé est gardé une fois sous `<nom>.bak`. Un fichier abîmé reste une erreur, jamais un redémarrage silencieux à zéro, mais si la copie est bonne l'erreur la nomme et dit comment récupérer (la copier par-dessus le fichier) ; elle n'est jamais chargée toute seule.
* **Mises à jour depuis GitHub :** avec `updates_dir` le serveur propose à un administrateur la vérification des dernières versions de lui-même et d'EH3D-STUDIO et leur mise à jour (`/api/v1/updates`) ; un petit assistant lancé par systemd (`deploy/eh3d-update.py`) télécharge, vérifie le SHA-256 de chaque fichier, refuse une archive aux noms hors de son dossier, remplace le dossier installé (l'ancien est gardé en `.previous`) et redémarre le service. Il exige une signature : la machine a besoin du fichier `/etc/eh3d-update.signers` et la release doit publier la signature OpenSSH (`.sig`) de chaque fichier, qui doit se vérifier ; sans le fichier, ou sans `.sig` valide, rien n'est installé. Une release postérieure à la dernière publiée sans elle a aussi besoin de sa fiche, `eh3d-release.json` (dépôt, version, et nom, architecture et SHA-256 de chaque fichier), signée de la même manière : rien n'est installé si elle manque, si elle est signée par une autre clé ou si elle ne correspond pas au téléchargement. L'installation vérifiée par le seul hachage doit être autorisée exprès (l'interrupteur `update_allow_unsigned` de la page de sécurité de Studio, `require_signature` dans les réglages de l'assistant ou son option `--allow-unsigned`), et même alors une signature publiée doit se vérifier. Il se remplace lui-même par la copie fournie dans la release. Il a été testé avec GitHub et systemd remplacés par des doublures, jamais sur une installation réelle. Un administrateur peut aussi remettre la version laissée par la dernière mise à jour et vider l'historique des mises à jour.
* **Exploitation :** SIGTERM (`systemctl stop`) arrête d'abord les machines en marche puis le serveur, dans l'ordre ; l'unité systemd est durcie (`UMask=0077`, groupe `dialout`, pas de dossiers personnels, pas de nouveaux privilèges) ; `GET /api/v1/health` donne la version, la révision de l'interface et `ok` ou `degraded` (un disque plein ou en lecture seule, ou une panique qui a empoisonné un verrou, ce que le serveur surmonte désormais), et davantage à qui est connecté ; un minuteur nocturne sauvegarde le dossier de données (`deploy/eh3d-backup.py`) ; `deploy/Caddyfile.example` et `docs/DEPLOY.md` donnent le HTTPS avec Caddy. Ces fichiers sont testés comme fichiers, jamais sur la CM5.
* **État, assistance et sauvegarde :** un administrateur voit processeur, mémoire, disque et température de l'ordinateur, télécharge un paquet d'assistance sans noms, adresses ni secrets et, avec `backup_enabled`, fait une sauvegarde chiffrée du dossier de données et la restaure au démarrage suivant (`/api/v1/system`). Essayé seulement dans les tests.
* **Qui doit prouver davantage :** une connexion depuis un poste enregistré demande le code de la connexion en deux étapes, sauf si ce poste est autorisé à s'en passer (désactivé par défaut) ; la sauvegarde redemande le mot de passe et le code ; un fichier `.eh3d` contenant du code source n'est téléchargé que par un administrateur ; les mots de passe d'un paquet d'usine ne voyagent que par HTTPS ou depuis l'ordinateur du serveur. Créer un utilisateur, définir un mot de passe, élever un rôle, créer ou renouveler un jeton et retirer la connexion en deux étapes à une autre personne demandent aussi le mot de passe du compte (et le code, si la connexion en deux étapes est active ; personne n'est obligé de l'activer) ; un jeton de programme ne fait rien de cela sauf si `tokens_manage_accounts` est activé (désactivé par défaut). Studio et les applications mobiles doivent suivre ces règles ([docs/CLIENT_SYNC.md](docs/CLIENT_SYNC.md)). Essayé dans les tests seulement.
* **Le nœud de la tête de perçage par le serveur :** quand la configuration d'une machine nomme le nœud (`head_address`, `head_token`), le serveur relaie son état (`GET /api/v1/machines/:id/head/status`), sa caméra en MJPEG (`.../head/stream`, avec le jeton dans l'adresse pour un navigateur) et une mesure de la table (`POST .../head/measure`, opérateur), si bien qu'un programme sur un autre réseau l'atteint avec la même connexion. Testé avec un nœud de substitution, jamais avec un vrai.
* **Les versions des nœuds, en lecture seule :** avec `node_versions_enabled`, `GET /api/v1/nodes/versions` place à côté de chaque nœud d'alimentateurs, de tête et de tête de perçage la version qu'il annonce et celle attendue dans `server.cfg`, et signale les anciens et ceux qui n'en annoncent aucune. Cette route ne fait que lire. Désactivé par défaut ; essayé uniquement avec des nœuds en mémoire.
* **Mise à jour des nœuds de perçage, désactivée par défaut :** avec `node_update_enabled`, un administrateur envoie depuis le serveur à un nœud de perçage une image de firmware signée, en confirmant à chaque fois avec le mot de passe de la session (et le code de la seconde étape), machine à l'arrêt ; chaque nœud a sa propre clé, générée par le serveur et affichée une seule fois, et est joint en HTTP ou en HTTPS en ne se fiant qu'au certificat dont une personne a confirmé l'empreinte (`docs/NODE_UPDATE.md`). Essayé uniquement avec un nœud en mémoire, jamais sur un nœud réel.
* **Le contrôle qualité avec la caméra de la tête :** le serveur allume l'anneau de LED, prend une photo auprès du nœud, la juge avec l'analyseur de l'atelier (le profil de chaque machine est gardé par le serveur), fait dire à l'anneau comment cela s'est passé (vert, ou rouge clignotant) et garde le dernier contrôle pour que l'écran à côté de la machine et les téléphones l'affichent : `GET/POST .../head/light`, `GET .../head/snapshot`, `POST/GET .../head/inspect`, `GET/PUT .../head/inspect/profile` et `POST .../head/inspect/calibrate`.
* **La broche de la machine :** `GET` et `PUT /api/v1/machines/:id/spindle` disent quelle broche porte la machine (`original` ou `vfd`) et ses limites (vitesse, avance de coupe, avance de plongée, foret le plus gros) ; un travail qui en demande plus est refusé avec `spindle_limit` (l'interrupteur de sécurité `guard` vaut `reject` par défaut ; avec `warn` le travail passe, vitesse ramenée au maximum de la broche et chaque dépassement listé dans `spindle_warnings`).
* **Fabrication (désactivée par défaut) :** les branches de fabrication d'un fichier `.eh3d` du magasin (code, firmware, assembly, test, production, product), un paquet pour l'usine signé sur l'ordinateur de son propriétaire, de sorte que le serveur n'a jamais la clé, et l'importation des lots qui reviennent ; un lot d'un autre projet est toujours refusé, et les résultats sans signature vérifiée sont refusés sauf si un administrateur demande à les accepter. Essayé dans les tests seulement. Voir [docs/FABRICATION.md](docs/FABRICATION.md).
* **Un magasin de projets avec versions :** un fichier n'est jamais écrasé, chaque écriture est une nouvelle version avec son SHA-256, une écriture sur un fichier existant doit dire de quelle version elle part (`If-Match`), les octets sont vérifiés contre leur hash à chaque lecture, et les noms qui pourraient sortir du dossier ou qui appartiennent à Windows sont refusés.
* **Des machines derrière des plugins :** les machines Bungard sont le plugin `bungard` (mêmes machines, mêmes travaux, mêmes anciennes routes) et un plugin `demo` sans matériel sert aux tests, et les simulateurs `laser` (limites de puissance et d'avance, un arrêt d'urgence qui verrouille), `pnp` (alimentateurs et travaux de placement) et `pcb` (contrôles et rapports) servent aux programmes de laser, de placement de composants et de cartes ; `cnc` (un programme tenu à la course, un jog avec limites, un arrêt d'urgence qui verrouille jusqu'à ce qu'un administrateur le libère), `gerber` et `cam` (contrôles Gerber, G-code de perçage, de contours et d'isolation) et `printer3d` (limites de température par modèle, chauffages surveillés, pilotes pour Moonraker et OctoPrint) font de même pour les programmes de CNC, d'outils de cartes et d'impression 3D ; une file générique garde l'historique de chaque travail et un flux d'événements (`GET /api/v1/events/stream`) permet à un client de se reconnecter avec `Last-Event-ID` sans rien perdre. Tous ces plugins sont **simulateur seulement** : leurs capacités disent `evidence: simulator` et le détail de chacune de leurs machines dit `simulator_only`, et rien n'a tourné sur un vrai laser, une vraie fraiseuse, une machine de placement, un poste de cartes ou une imprimante via le serveur. Le serveur peut s'annoncer sur le réseau local (`_eh3d._tcp`, désactivé par défaut), sert son propre contrat à `GET /api/v1/openapi.json` et, derrière un interrupteur désactivé par défaut et une clé par machine, répond à des routes en lecture seule pour les clients de Moonraker et d'OctoPrint. Également simulés : `vision` (les résultats des programmes de caméra comme artefacts `vision-<kind>.json`) et `cad` (vérifications et rapports du fichier de projet de PHOENIX-CAD), une imprimante Marlin sur une ligne série simulée et, à titre d'expérience, une imprimante Bambu Lab en mode LAN qui n'accepte jamais un certificat autre que celui qui est épinglé ; une route de ferme répartit une impression entre les imprimantes libres et laisse chaque copie attendre une personne ; derrière deux autres interrupteurs, éteints par défaut, les routes de compatibilité peuvent aussi écrire (envoi dans la file, pause, annulation) et le serveur peut trancher un maillage en G-code dans les limites d'un profil d'imprimante. La route de découpage peut aussi donner le programme sous forme de fichier G-code binaire (`.bgcode`) et en relire un, et elle lit les fichiers 3MF dont le modèle est compressé en deflate ; derrière l'interrupteur `bambu_lan_enabled`, éteint par défaut, le serveur peut joindre une vraie imprimante Bambu Lab en TLS avec son certificat épinglé par empreinte, une expérience qui n'a tourné que contre une imprimante en mémoire. Pour la lecture d'une imprimante sans empreinte fixée, l'interrupteur `bambu_remember_certificate` (éteint par défaut) conserve le certificat montré la première fois et n'accepte ensuite que celui-ci, jusqu'à ce qu'un administrateur le fasse oublier. Avec l'interrupteur `bambu_allow_files_read` (éteint par défaut), un opérateur peut aussi lister les fichiers `.3mf` du stockage d'une telle imprimante et les télécharger, en lecture seule : le serveur ne peut ni envoyer, ni supprimer, ni renommer, ni imprimer, et cela n'a été essayé que contre une imprimante faite par les tests. Les nœuds d'alimentateurs et de tête d'une machine pick and place (EH3D-NODE-PNP-FEEDER et EH3D-NODE-PNP-HEAD) peuvent être enregistrés (`/api/v1/pnp/nodes`, désactivé par défaut avec `pnp_nodes_enabled`) : le serveur les interroge avec leur jeton, montre leur état dans l'API et dans la flotte, et considère le silence, un jeton refusé ou un nœud qui se dit en état sûr comme non prêt, si bien qu'aucun travail de cette machine ne démarre entre-temps (simulateur seulement : les tests interrogent des nœuds en mémoire). Avec `pnp_head_outputs_enabled`, désactivé par défaut, une personne peut aussi utiliser le doseur de pâte et les actionneurs génériques d'un nœud de tête et demander son autotest : allumer quoi que ce soit exige le rôle d'opérateur, jamais le jeton d'un programme ni un téléphone, le mot de passe saisi à nouveau depuis Studio, un nœud prêt et aucun travail en cours sur sa machine ; éteindre et arrêter restent ouverts, et l'arrêt de toutes les machines coupe ces sorties (essayé seulement avec une tête en mémoire, jamais avec une vraie). Un travail de laser, de pick and place ou de CNC a un hachage qu'une personne peut autoriser (`/api/v1/work/jobs/{id}/authorize`), et avec `work_require_authorization` activé il ne démarre qu'avec cette autorisation. Les ordres à une imprimante sous Klipper ou OctoPrint peuvent être coupés (`printer3d_lan_enabled`, activé par défaut) : elle est alors lue, et seuls partent la pause, l'annulation, la coupure des chauffages et l'arrêt d'urgence.
* **Imprimantes surveillées, en lecture seule :** une liste d'imprimantes 3D (Bambu Lab en mode LAN sur TLS avec certificat épinglé, Klipper via Moonraker, ou simulées) dont le serveur lit l'état et le montre sur `/api/v1/printers` : températures, progression, temps restant, couches, alertes et présence d'une caméra. Il n'envoie jamais à une imprimante un ordre, du G-code ni un fichier, et aucune route ne le pourrait. Désactivé jusqu'à `printers_enabled` ; le code d'accès ou la clé d'une imprimante est gardé à part et montré comme `***`. Essayé uniquement avec des imprimantes en mémoire : rien n'a tourné contre une imprimante réelle. Chaque imprimante a aussi son état et ses alertes en mots simples dans les huit langues (`GET /api/v1/printers/{id}/access`, avec un son, un texte pour la voix et une indication de grand texte à l'usage des clients) et un historique de la façon dont ses impressions ont commencé et fini (`GET /api/v1/printers/{id}/history`) ; les traductions n'ont pas été relues par un locuteur natif.
* **Une connexion pour toute application :** la connexion dit pour quelle application elle est, chaque personne voit et ferme ses sessions ouvertes et un administrateur celles de n'importe qui, mots de passe et blocage suivent les réglages, et l'audit garde les connexions, les refus et les fermetures, jamais un secret ; `GET /api/v1/auth/policy` montre au Studio les interrupteurs de sécurité.
* **Déplacer à la main depuis Studio :** un jog ou un tir d'essai depuis Studio exigent de retaper le mot de passe (vérifié par le serveur, expiré après `motion_unlock_s` sans usage, 5 minutes par défaut) et un bouton maintenu, comme depuis un téléphone ; le relâcher, ou perdre la page ou le réseau, arrête la machine. Essayé sur les simulateurs seulement. Les deux sont **désactivés par défaut** : un administrateur active d'abord `hand_motion_enabled`.
* **État par MQTT, désactivé par défaut :** avec `mqtt_publish_enabled`, le serveur publie son état, le nombre de travaux et l'état et l'avancement de chaque machine sur votre broker MQTT. Il ne fait que publier : aucun ordre accepté, aucun nom ni secret envoyé. Essayé seulement contre un broker en mémoire ([docs/MQTT.md](docs/MQTT.md)).
* **Programmes envoyés depuis le téléphone vers CNC et laser, désactivé d'origine :** une liste courte de ce que le fichier peut contenir, puis les limites de la machine ; le travail reste toujours retenu et ne se lance que depuis Studio ou un pupitre, jamais depuis le téléphone. Simulateur seulement.

## 🔒 Sécurité et protection

| Menace | Défense |
|---|---|
| N'importe qui sur le réseau envoyant des requêtes | toute requête sauf le contrôle de santé, la première mise en service et la connexion exige un jeton (`Authorization: Bearer`, ou `?ticket=` pour le websocket) ; trois rôles : le lecteur lit, l'opérateur exécute des travaux, l'administrateur gère utilisateurs, jetons et machines |
| Deviner un mot de passe | cinq mauvais mots de passe bloquent le nom, 30 s puis 60 s, 120 s et ainsi de suite tant qu'ils continuent (`429 throttled`) ; la réponse ne dit pas quelle partie était fausse, et un nom inconnu coûte autant qu'un nom connu |
| Une copie du dossier de données | les mots de passe sont des hachages Argon2id ; les jetons de session et de programme sont aléatoires et seul leur SHA-256 est gardé, donc une copie du dossier ne connecte personne ; le jeton d'un nœud n'est jamais montré par l'API |
| Prendre la main sur un serveur neuf | le premier administrateur est créé avec un code de mise en service que seule la console imprime |
| Verrouiller tout le monde dehors | le dernier administrateur ne peut être ni supprimé, ni désactivé, ni rétrogradé (`409 last_admin`) |
| Un travail qui démarre tout seul ou un second travail sur une machine | un travail est créé prêt ; seul un opérateur le démarre, et une machine exécute un travail à la fois |
| Un plan qui heurterait la table ou utiliserait un outil manquant | la planification refuse avec un code les trous et parcours hors de la table et les outils manquants ou hors plage |
| Le serveur meurt pendant que la machine bouge | le nœud s'arrête de lui-même quand son lien se tait ; le travail est marqué en échec et ne reprend jamais tout seul ; le service arrête ses travaux sur SIGINT |
| Une requête énorme | le corps est limité (`max_body_mb`, 8 Mo par défaut) |
| Ne pas savoir qui a fait quoi | une ligne d'audit pour chaque connexion (aussi les échecs), travail, arrêt et modification, sur la console et dans `audit.jsonl` ; un travail dit qui l'a démarré et qui l'a arrêté ; aucun secret n'est écrit |
| Un client qui écrit sa propre adresse dans l'en-tête du proxy | `X-Forwarded-For` n'est cru qu'avec `trust_forwarded_for` activé et seulement sur une connexion venant de 127.0.0.1 ; désactivé par défaut |
| Un jeton de programme oublié sur un portable prêté | les jetons peuvent expirer (`days`, `token_default_days`) et la liste montre quand chacun a été utilisé pour la dernière fois |
| Un fil du serveur panique | avec `exit_on_panic` (activé) les travaux en cours sont arrêtés et le serveur quitte pour que systemd le relance |
| Un fichier de données endommagé | une erreur, jamais un démarrage silencieux à zéro |
| Un service avec trop de droits | l'unité systemd tourne sous son propre utilisateur avec `NoNewPrivileges`, `ProtectSystem=strict`, `PrivateTmp` et seulement trois dossiers inscriptibles (données, mises à jour et réglages) |
| Un travail qui demande à la broche plus qu'elle ne donne | avec une broche choisie pour la machine, la planification refuse (`422 spindle_limit`) vitesses ou avances au-delà de ses limites, à la création comme au démarrage ; l'interrupteur vaut `reject` sauf si un administrateur met `warn` |

**Ce qui n'est pas défendu :** le serveur ne termine pas le TLS, donc jetons et mots de passe traversent le réseau en clair sauf si l'on met du HTTPS devant ; le jeton du websocket est dans l'adresse ; il n'a pas eu de revue indépendante. Signale une vulnérabilité en privé (voir [SECURITY.md](SECURITY.md)).

## 🔌 Interfaces

| Interface | Ce que c'est | Où |
|---|---|---|
| REST | `/api/v1/` : `health`, `setup`, `login`, `logout`, `session`, `account`, `users`, `tokens`, `updates`, `machines` (avec `preview` et `jobs`), `jobs` (avec `start`, `confirm`, `cancel`) ; JSON en entrée et en sortie, erreurs sous la forme `{"error","detail"}` | [docs/API.md](docs/API.md), `src/api.rs` |
| Websocket | `GET /api/v1/events?ticket=...` : un `hello` avec les résumés des travaux, puis `job` et `job_removed` à chaque changement | [docs/API.md](docs/API.md) |
| Vers la machine | la `connection` d'une machine est `node` (un EH3D-NODE-BUNGARD à une adresse avec son jeton) ou `demo` (le simulateur) | [docs/API.md](docs/API.md), `src/machines.rs` |
| Ligne de commande | `eh3d-server [--config FICHIER] [--check]` ; `--help` la liste ; `--check` vérifie les réglages et le dossier de données sans démarrer (code de sortie 1 si une vérification échoue, 2 pour une ligne de commande incorrecte) | `src/main.rs` |
| Service | un binaire, port 18200 par défaut, une unité systemd | [docs/DEPLOY.md](docs/DEPLOY.md), `deploy/eh3d-server.service` |
| Services communs | `/api/v1/apps/{app}/projects`, `catalogs`, `plugins`, `work`, `notifications`, `auth` ; `GET /api/v1/events/stream` envoie des événements serveur | [docs/SERVICES.md](docs/SERVICES.md), [docs/openapi.yaml](docs/openapi.yaml) |

## ⚙️ Configuration

`server.cfg` (ou le fichier donné avec `--config`) contient 154 clés facultatives ; une clé inconnue ou une valeur hors plage est une erreur au démarrage. `server.cfg.example` les explique.

| Clé | Défaut | Plage | Ce qu'elle fait |
|---|---|---|---|
| `listen` | `127.0.0.1:18200` | une adresse et un port | où le serveur écoute ; cet ordinateur seulement par défaut (18200 est son propre port) |
| `network_open` | `false` | true ou false | écouter sur toutes les adresses de l'ordinateur quand `listen` est cet ordinateur seulement ; un interrupteur de la page de sécurité, lu au démarrage du serveur |
| `update_allow_unsigned` | `false` | true ou false | laisser l'assistant de mise à jour installer une release sans signature quand son hachage est bon ; un interrupteur de la page de sécurité (éteint : une signature est exigée) |
| `data_dir` | `data` | un dossier | où sont gardés utilisateurs, jetons, machines et travaux ; à sauvegarder |
| `session_hours` | 12 | de 1 à 720 | durée d'une connexion |
| `max_body_mb` | 8 | de 1 à 256 | la plus grande requête, en mégaoctets |
| `keep_jobs` | 200 | de 10 à 100 000 | combien de travaux terminés la liste garde |
| `exit_on_panic` | `true` | true ou false | quand un fil panique : arrête les machines et quitte pour que le service redémarre (false : écrit seulement la panique) |
| `backup_enabled` | `false` | true ou false | si un administrateur peut faire et restaurer des sauvegardes chiffrées du dossier de données |
| `tokens_manage_accounts` | `false` | true ou false | si un jeton de programme aux droits d'administrateur peut créer des utilisateurs et des jetons, définir des mots de passe et élever des rôles |
| `trust_forwarded_for` | `false` | true ou false | prend l'adresse du client dans `X-Forwarded-For`, seulement sur une connexion venant de 127.0.0.1 (le proxy local) |
| `persist_sessions` | `false` | true ou false | garde les connexions sur le disque (seulement le hachage de chaque jeton) pour qu'un redémarrage ne déconnecte personne |
| `token_default_days` | 0 | de 0 à 3650 | jours de validité d'un jeton de programme quand aucun n'est indiqué (0 : n'expire pas) |
| `events_ping_s` | 30 | de 1 à 3600 | secondes entre les pings du websocket des événements |
| `events_idle_s` | 90 | de 2 à 86400 | secondes sans signe de vie (un pong compte) avant la fermeture de ce websocket |
| `audit_file` | `true` | true ou false | écrit l'audit (qui a fait quoi) dans `audit.jsonl` en plus de la console |
| `job_log` | `true` | true ou false | écrit une ligne au début et une à la fin de chaque travail dans `eh3d-jobs.log` |
| `log_max_kb` | 1024 | de 16 à 1048576 | kilo-octets à partir desquels l'audit et le journal des travaux sont mis de côté (une copie plus ancienne est gardée) |

Les limites et les interrupteurs des services communs (le magasin, les catalogues, la file, le flux d'événements, les connexions, les mots de passe) sont des clés du même fichier, chacune expliquée dans `server.cfg.example` ; `GET /api/v1/auth/policy` montre à un administrateur les interrupteurs de sécurité.

Noms des utilisateurs et des jetons : lettres, chiffres, `.`, `_` et `-`, jusqu'à 32 caractères ; mots de passe : de 8 à 128 caractères. Les valeurs réglées sur chaque machine ne sont pas ici : elles vivent dans la fiche de la machine, au format du fichier de machine des programmes.

## 🚀 Démarrage rapide

Il faut une chaîne d'outils Rust stable, et EH3D-DRILLPRO et EH3D-ROUTEPRO à côté de ce dossier (le serveur utilise leurs bibliothèques).

```bash
cargo build --release
cargo test
cargo clippy --all-targets -- -D warnings
cargo fmt --all --check
python -I tools/ci_validate.py
```

Lance-le avec `run.bat` (Windows) ou `./run.sh` (Linux) ; il compile d'abord si besoin. Tant qu'il n'a pas d'utilisateur, la console affiche un code de mise en service : crée l'administrateur avec `POST /api/v1/setup`, connecte-toi, ajoute la machine avec l'adresse et le jeton de son nœud, et crée un jeton pour chaque programme. `server.cfg.example` liste les réglages ; `docs/DEPLOY.md` l'installe comme service sur la CM5.

## 🧪 Tests

La suite compte 1907 tests (`cargo test`, exécutés sous Windows et Linux dans la CI avec COMMON, DRILLPRO et ROUTEPRO récupérés à côté du serveur) : 949 dans les modules (réglages et leurs plages, utilisateurs, rôles, jetons, le ralentissement sur mauvais mot de passe, les fichiers et le registre des travaux, la planification), 55 sur l'interface de bout en bout par le vrai routeur (`tests/api.rs`), 2 qui tiennent les exemples de réponses lus par les clients (`tests/examples.rs`) et 7 avec les vrais programmes envoyant leurs travaux à un vrai serveur sur un vrai port, la machine étant sur le simulateur (`tests/programs.rs`). Les autres fichiers de `tests/` en ajoutent 892 (les quatre services communs avec leurs documents, artefacts, tâches de calcul, partage, événements, catalogue des erreurs, routes du document de l'API, un arrêt par signal et une panique). La CI exécute aussi `cargo fmt --all --check`, `cargo clippy` avec les avertissements en erreurs et `python -I tools/ci_validate.py`. Rien de tout cela n'a été testé contre un vrai nœud ou une vraie machine. L'assistant qui fait les mises à jour a 74 tests de plus qui lui sont propres (`python -I tests/test_update_helper.py`, avec GitHub et systemd remplacés par des doublures). Deux autres fichiers de tests vérifient qu'une panique qui empoisonne un verrou n'arrête pas le serveur (`tests/poison.rs`) et que le vrai binaire s'arrête sur SIGTERM (`tests/sigterm.rs`, sous Linux) ; la sauvegarde et les fichiers du déploiement ont 14 et 24 tests propres (`tests/test_backup.py`, `tests/test_deploy_files.py`). Deux autres fichiers de tests vérifient le websocket des événements sur une vraie socket (`tests/events.rs`, 3 tests) et le catalogue des codes d'erreur contre le code du serveur (`tests/errors.rs`, 3 tests). Le contrat des routes est vérifié contre le routeur par `tests/openapi.rs` (6 tests) et par `python -I tools/check_openapi.py`, que la CI exécute aussi.

## 🏗️ Compilation et publication

La version se trouve dans `Cargo.toml` et dans `eh3d.project.json`, et chaque version a son entrée dans [CHANGELOG.md](CHANGELOG.md). `build.sh` / `build.bat` compilent le binaire de release (`target/release/eh3d-server`) avec un panneau en direct, et `test.sh` / `test.bat` n'exécutent que les tests ; aucun ne change la version. Aucune version n'a encore été publiée. Sur une CM5 (Linux aarch64), on le compile sur la machine elle-même ; `docs/DEPLOY.md` l'installe comme service.

## 📂 Structure du dépôt

<p align="center">
  <img src="images/repository-structure.svg" alt="Structure du dépôt EH3D-SERVER" width="100%">
</p>

<details>
<summary>Version texte de l'arborescence</summary>

```text
EH3D-SERVER/
├── src/
│   ├── api.rs                                                                                           les routes REST et le websocket
│   ├── auth.rs                                                                                          utilisateurs, rôles, jetons et ralentissement sur mauvais mot de passe
│   ├── plan.rs                                                                                          de la requête aux éléments que la machine exécute
│   ├── jobs.rs state.rs                                                                                 les travaux et ce dont le serveur est fait pendant qu'il tourne
│   ├── audit.rs errors.rs panic.rs                                                                      audit, journal, codes d'erreur, sortie sur panique
│   ├── machines.rs store.rs                                                                             les machines, et les fichiers écrits via un fichier temporaire
│   ├── config.rs lib.rs main.rs                                                                         le fichier de réglages, la racine de la bibliothèque et le programme
│   ├── settings.rs                                                                                      le contrat des clés de réglages
│   ├── updates.rs  head.rs                                                                              les mises à jour des services
│   ├── inspect.rs                                                                                       le contrôle qualité avec la caméra de la tête
│   ├── gcode.rs gcode_run.rs                                                                            G-code libre : nettoyage, lecture et exécution sur le simulateur ou sur GRBL
│   ├── spindle.rs                                                                                       la broche d'une machine, ses limites et l'interrupteur de sécurité
│   ├── pstore.rs api_pstore.rs                                                                          le magasin de projets : versions, verrous, conteneur
│   ├── api_fabrication.rs                                                                               fabrication : branches, paquet d'usine, lots
│   ├── catalogs.rs api_catalogs.rs                                                                      les catalogues partagés : matériaux, outils, bibliothèques
│   ├── plugins.rs work.rs feed.rs api_work.rs                                                           plugins de machine, file de travaux, événements, notifications
│   ├── laser.rs pnp.rs pcb.rs plugin_*.rs                                                               les machines simulées de laser, de placement et de carte
│   ├── printers.rs api_printers.rs printer_readers.rs printer_status.rs                                 les imprimantes 3D surveillées, en lecture seule
│   ├── printer_access.rs printer_history.rs                                                             les imprimantes en mots simples et l'historique de leurs impressions
│   ├── bambu_state.rs bambu_source.rs bambu_net.rs bambu_command.rs bambu_files.rs                      l'état d'une Bambu, en lecture seule
│   ├── pnp_nodes.rs api_pnp_nodes.rs                                                                    les nœuds des machines pick and place
│   ├── pnp_head.rs api_pnp_head.rs                                                                      doseur, actionneurs et autotest d'une tête, désactivé par défaut
│   ├── node_versions.rs                                                                                 les versions du firmware des nœuds, en lecture seule
│   ├── node_update.rs api_node_update.rs                                                                la mise à jour du firmware des nœuds de perçage
│   ├── cnc.rs gerber.rs cam.rs                                                                          la machine CNC simulée et les workers Gerber et FAO
│   ├── mdns.rs compat.rs                                                                                annonce mDNS et clés de compatibilité
│   ├── printer3d.rs printer_drivers.rs simjobs.rs simclock.rs secrets.rs                                les imprimantes 3D, leurs pilotes et ce que les simulations partagent
│   ├── marlin.rs bambu.rs bambu_mqtt.rs tls_pin.rs printer_lan.rs slicer.rs api_slice.rs multipart.rs   les imprimantes Marlin et Bambu Lab (simulées) et le petit trancheur
│   ├── bgcode.rs inflate.rs heatshrink.rs                                                               fichiers G-code binaires (.bgcode) et la compression qu'ils utilisent
│   ├── apps.rs api_auth.rs                                                                              les applications et la connexion unique pour toutes
│   └── backup.rs health.rs api_system.rs                                                                l'état du système, le paquet d'assistance et la sauvegarde chiffrée
├── tests/                                                                                               l'interface de bout en bout sur le simulateur et les vrais programmes contre un vrai serveur
├── docs/                                                                                                l'API, son contrat OpenAPI, le guide pour exécuter le serveur et les données des deux images
├── deploy/                                                                                              les unités systemd et les assistants du service
├── server.cfg.example                                                                                   le fichier de réglages avec chaque clé expliquée
├── tools/                                                                                               contrôles CI et README, OpenAPI, le panneau des scripts et outils d'images
├── images/                                                                                              bannière et images d'Architecture et de Structure du dépôt
├── .github/                                                                                             workflows de CI et de publication, modèles d'issues et de pull requests
├── build.sh build.bat                                                                                   compile le binaire de release avec un panneau en direct
├── run.sh run.bat                                                                                       démarre le serveur (compile d'abord si besoin)
├── eh3d.project.json                                                                                    manifeste : version, rôle, maturité et commande de compilation
├── Cargo.toml Cargo.lock                                                                                le paquet Rust, ses dépendances et les bibliothèques des deux programmes
├── rust-toolchain.toml                                                                                  la toolchain Rust épinglée
├── CHANGELOG.md                                                                                         ce qui a changé dans chaque version
├── SECURITY.md SUPPORT.md                                                                               signaler une vulnérabilité et poser des questions
└── CONTRIBUTING.md CODE_OF_CONDUCT.md LICENSE                                                           contribuer, code de conduite et licence
```

</details>

## 🗺️ Feuille de route et limites connues

**Limites connues aujourd'hui**

* Rien n'a tourné sur une vraie machine par le serveur : les travaux n'ont tourné que contre le simulateur et le lien avec EH3D-NODE-BUNGARD n'a pas été atteint pour de vrai.
* Le serveur ne termine pas le TLS ; mets du HTTPS devant avant que quoi que ce soit de l'extérieur l'atteigne. Il n'a pas eu de revue indépendante.
* Parmi les clients en plus des programmes, EH3D-STUDIO et l'application Android existent ; l'application iOS et les panneaux tactiles sont en développement. Aucun n'a été essayé avec une vraie machine.
* Il a besoin des dossiers d'EH3D-DRILLPRO et d'EH3D-ROUTEPRO à côté de lui, car il utilise leurs bibliothèques.
* Un travail qui tournait quand le serveur s'est arrêté est marqué en échec et ne reprend pas.
* Aucune application n'utilise encore les services communs (magasin de projets, catalogues, file générique, connexion unique) : ils sont décrits et testés sur un ordinateur, pas essayés avec un vrai client ni une vraie machine.

**Ensuite**

* Exécuter un travail entier sur une vraie machine par le serveur et le nœud.
* HTTPS dans le serveur lui-même.
* Utiliser les voyants du nœud et son tampon pour finir un travail retenu quand le serveur disparaît.
* Construire le premier client en plus des programmes.

## 🌍 Langues

Le README et les textes existent en anglais, espagnol, français, italien, allemand, chinois, japonais et portugais européen.

## 🔗 Projets liés

* [EH3D-DRILLPRO](https://github.com/JuanenRac/EH3D-DRILLPRO) : le programme de perçage ; sa bibliothèque planifie et exécute les travaux de perçage
* [EH3D-ROUTEPRO](https://github.com/JuanenRac/EH3D-ROUTEPRO) : le programme de défonçage ; sa bibliothèque planifie les travaux de défonçage
* [EH3D-NODE-BUNGARD](https://github.com/JuanenRac/EH3D-NODE-BUNGARD) : le nœud dans le boîtier de la machine avec lequel le serveur parle
* [EH3D-COMMON](https://github.com/JuanenRac/EH3D-COMMON) : les parties communes de la famille

## 📚 Documentation

* [L'API](docs/API.md) : chaque requête, le travail et la vue que dessine un client, les états et le websocket.
* [Les routes](docs/openapi.yaml) : le contrat OpenAPI de chaque route (rôle, portée, schémas, exemples et codes d'erreur), avec son tableau dans [docs/ROUTES.md](docs/ROUTES.md).
* [Le contrat des réglages](docs/CLIENT_SYNC.md) : chaque clé de `server.cfg` avec sa plage, sa valeur par défaut, la façon de la changer et ses textes en huit langues (`docs/settings-contract.json`, servi par `GET /api/v1/settings/contract`), et comment Studio et les applis restent à jour. `GET /api/v1/settings/values` en est la vue légère en lecture seule pour tout compte (quelques Ko, avec un `ETag`, sans secret, texte ni chemin), pour les écrans des machines.
* [Les services communs](docs/SERVICES.md) : le magasin de projets, les catalogues partagés, les plugins de machine avec la file et les événements, et la connexion unique, chacun avec sa page ([PROJECT_STORE.md](docs/PROJECT_STORE.md), [CATALOGS.md](docs/CATALOGS.md), [MACHINE_PLUGINS.md](docs/MACHINE_PLUGINS.md), [AUTH.md](docs/AUTH.md)).
* [L'exécution de conception, l'audit et les interrupteurs de sécurité](docs/DESIGN_RUN.md) : lancer le programme de conception installé sur une carte d'un projet, avec le rapport gardé comme fichier du projet, et ce que l'administrateur lit et change pendant que le serveur tourne ([AUTH.md](docs/AUTH.md)).
* [Exécuter le serveur](docs/DEPLOY.md) : la compilation, le premier démarrage, le service sur la CM5 et la sécurité du déploiement.
* [Journal des modifications](CHANGELOG.md)

## 🤝 Contribuer et communauté

* Avant une pull request, exécute `cargo fmt --all --check`, `cargo clippy --all-targets -- -D warnings`, `cargo test` et `python -I tools/ci_validate.py` : tout doit réussir. Voir [CONTRIBUTING.md](CONTRIBUTING.md) et le [code de conduite](CODE_OF_CONDUCT.md).
* Le README existe en huit langues : une modification du texte se fait dans les huit fichiers, et les deux images sont dessinées à partir de `docs/architecture.json` et `docs/structure.json` par `tools/make_architecture.py` et `tools/make_structure.py`.
* Un changement de route de l'API exige son entrée dans `docs/API.md`, un test par le vrai routeur et, pour une requête qui modifie quelque chose, le rôle qui peut la faire. Elle a aussi besoin de son opération dans le document OpenAPI : lancer `python tools/make_openapi.py`, qui écrit `docs/openapi.yaml`, `docs/openapi.json` et `docs/ROUTES.md`.
* Signalez une vulnérabilité en privé : [SECURITY.md](SECURITY.md). Questions, idées et rapports : electrohobby3d@gmail.com ([SUPPORT.md](SUPPORT.md)).

## 👤 AUTEUR

**JuanenRac (Electro Hobby 3D)** · electrohobby3d@gmail.com

## 📜 LICENCE

Logiciel : GPL-3.0-or-later. Voir [LICENSE](LICENSE). Les conceptions matérielles de la suite utilisent la CERN OHL-S.
