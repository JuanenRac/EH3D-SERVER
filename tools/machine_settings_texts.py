# =============================================================================
# EH3D-SERVER - tools/machine_settings_texts.py
# Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
# GPL-3.0-or-later - see LICENSE
# =============================================================================
"""The settings of the machines of each plugin (the section `machine_settings` of the settings contract): what each one is and what a person reads about it.

The keys of each plugin are checked against its `SETTINGS_HELP` by `tools/gen_settings_contract.py`, and the ranges and defaults against the server by
`tests/machine_settings_contract.rs`. Texts are in the order of the languages of the contract: en, es, de, fr, it, ja, zh, pt (of Portugal)."""


def number(low, high, default=None, unit=None, stricter=None):
    return {"type": "number", "min": low, "max": high, "default": default, "unit": unit, "stricter": stricter}


def whole(low, high, default=None, unit=None, stricter=None):
    return {"type": "integer", "min": low, "max": high, "default": default, "unit": unit, "stricter": stricter}


def flag(default, stricter=None):
    return {"type": "boolean", "default": default, "unit": None, "stricter": stricter}


def word(values, default, stricter=None):
    return {"type": "enum", "values": values, "default": default, "unit": None, "stricter": stricter}


def text(default=""):
    return {"type": "string", "default": default, "unit": None, "stricter": None}


def obj(default=None):
    return {"type": "object", "default": default, "unit": None, "stricter": None}


SIM_RATE = number(0, 100000, 1)
ITEM_MS = number(0, 3600000, 0, "ms")
# a lower value is stricter for a ceiling, a higher one for a floor; true or false for a switch
LOWER, HIGHER = "lower", "higher"

PLUGINS = {
    "bambu": ("plugin_bambu.rs", {
        "enabled": flag(False, False),
        "source": word(["simulated", "capture", "network"], "simulated"),
        "capture": text(None),
        "seed": whole(0, 4294967295, 0),
        "steps": whole(1, 1000, 20),
        "min_interval_s": whole(1, 3600, 1, "s", HIGHER),
        "max_message_kb": whole(1, 1024, 1024, "KB", LOWER),
        "write": flag(False, False),
        "nozzle_max_c": whole(1, 300, 300, "°C", LOWER),
        "bed_max_c": whole(1, 100, 100, "°C", LOWER),
        "heat_max_s": whole(1, 3600, 3600, "s", LOWER),
    }),
    "cad": ("plugin_cad.rs", {
        "max_items": whole(1, 100000, 5000, None, LOWER),
        "sim_rate": SIM_RATE,
    }),
    "cam": ("cam.rs", {
        "max_depth_mm": number(0.01, 20, 3, "mm", LOWER),
        "max_feed_mm_min": number(1, 30000, 3000, "mm/min", LOWER),
        "max_spindle_rpm": number(0, 65535, 30000, "rpm", LOWER),
        "max_safe_z_mm": number(0.1, 100, 50, "mm", LOWER),
        "travel_x_mm": number(0, 5000, None, "mm", LOWER),
        "travel_y_mm": number(0, 5000, None, "mm", LOWER),
        "max_gcode_lines": whole(100, 1000000, 200000, None, LOWER),
        "max_grid_cells": whole(10000, 20000000, 4000000, None, LOWER),
        "max_input_mib": number(1, 64, 64, "MiB", LOWER),
        "item_ms": ITEM_MS,
    }),
    "cnc": ("cnc.rs", {
        "connection": obj({"kind": "demo"}),
        "travel_x_mm": number(0, 5000, None, "mm", LOWER),
        "travel_y_mm": number(0, 5000, None, "mm", LOWER),
        "travel_z_mm": number(0, 5000, None, "mm", LOWER),
        "reject_out_of_travel": flag(True, True),
        "jog_max_mm": number(0.01, 500, 50, "mm", LOWER),
        "jog_max_feed": number(1, 30000, 1000, "mm/min", LOWER),
        "spindle_max_rpm": number(0, 65535, 12000, "rpm", LOWER),
        "feed_max_mm_min": number(1, 30000, 30000, "mm/min", LOWER),
        "rapid_mm_min": number(1, 100000, 3000, "mm/min"),
        "latch_on_stop": flag(True, True),
        "step_ms": number(0, 3600000, 20, "ms"),
        "work_offsets": obj({}),
        "reference_g28": obj(),
        "reference_g30": obj(),
        "tool_table": obj({}),
    }),
    "demo": ("plugins.rs", {
        "step_ms": whole(0, 3600000, 20, "ms"),
    }),
    "gerber": ("gerber.rs", {
        "min_track_mm": number(0.01, 5, 0.15, "mm", HIGHER),
        "min_clearance_mm": number(0.01, 5, 0.15, "mm", HIGHER),
        "min_hole_mm": number(0.1, 10, 0.3, "mm", HIGHER),
        "min_annular_ring_mm": number(0.01, 2, 0.15, "mm", HIGHER),
        "edge_distance_mm": number(0, 10, 0.3, "mm", HIGHER),
        "max_findings": whole(1, 10000, 500),
        "max_input_mib": number(1, 64, 64, "MiB", LOWER),
        "item_ms": ITEM_MS,
    }),
    "laser": ("laser.rs", {
        "bed_x_mm": number(10, 5000, 400, "mm", LOWER),
        "bed_y_mm": number(10, 5000, 400, "mm", LOWER),
        "max_s": number(1, 65535, 1000),
        "power_limit_pct": number(1, 100, 40, "%", LOWER),
        "over_limit": word(["reject", "clamp"], "reject", "reject"),
        "max_feed_mm_min": number(1, 100000, 6000, "mm/min", LOWER),
        "rapid_mm_min": number(1, 100000, 12000, "mm/min"),
        "latch_on_stop": flag(True, True),
        "test_fire_max_s": number(0.01, 10, 1, "s", LOWER),
        "test_fire_max_pct": number(0, 10, 1, "%", LOWER),
        "require_enclosure_closed": flag(True, True),
        "interlock_source": word(["live", "simulator"], "live", "live"),
        "interlock_max_age_s": number(0.2, 60, 2, "s", LOWER),
        "enclosure_closed": flag(True),
        "require_air_assist": flag(True, True),
        "air_assist_on": flag(True),
        "focus_check": flag(True, True),
        "focused": flag(True),
        "latch_on_door_open": flag(True, True),
        "pin_enclosure_closed": text(),
        "pin_air_assist_on": text(),
        "pin_focused": text(),
        "grbl_link": word(["off", "tcp"], "off"),
        "grbl_address": text(),
        "grbl_poll_ms": number(100, 5000, 250, "ms"),
        "grbl_timeout_ms": number(100, 10000, 1000, "ms"),
        "grbl_rx_buffer_bytes": number(32, 4096, 128, "B"),
        "m3_run_up_mm": number(0.1, 50, 2, "mm"),
        "sim_rate": SIM_RATE,
    }),
    "pcb": ("pcb.rs", {
        "min_track_mm": number(0.01, 5, 0.15, "mm", HIGHER),
        "min_gap_mm": number(0.01, 5, 0.15, "mm", HIGHER),
        "min_drill_mm": number(0.05, 10, 0.3, "mm", HIGHER),
        "max_drill_mm": number(0.1, 50, 6.5, "mm", LOWER),
        "min_edge_mm": number(0, 10, 0.3, "mm", HIGHER),
        "drill_hit_s": number(0, 60, 0.5, "s"),
        "max_items": whole(1, 200000, 50000, None, LOWER),
        "fail_on_violation": flag(False, True),
        "item_ms": number(0, 1000, 2, "ms"),
        "sim_rate": SIM_RATE,
    }),
    "pnp": ("pnp.rs", {
        "feeders": whole(1, 200, 40),
        "bed_x_mm": number(10, 5000, 300, "mm", LOWER),
        "bed_y_mm": number(10, 5000, 300, "mm", LOWER),
        "feeder_x0_mm": number(-5000, 5000, 10, "mm"),
        "feeder_pitch_mm": number(1, 100, 8, "mm"),
        "feeder_y_mm": number(-5000, 5000, -20, "mm"),
        "travel_mm_s": number(1, 5000, 300, "mm/s", LOWER),
        "pick_ms": number(0, 10000, 250, "ms"),
        "place_ms": number(0, 10000, 300, "ms"),
        "max_placements": whole(1, 200000, 20000, None, LOWER),
        "require_stock": flag(True, True),
        "sim_fail_pick_every": whole(0, 1000000, 0),
        "sim_rate": SIM_RATE,
    }),
    "printer3d": ("printer3d.rs", {
        "model": word(["generic", "bambu_a1", "bambu_a1_mini", "bambu_p1s"], "generic"),
        "connection": {**obj({"kind": "demo"}), "secret": True},
        "hotend_max_c": number(0, 450, None, "°C", LOWER),
        "bed_max_c": number(0, 150, None, "°C", LOWER),
        "chamber_max_c": number(0, 100, None, "°C", LOWER),
        "heat_timeout_s": number(30, 3600, 900, "s", LOWER),
        "temp_deviation_c": number(1, 50, 15, "°C", LOWER),
        "deviation_s": number(1, 120, 10, "s", LOWER),
        "min_temp_c": number(-50, 50, 5, "°C", HIGHER),
        "max_feed_mm_s": number(1, 500, 200, "mm/s", LOWER),
        "max_accel_mm_s2": number(100, 50000, 10000, "mm/s²", LOWER),
        "max_jerk_mm_s": number(0, 100, 20, "mm/s", LOWER),
        "max_pressure_advance": number(0, 10, 2, None, LOWER),
        "max_filament_change_mm": number(0, 2000, 600, "mm", LOWER),
        "bed_x_mm": number(10, 2000, None, "mm", LOWER),
        "bed_y_mm": number(10, 2000, None, "mm", LOWER),
        "bed_z_mm": number(10, 2000, None, "mm", LOWER),
        "preheat_default_hotend_c": number(0, 450, 200, "°C"),
        "preheat_default_bed_c": number(0, 150, 60, "°C"),
        "poll_ms": number(200, 10000, 1000, "ms"),
        "auto_start_queue": flag(False, False),
        "compat": word(["off", "moonraker", "octoprint", "both"], "off"),
        "compat_start": flag(False, False),
        "allow_extra_commands": flag(False, False),
        "step_ms": number(0, 3600000, 20, "ms"),
        "sim_rate": SIM_RATE,
        "sim_fault": word(["none", "thermal_runaway", "sensor_lost", "disconnect"], "none"),
    }),
    "vision": ("plugin_vision.rs", {
        "max_findings": whole(1, 1000, 50),
        "sim_rate": SIM_RATE,
    }),
}

# The machines of Bungard are not machines of a plugin: they are the records of /api/v1/machines. Their fields are listed here to be read; a key of them is
# checked against the fields of `MachineRecord` (src/machines.rs) by the generator, and their texts are apart because some names are also used by a plugin.
BUNGARD_TITLE = ["Bungard drilling and routing machine", "Máquina Bungard de taladrado y fresado", "Bungard Bohr- und Fräsmaschine", "Machine Bungard de perçage et fraisage", "Macchina Bungard di foratura e fresatura", "Bungard 穴あけ・切削機", "Bungard 钻铣机", "Máquina Bungard de furação e fresagem"]


def secret(spec):
    return {**spec, "secret": True}


BUNGARD = {
    "model": text(),
    "station": text(),
    "connection": secret(obj({"kind": "demo"})),
    "dcf": text(),
    "rcf": text(),
    "cfg": text(),
    "spindle": word(["original", "vfd"], None),
    "spindle_guard": word(["reject", "warn"], "reject", "reject"),
    "spindle_original": obj(),
    "spindle_vfd": obj(),
    "allow_dollar": flag(False, False),
    "tool_head": word(["laser", "spindle"], None),
    "keepouts": obj([]),
    "keepout_margin_mm": number(0, 100, 1, "mm"),
}

# key -> (label, help), each in the eight languages
BUNGARD_TEXTS = {
    "model": (
        ["Machine model", "Modelo de máquina", "Maschinenmodell", "Modèle de machine", "Modello della macchina", "機械の機種", "机器型号", "Modelo da máquina"],
        ["What the machine is, in free words.", "Qué máquina es, con texto libre.", "Was die Maschine ist, in freien Worten.", "Ce qu'est la machine, en texte libre.", "Che macchina è, in testo libero.", "機械の種類を自由に記述します。", "用自由文字说明是什么机器。", "Que máquina é, em texto livre."]),
    "station": (
        ["Station", "Puesto", "Station", "Poste", "Postazione", "ステーション", "工位", "Posto"],
        ["The workshop, room or bench the machine belongs to.", "El taller, sala o banco al que pertenece la máquina.", "Werkstatt, Raum oder Bank, zu der die Maschine gehört.", "L'atelier, la salle ou l'établi de la machine.", "Il laboratorio, la stanza o il banco della macchina.", "機械が属する工房・部屋・作業台。", "机器所在的车间、房间或工作台。", "A oficina, sala ou bancada a que a máquina pertence."]),
    "connection": (
        ["Connection", "Conexión", "Verbindung", "Connexion", "Connessione", "接続", "连接", "Ligação"],
        ["The demo simulator or a node on the network. Its token is never shown again.", "El simulador de demostración o un nodo de la red. Su clave no se vuelve a mostrar.", "Der Demosimulator oder ein Knoten im Netz. Sein Schlüssel wird nie wieder angezeigt.", "Le simulateur de démonstration ou un nœud du réseau. Sa clé n'est jamais réaffichée.", "Il simulatore dimostrativo o un nodo in rete. La sua chiave non viene più mostrata.", "デモシミュレーターまたはネットワーク上のノード。トークンは二度と表示されません。", "演示模拟器或网络上的节点。其密钥不再显示。", "O simulador de demonstração ou um nó da rede. A sua chave nunca mais é mostrada."]),
    "dcf": (
        ["Drilling constants", "Constantes de taladrado", "Bohrkonstanten", "Constantes de perçage", "Costanti di foratura", "穴あけ定数", "钻孔常数", "Constantes de furação"],
        ["The text of DRILLPRO.DCF of the machine.", "El texto del DRILLPRO.DCF de la máquina.", "Der Text der DRILLPRO.DCF der Maschine.", "Le texte du DRILLPRO.DCF de la machine.", "Il testo del DRILLPRO.DCF della macchina.", "この機械の DRILLPRO.DCF の本文。", "该机器的 DRILLPRO.DCF 内容。", "O texto do DRILLPRO.DCF da máquina."]),
    "rcf": (
        ["Routing constants", "Constantes de fresado", "Fräskonstanten", "Constantes de fraisage", "Costanti di fresatura", "切削定数", "铣削常数", "Constantes de fresagem"],
        ["The text of ROUTEPRO.RCF of the machine.", "El texto del ROUTEPRO.RCF de la máquina.", "Der Text der ROUTEPRO.RCF der Maschine.", "Le texte du ROUTEPRO.RCF de la machine.", "Il testo del ROUTEPRO.RCF della macchina.", "この機械の ROUTEPRO.RCF の本文。", "该机器的 ROUTEPRO.RCF 内容。", "O texto do ROUTEPRO.RCF da máquina."]),
    "cfg": (
        ["Tuned values", "Valores ajustados", "Abgestimmte Werte", "Valeurs réglées", "Valori tarati", "調整値", "调校值", "Valores afinados"],
        ["The values tuned on the real machine, one `key = value` per line.", "Los valores ajustados en la máquina real, un `clave = valor` por línea.", "Die an der echten Maschine abgestimmten Werte, je Zeile `Schlüssel = Wert`.", "Les valeurs réglées sur la machine réelle, une `clé = valeur` par ligne.", "I valori tarati sulla macchina reale, una `chiave = valore` per riga.", "実機で調整した値。1 行に `キー = 値`。", "在实机上调校的值，每行一个 `键 = 值`。", "Os valores afinados na máquina real, um `chave = valor` por linha."]),
    "spindle": (
        ["Spindle fitted", "Husillo montado", "Montierte Spindel", "Broche montée", "Mandrino montato", "搭載スピンドル", "所装主轴", "Fuso montado"],
        ["original or vfd. Not said: no job is judged against a spindle. Through the API a said spindle cannot be taken away.", "original o vfd. Sin decir: ningún trabajo se compara con un husillo. Por la API no se puede quitar un husillo ya dicho.", "original oder vfd. Ohne Angabe wird kein Auftrag geprüft. Über die API lässt sich eine angegebene Spindel nicht entfernen.", "original ou vfd. Non indiquée : aucun travail n'est vérifié. L'API ne peut pas retirer une broche indiquée.", "original o vfd. Non indicato: nessun lavoro viene verificato. L'API non può togliere un mandrino indicato.", "original か vfd。未指定ではジョブを検査しません。API では指定済みのスピンドルを外せません。", "original 或 vfd。未指定时不检查任务。API 不能取消已指定的主轴。", "original ou vfd. Sem indicar, nenhum trabalho é verificado. Pela API não se pode retirar um fuso já indicado."]),
    "spindle_guard": (
        ["Spindle protection", "Protección del husillo", "Spindelschutz", "Protection de la broche", "Protezione del mandrino", "スピンドル保護", "主轴保护", "Proteção do fuso"],
        ["reject refuses a job that asks for more than the spindle gives; warn accepts it and cuts the turns.", "reject rechaza un trabajo que pide más de lo que da el husillo; warn lo acepta y recorta las vueltas.", "reject lehnt Aufträge ab, die mehr verlangen als die Spindel leistet; warn nimmt sie an und kürzt die Drehzahl.", "reject refuse un travail qui demande plus que la broche ; warn l'accepte et réduit la vitesse.", "reject rifiuta un lavoro che chiede più del mandrino; warn lo accetta e riduce i giri.", "reject はスピンドルの能力を超えるジョブを拒否し、warn は受け付けて回転数を下げます。", "reject 拒绝超出主轴能力的任务；warn 接受并降低转速。", "reject recusa um trabalho que pede mais do que o fuso dá; warn aceita-o e corta as rotações."]),
    "spindle_original": (
        ["Limits of the original spindle", "Límites del husillo original", "Grenzen der Originalspindel", "Limites de la broche d'origine", "Limiti del mandrino originale", "標準スピンドルの上限", "原装主轴限值", "Limites do fuso original"],
        ["Only what differs from the starting limits. Through the API they can only be made stricter.", "Solo lo que difiere de los límites de partida. Por la API solo se pueden endurecer.", "Nur die Abweichungen von den Ausgangsgrenzen. Über die API nur strenger möglich.", "Seulement les écarts aux limites de départ. Par l'API, uniquement plus strictes.", "Solo ciò che differisce dai limiti iniziali. Dall'API si possono solo restringere.", "初期値と異なる項目のみ。API では厳しくすることしかできません。", "仅列出与初始限值不同的项。API 只能收紧。", "Só o que difere dos limites iniciais. Pela API só se podem apertar."]),
    "spindle_vfd": (
        ["Limits of the VFD spindle", "Límites del husillo con variador", "Grenzen der VFD-Spindel", "Limites de la broche à variateur", "Limiti del mandrino con inverter", "インバータースピンドルの上限", "变频主轴限值", "Limites do fuso com variador"],
        ["Only what differs from the starting limits. Through the API they can only be made stricter.", "Solo lo que difiere de los límites de partida. Por la API solo se pueden endurecer.", "Nur die Abweichungen von den Ausgangsgrenzen. Über die API nur strenger möglich.", "Seulement les écarts aux limites de départ. Par l'API, uniquement plus strictes.", "Solo ciò che differisce dai limiti iniziali. Dall'API si possono solo restringere.", "初期値と異なる項目のみ。API では厳しくすることしかできません。", "仅列出与初始限值不同的项。API 只能收紧。", "Só o que difere dos limites iniciais. Pela API só se podem apertar."]),
    "allow_dollar": (
        ["Allow GRBL $ lines", "Permitir líneas $ de GRBL", "GRBL-$-Zeilen erlauben", "Autoriser les lignes $ de GRBL", "Consentire le righe $ di GRBL", "GRBL の $ 行を許可", "允许 GRBL 的 $ 行", "Permitir linhas $ do GRBL"],
        ["Whether free G-code jobs may carry $ lines such as $H. Off unless the file of the machines says so.", "Si los trabajos de G-code libre pueden llevar líneas $ como $H. Apagado salvo que lo diga el fichero de máquinas.", "Ob freie G-Code-Aufträge $-Zeilen wie $H enthalten dürfen. Aus, außer die Maschinendatei sagt es.", "Si les travaux G-code libres peuvent contenir des lignes $ comme $H. Désactivé sauf si le fichier des machines le dit.", "Se i lavori G-code liberi possono avere righe $ come $H. Spento se il file delle macchine non lo dice.", "自由 G コードジョブに $H などの $ 行を含められるか。機械ファイルで指定しない限り無効。", "自由 G 代码任务是否可含 $H 等 $ 行。除非机器文件指定，否则关闭。", "Se os trabalhos de G-code livre podem ter linhas $ como $H. Desligado salvo se o ficheiro das máquinas o disser."]),
    "tool_head": (
        ["Tool on the head", "Herramienta del cabezal", "Werkzeug am Kopf", "Outil de la tête", "Utensile sulla testa", "ヘッドの工具", "机头工具", "Ferramenta da cabeça"],
        ["laser or spindle. It decides what a job asks a person to confirm before switching it on again.", "laser o spindle. Decide qué pide confirmar un trabajo antes de volver a encenderlo.", "laser oder spindle. Bestimmt, was ein Auftrag vor dem Wiedereinschalten bestätigen lässt.", "laser ou spindle. Détermine ce qu'un travail fait confirmer avant de rallumer.", "laser o spindle. Decide cosa un lavoro fa confermare prima di riaccendere.", "laser か spindle。再びオンにする前にジョブが確認を求める内容を決めます。", "laser 或 spindle。决定任务在重新开启前要求确认什么。", "laser ou spindle. Decide o que um trabalho pede para confirmar antes de voltar a ligar."]),
    "keepouts": (
        ["Keep-out boxes", "Zonas prohibidas", "Sperrzonen", "Zones interdites", "Zone vietate", "進入禁止エリア", "禁入区域", "Zonas proibidas"],
        ["One `name x0 y0 z0 x1 y1 z1` per box, in mm of the machine. A G-code job is not made, started or resumed if a move of it would go through one.", "Una `nombre x0 y0 z0 x1 y1 z1` por zona, en mm de la máquina. Un trabajo G-code no se crea, no arranca ni se reanuda si un movimiento suyo la cruza.", "Je Zone `Name x0 y0 z0 x1 y1 z1` in mm der Maschine. Ein G-Code-Auftrag wird nicht angelegt, gestartet oder fortgesetzt, wenn eine seiner Bewegungen eine kreuzt.", "Une `nom x0 y0 z0 x1 y1 z1` par zone, en mm de la machine. Un travail G-code n'est ni créé, ni démarré, ni repris si un de ses mouvements en traverse une.", "Una `nome x0 y0 z0 x1 y1 z1` per zona, in mm della macchina. Un lavoro G-code non viene creato, avviato né ripreso se un suo movimento ne attraversa una.", "エリアごとに `名前 x0 y0 z0 x1 y1 z1`（機械座標の mm）。G コードジョブの移動が通る場合、ジョブは作成、開始、再開されません。", "每个区域一条 `名称 x0 y0 z0 x1 y1 z1`，单位为机器坐标 mm。G 代码任务的任一移动穿过时，任务不会创建、启动或继续。", "Uma `nome x0 y0 z0 x1 y1 z1` por zona, em mm da máquina. Um trabalho G-code não é criado, iniciado nem retomado se um movimento seu a atravessar."]),
    "keepout_margin_mm": (
        ["Margin of the keep-out boxes", "Margen de las zonas prohibidas", "Abstand um die Sperrzonen", "Marge des zones interdites", "Margine delle zone vietate", "進入禁止エリアの余白", "禁入区域余量", "Margem das zonas proibidas"],
        ["How much bigger each box is tested, in mm. 1 when not said.", "Cuánto más grande se comprueba cada zona, en mm. 1 si no se dice.", "Um wie viel mm jede Zone größer geprüft wird. Ohne Angabe 1.", "De combien de mm chaque zone est agrandie au contrôle. 1 si non indiqué.", "Di quanti mm ogni zona è ingrandita nel controllo. 1 se non indicato.", "各エリアを何 mm 大きく判定するか。未指定は 1。", "检查时每个区域扩大多少 mm。未指定时为 1。", "Quanto maior cada zona é verificada, em mm. 1 se não for indicado."]),
}


PLUGIN_TITLES = {
    "bambu": ["Bambu printer", "Impresora Bambu", "Bambu-Drucker", "Imprimante Bambu", "Stampante Bambu", "Bambu プリンター", "Bambu 打印机", "Impressora Bambu"],
    "cad": ["CAD station", "Estación CAD", "CAD-Station", "Poste CAO", "Stazione CAD", "CAD ステーション", "CAD 工作站", "Estação CAD"],
    "cam": ["CAM worker", "Trabajador CAM", "CAM-Arbeiter", "Poste FAO", "Elaboratore CAM", "CAM ワーカー", "CAM 处理器", "Executor CAM"],
    "cnc": ["CNC machine", "Máquina CNC", "CNC-Maschine", "Machine CNC", "Macchina CNC", "CNC 機械", "CNC 机床", "Máquina CNC"],
    "demo": ["Demonstration machine", "Máquina de demostración", "Demomaschine", "Machine de démonstration", "Macchina dimostrativa", "デモ用マシン", "演示机器", "Máquina de demonstração"],
    "gerber": ["Gerber checker", "Comprobador Gerber", "Gerber-Prüfer", "Contrôleur Gerber", "Verificatore Gerber", "Gerber チェッカー", "Gerber 检查器", "Verificador Gerber"],
    "laser": ["Laser machine", "Máquina láser", "Lasermaschine", "Machine laser", "Macchina laser", "レーザー加工機", "激光机", "Máquina laser"],
    "pcb": ["Board station", "Estación de placas", "Leiterplattenstation", "Poste de circuits imprimés", "Stazione schede", "基板ステーション", "电路板工作站", "Estação de placas"],
    "pnp": ["Pick-and-place machine", "Máquina pick-and-place", "Bestückungsmaschine", "Machine de placement", "Macchina pick-and-place", "ピックアンドプレース機", "贴片机", "Máquina pick-and-place"],
    "printer3d": ["3D printer", "Impresora 3D", "3D-Drucker", "Imprimante 3D", "Stampante 3D", "3D プリンター", "3D 打印机", "Impressora 3D"],
    "vision": ["Vision station", "Estación de visión", "Bildverarbeitungsstation", "Poste de vision", "Stazione di visione", "画像検査ステーション", "视觉工作站", "Estação de visão"],
}

# key -> (label, help), each in the eight languages
TEXTS = {
    "air_assist_on": (
        ["Simulated air assist input", "Entrada simulada del aire", "Simulierter Lufteingang", "Entrée d'air simulée", "Ingresso aria simulato", "エアアシスト入力（模擬）", "模拟吹气输入", "Entrada simulada do ar"],
        ["Only with the simulated inputs: true when the air assist blows.", "Solo con las entradas simuladas: verdadero cuando el aire sopla.", "Nur mit simulierten Eingängen: wahr, wenn die Luft bläst.", "Avec les entrées simulées seulement : vrai quand l'air souffle.", "Solo con ingressi simulati: vero quando l'aria soffia.", "模擬入力のときだけ有効：エアが出ていれば真。", "仅用于模拟输入：吹气时为真。", "Só com as entradas simuladas: verdadeiro quando o ar sopra."]),
    "auto_start_queue": (
        ["Start the queue by itself", "La cola arranca sola", "Warteschlange startet selbst", "La file démarre seule", "La coda parte da sola", "キューを自動で開始", "队列自动开始", "A fila arranca sozinha"],
        ["The next queued print starts when the printer is free. Off: a person starts every print.", "La siguiente impresión en cola arranca cuando la impresora queda libre. Apagado: una persona arranca cada impresión.", "Der nächste Druck startet, sobald der Drucker frei ist. Aus: eine Person startet jeden Druck.", "L'impression suivante démarre quand l'imprimante est libre. Désactivé : une personne lance chaque impression.", "La stampa successiva parte quando la stampante è libera. Spento: una persona avvia ogni stampa.", "プリンターが空くと次の印刷を開始します。オフでは毎回人が開始します。", "打印机空闲时自动开始下一个任务。关闭时每次由人启动。", "A impressão seguinte arranca quando a impressora fica livre. Desligado: uma pessoa inicia cada impressão."]),
    "bed_max_c": (
        ["Highest bed temperature", "Temperatura máxima de la cama", "Höchste Betttemperatur", "Température maximale du plateau", "Temperatura massima del piatto", "ベッドの最高温度", "热床最高温度", "Temperatura máxima da cama"],
        ["The hottest the bed may be asked to be.", "Lo más caliente que se puede pedir a la cama.", "Höchste Temperatur, die für das Bett verlangt werden darf.", "La température la plus haute qu'on peut demander au plateau.", "La temperatura più alta che si può chiedere al piatto.", "ベッドに指定できる最高温度。", "热床允许设定的最高温度。", "O mais quente que se pode pedir à cama."]),
    "bed_x_mm": (
        ["Bed width (X)", "Ancho de la cama (X)", "Bettbreite (X)", "Largeur du plateau (X)", "Larghezza del piano (X)", "ベッドの幅 (X)", "工作台宽度 (X)", "Largura da cama (X)"],
        ["The size of the bed along X. A job that goes past it is refused.", "El tamaño de la cama en X. Se rechaza un trabajo que se salga.", "Größe des Betts in X. Ein Auftrag darüber hinaus wird abgelehnt.", "La taille du plateau en X. Un travail qui la dépasse est refusé.", "La dimensione del piano in X. Un lavoro che la supera è rifiutato.", "X 方向のベッド寸法。はみ出すジョブは拒否されます。", "工作台在 X 方向的尺寸，超出的任务会被拒绝。", "O tamanho da cama em X. Um trabalho que a ultrapasse é recusado."]),
    "bed_y_mm": (
        ["Bed depth (Y)", "Fondo de la cama (Y)", "Betttiefe (Y)", "Profondeur du plateau (Y)", "Profondità del piano (Y)", "ベッドの奥行き (Y)", "工作台深度 (Y)", "Profundidade da cama (Y)"],
        ["The size of the bed along Y. A job that goes past it is refused.", "El tamaño de la cama en Y. Se rechaza un trabajo que se salga.", "Größe des Betts in Y. Ein Auftrag darüber hinaus wird abgelehnt.", "La taille du plateau en Y. Un travail qui la dépasse est refusé.", "La dimensione del piano in Y. Un lavoro che la supera è rifiutato.", "Y 方向のベッド寸法。はみ出すジョブは拒否されます。", "工作台在 Y 方向的尺寸，超出的任务会被拒绝。", "O tamanho da cama em Y. Um trabalho que a ultrapasse é recusado."]),
    "bed_z_mm": (
        ["Printer height (Z)", "Altura de la impresora (Z)", "Druckerhöhe (Z)", "Hauteur de l'imprimante (Z)", "Altezza della stampante (Z)", "造形高さ (Z)", "打印高度 (Z)", "Altura da impressora (Z)"],
        ["The height of the printer. A program that goes past it is refused.", "La altura de la impresora. Se rechaza un programa que se salga.", "Höhe des Druckers. Ein Programm darüber hinaus wird abgelehnt.", "La hauteur de l'imprimante. Un programme qui la dépasse est refusé.", "L'altezza della stampante. Un programma che la supera è rifiutato.", "プリンターの高さ。超えるプログラムは拒否されます。", "打印机的高度，超出的程序会被拒绝。", "A altura da impressora. Um programa que a ultrapasse é recusado."]),
    "capture": (
        ["Capture file", "Fichero de captura", "Aufzeichnungsdatei", "Fichier de capture", "File di cattura", "キャプチャファイル", "抓取记录文件", "Ficheiro de captura"],
        ["The file of the capture folder that is replayed when the source is a capture.", "El fichero de la carpeta de capturas que se reproduce cuando el origen es una captura.", "Die Datei im Aufzeichnungsordner, die bei der Quelle Aufzeichnung abgespielt wird.", "Le fichier du dossier de captures rejoué quand la source est une capture.", "Il file della cartella delle catture riprodotto quando l'origine è una cattura.", "取得元がキャプチャのときに再生する、キャプチャフォルダー内のファイル。", "来源为抓取记录时回放的抓取文件夹中的文件。", "O ficheiro da pasta de capturas reproduzido quando a origem é uma captura."]),
    "chamber_max_c": (
        ["Highest chamber temperature", "Temperatura máxima de la cámara", "Höchste Kammertemperatur", "Température maximale du caisson", "Temperatura massima della camera", "チャンバーの最高温度", "腔体最高温度", "Temperatura máxima da câmara"],
        ["The hottest the chamber may be asked to be. 0 is a printer with no chamber heater.", "Lo más caliente que se puede pedir a la cámara. 0 es una impresora sin calefactor de cámara.", "Höchste Kammertemperatur, die verlangt werden darf. 0 heißt: keine Kammerheizung.", "La température la plus haute du caisson. 0 : pas de chauffage de caisson.", "La temperatura più alta chiedibile alla camera. 0 è una stampante senza riscaldatore di camera.", "チャンバーに指定できる最高温度。0 はチャンバーヒーターなし。", "腔体允许设定的最高温度。0 表示没有腔体加热器。", "O mais quente que se pode pedir à câmara. 0 é uma impressora sem aquecedor de câmara."]),
    "max_accel_mm_s2": (
        ["Highest acceleration", "Aceleración máxima", "Höchste Beschleunigung", "Accélération maximale", "Accelerazione massima", "最大加速度", "最大加速度", "Aceleração máxima"],
        ["The greatest acceleration a printer program may ask (M204 and SET_VELOCITY_LIMIT).", "La mayor aceleración que puede pedir un programa de impresora (M204 y SET_VELOCITY_LIMIT).", "Die größte Beschleunigung, die ein Druckprogramm verlangen darf (M204 und SET_VELOCITY_LIMIT).", "La plus grande accélération qu'un programme d'impression peut demander (M204 et SET_VELOCITY_LIMIT).", "La massima accelerazione che un programma di stampa può chiedere (M204 e SET_VELOCITY_LIMIT).", "印刷プログラムが指定できる最大加速度（M204 と SET_VELOCITY_LIMIT）。", "打印程序可以要求的最大加速度（M204 和 SET_VELOCITY_LIMIT）。", "A maior aceleração que um programa de impressão pode pedir (M204 e SET_VELOCITY_LIMIT)."]),
    "max_jerk_mm_s": (
        ["Highest jerk", "Jerk máximo", "Höchster Jerk", "Jerk maximal", "Jerk massimo", "最大ジャーク", "最大抖动速度", "Jerk máximo"],
        ["The greatest jerk a printer program may ask (M205 and SQUARE_CORNER_VELOCITY).", "El mayor jerk que puede pedir un programa de impresora (M205 y SQUARE_CORNER_VELOCITY).", "Der größte Jerk, den ein Druckprogramm verlangen darf (M205 und SQUARE_CORNER_VELOCITY).", "Le plus grand jerk qu'un programme d'impression peut demander (M205 et SQUARE_CORNER_VELOCITY).", "Il massimo jerk che un programma di stampa può chiedere (M205 e SQUARE_CORNER_VELOCITY).", "印刷プログラムが指定できる最大ジャーク（M205 と SQUARE_CORNER_VELOCITY）。", "打印程序可以要求的最大抖动速度（M205 和 SQUARE_CORNER_VELOCITY）。", "O maior jerk que um programa de impressão pode pedir (M205 e SQUARE_CORNER_VELOCITY)."]),
    "max_pressure_advance": (
        ["Highest pressure advance", "Avance de presión máximo", "Höchster Pressure Advance", "Avance de pression maximale", "Pressure advance massimo", "プレッシャーアドバンスの上限", "最大压力提前值", "Avanço de pressão máximo"],
        ["The greatest pressure advance a printer program may ask (M900, M572 and SET_PRESSURE_ADVANCE).", "El mayor avance de presión que puede pedir un programa de impresora (M900, M572 y SET_PRESSURE_ADVANCE).", "Der größte Pressure Advance, den ein Druckprogramm verlangen darf (M900, M572 und SET_PRESSURE_ADVANCE).", "La plus grande avance de pression qu'un programme d'impression peut demander (M900, M572 et SET_PRESSURE_ADVANCE).", "Il massimo pressure advance che un programma di stampa può chiedere (M900, M572 e SET_PRESSURE_ADVANCE).", "印刷プログラムが指定できるプレッシャーアドバンスの上限（M900、M572、SET_PRESSURE_ADVANCE）。", "打印程序可以要求的最大压力提前值（M900、M572 和 SET_PRESSURE_ADVANCE）。", "O maior avanço de pressão que um programa de impressão pode pedir (M900, M572 e SET_PRESSURE_ADVANCE)."]),
    "max_filament_change_mm": (
        ["Longest filament of a change", "Filamento máximo en un cambio", "Längstes Filament beim Wechsel", "Longueur maximale au changement de filament", "Filamento massimo in un cambio", "フィラメント交換の最大長", "换料最大耗材长度", "Filamento máximo numa troca"],
        ["The longest filament a change of filament (M600) may pull back or load.", "El filamento más largo que un cambio de filamento (M600) puede retraer o cargar.", "Die größte Filamentlänge, die ein Filamentwechsel (M600) zurückziehen oder laden darf.", "La plus grande longueur de filament qu'un changement (M600) peut rétracter ou charger.", "La massima lunghezza di filamento che un cambio (M600) può ritrarre o caricare.", "フィラメント交換（M600）で引き戻しや送り込みができる最大の長さ。", "换料（M600）时可回抽或装入的最大耗材长度。", "O maior comprimento de filamento que uma troca (M600) pode recolher ou carregar."]),
    "allow_extra_commands": (
        ["Take commands the server does not judge", "Admitir órdenes que el servidor no juzga", "Befehle annehmen, die der Server nicht prüft", "Accepter les commandes que le serveur n'évalue pas", "Accettare comandi che il server non valuta", "サーバーが判定しないコマンドを受け付ける", "接受服务器不审查的指令", "Aceitar comandos que o servidor não avalia"],
        ["Off: a printer program may carry only the commands and macros the server knows. On: others are sent as they are, so their temperatures, moves and settings are not checked.", "Apagado: un programa de impresora solo puede llevar las órdenes y macros que el servidor conoce. Encendido: las demás se envían tal cual, sin comprobar sus temperaturas, movimientos ni ajustes.", "Aus: ein Druckprogramm darf nur Befehle und Makros enthalten, die der Server kennt. Ein: andere werden unverändert gesendet, ihre Temperaturen, Bewegungen und Einstellungen werden nicht geprüft.", "Désactivé : un programme d'impression ne contient que les commandes et macros connues du serveur. Activé : les autres sont envoyées telles quelles, sans contrôle des températures, mouvements ou réglages.", "Spento: un programma di stampa può contenere solo i comandi e le macro che il server conosce. Acceso: gli altri sono inviati così come sono, senza controllo di temperature, movimenti e impostazioni.", "オフ：プリンター用プログラムはサーバーが知っているコマンドとマクロのみ使えます。オン：それ以外もそのまま送られ、温度・移動・設定は確認されません。", "关闭：打印程序只能包含服务器认识的指令和宏。开启：其他指令原样发送，其温度、移动和设置不受检查。", "Desligado: um programa de impressão só pode ter os comandos e macros que o servidor conhece. Ligado: os outros são enviados tal como estão, sem verificar temperaturas, movimentos ou definições."]),
    "compat": (
        ["Answers like another program", "Respuestas como otro programa", "Antworten wie ein anderes Programm", "Réponses comme un autre programme", "Risposte come un altro programma", "他のプログラム互換の応答", "兼容其他程序的应答", "Respostas como outro programa"],
        ["The answers shaped like those of Moonraker or OctoPrint: off, moonraker, octoprint or both.", "Respuestas con la forma de Moonraker u OctoPrint: off, moonraker, octoprint o both.", "Antworten in der Form von Moonraker oder OctoPrint: off, moonraker, octoprint oder both.", "Réponses à la forme de Moonraker ou OctoPrint : off, moonraker, octoprint ou both.", "Risposte nella forma di Moonraker od OctoPrint: off, moonraker, octoprint o both.", "Moonraker や OctoPrint 形式の応答：off、moonraker、octoprint、both。", "以 Moonraker 或 OctoPrint 的格式应答：off、moonraker、octoprint 或 both。", "Respostas no formato do Moonraker ou OctoPrint: off, moonraker, octoprint ou both."]),
    "compat_start": (
        ["Other programs may start prints", "Otros programas pueden arrancar impresiones", "Andere Programme dürfen Drucke starten", "D'autres programmes peuvent lancer une impression", "Altri programmi possono avviare stampe", "他のプログラムから印刷開始を許可", "允许其他程序启动打印", "Outros programas podem iniciar impressões"],
        ["A program using the Moonraker or OctoPrint write routes may start a print that waits in the queue. Off: a person starts it.", "Un programa que use las rutas de escritura de Moonraker u OctoPrint puede arrancar una impresión en cola. Apagado: la arranca una persona.", "Ein Programm über die Schreibrouten von Moonraker oder OctoPrint darf einen wartenden Druck starten. Aus: eine Person startet ihn.", "Un programme utilisant les routes d'écriture Moonraker ou OctoPrint peut lancer une impression en attente. Désactivé : une personne la lance.", "Un programma che usa le rotte di scrittura Moonraker od OctoPrint può avviare una stampa in coda. Spento: la avvia una persona.", "Moonraker や OctoPrint の書き込みルートを使うプログラムが待機中の印刷を開始できます。オフでは人が開始します。", "使用 Moonraker 或 OctoPrint 写入接口的程序可以启动队列中的打印。关闭时由人启动。", "Um programa que use as rotas de escrita do Moonraker ou OctoPrint pode iniciar uma impressão em fila. Desligado: é uma pessoa que a inicia."]),
    "connection": (
        ["Connection", "Conexión", "Verbindung", "Connexion", "Connessione", "接続", "连接", "Ligação"],
        ["How the machine is reached. A key it holds is never shown again.", "Cómo se llega a la máquina. La clave que contenga no se vuelve a mostrar.", "Wie die Maschine erreicht wird. Ein enthaltener Schlüssel wird nie wieder angezeigt.", "Comment joindre la machine. Une clé qu'elle contient n'est jamais réaffichée.", "Come si raggiunge la macchina. Una chiave contenuta non viene più mostrata.", "機械への接続方法。含まれるキーは二度と表示されません。", "与机器的连接方式。其中的密钥不再显示。", "Como se chega à máquina. Uma chave nela contida nunca mais é mostrada."]),
    "deviation_s": (
        ["Time of a temperature deviation", "Tiempo de desviación de temperatura", "Dauer einer Temperaturabweichung", "Durée d'un écart de température", "Durata dello scostamento di temperatura", "温度偏差の許容時間", "温度偏差持续时间", "Duração do desvio de temperatura"],
        ["How long a heater may be away from its target before the machine latches.", "Cuánto puede estar un calefactor lejos de su objetivo antes de bloquear la máquina.", "Wie lange ein Heizer vom Sollwert abweichen darf, bevor die Maschine sperrt.", "Durée tolérée d'un écart à la consigne avant le verrouillage de la machine.", "Quanto un riscaldatore può restare lontano dal valore prima del blocco.", "目標温度から外れた状態がこの時間続くと機械をロックします。", "加热器偏离目标超过此时间后机器锁定。", "Quanto tempo um aquecedor pode estar fora do alvo antes de bloquear a máquina."]),
    "drill_hit_s": (
        ["Seconds per hole", "Segundos por agujero", "Sekunden je Bohrung", "Secondes par trou", "Secondi per foro", "穴1個あたりの秒数", "每孔秒数", "Segundos por furo"],
        ["The time of one hole, used for the estimate.", "El tiempo de un agujero, para la estimación.", "Zeit je Bohrung für die Schätzung.", "Le temps d'un trou, pour l'estimation.", "Il tempo di un foro, per la stima.", "見積もりに使う穴1個の時間。", "用于估算的单孔时间。", "O tempo de um furo, para a estimativa."]),
    "edge_distance_mm": (
        ["Least distance to the edge", "Distancia mínima al borde", "Kleinster Randabstand", "Distance minimale au bord", "Distanza minima dal bordo", "基板端までの最小距離", "到板边的最小距离", "Distância mínima à borda"],
        ["From a hole or copper to the edge of the board.", "De un agujero o cobre al borde de la placa.", "Von Bohrung oder Kupfer zum Platinenrand.", "D'un trou ou du cuivre au bord de la carte.", "Da un foro o dal rame al bordo della scheda.", "穴や銅箔から基板端まで。", "孔或铜箔到板边的距离。", "De um furo ou cobre à borda da placa."]),
    "enabled": (
        ["Read the printer", "Leer la impresora", "Drucker auslesen", "Lire l'imprimante", "Leggere la stampante", "プリンターの読み取り", "读取打印机", "Ler a impressora"],
        ["Lets the machine read the state of its printer. The server switch for reading must be on too.", "Permite a la máquina leer el estado de su impresora. El interruptor de lectura del servidor también debe estar encendido.", "Erlaubt das Lesen des Druckerstatus. Der Leseschalter des Servers muss auch an sein.", "Autorise la lecture de l'état de l'imprimante. L'interrupteur de lecture du serveur doit aussi être activé.", "Consente di leggere lo stato della stampante. Anche l'interruttore di lettura del server dev'essere acceso.", "プリンターの状態の読み取りを許可します。サーバー側の読み取りスイッチもオンが必要です。", "允许读取打印机状态。服务器的读取开关也须打开。", "Permite ler o estado da impressora. O interruptor de leitura do servidor também tem de estar ligado."]),
    "enclosure_closed": (
        ["Simulated enclosure input", "Entrada simulada de la caja", "Simulierter Gehäuseeingang", "Entrée de capot simulée", "Ingresso involucro simulato", "筐体入力（模擬）", "模拟外罩输入", "Entrada simulada da caixa"],
        ["Only with the simulated inputs: true when the enclosure is closed.", "Solo con las entradas simuladas: verdadero cuando la caja está cerrada.", "Nur mit simulierten Eingängen: wahr, wenn das Gehäuse zu ist.", "Avec les entrées simulées seulement : vrai quand le capot est fermé.", "Solo con ingressi simulati: vero quando l'involucro è chiuso.", "模擬入力のときだけ有効：筐体が閉じていれば真。", "仅用于模拟输入：外罩关闭时为真。", "Só com as entradas simuladas: verdadeiro quando a caixa está fechada."]),
    "fail_on_violation": (
        ["Fail a job with errors", "Fallar el trabajo con errores", "Auftrag mit Fehlern scheitern lassen", "Échec si erreurs", "Fallisce se ci sono errori", "エラーがあれば失敗にする", "有错误则任务失败", "Falhar o trabalho com erros"],
        ["A job whose report has errors ends failed instead of done.", "Un trabajo cuyo informe tiene errores termina como fallido y no como hecho.", "Ein Auftrag mit Fehlern im Bericht endet als fehlgeschlagen.", "Un travail dont le rapport contient des erreurs se termine en échec.", "Un lavoro con errori nel rapporto termina come fallito.", "報告にエラーがあるジョブは完了ではなく失敗になります。", "报告含错误的任务以失败结束。", "Um trabalho cujo relatório tem erros termina como falhado e não como feito."]),
    "feeder_pitch_mm": (
        ["Distance between feeder slots", "Distancia entre ranuras de alimentador", "Abstand der Feeder-Plätze", "Pas entre chargeurs", "Passo tra alimentatori", "フィーダー間隔", "供料器槽间距", "Distância entre ranhuras"],
        ["The distance between two slots.", "La distancia entre dos ranuras.", "Abstand zwischen zwei Plätzen.", "La distance entre deux emplacements.", "La distanza tra due posti.", "隣り合うスロットの距離。", "两个槽位之间的距离。", "A distância entre duas ranhuras."]),
    "feeder_x0_mm": (
        ["First feeder slot (X)", "Primera ranura (X)", "Erster Feeder-Platz (X)", "Premier chargeur (X)", "Primo alimentatore (X)", "最初のスロット (X)", "首个槽位 (X)", "Primeira ranhura (X)"],
        ["Where the first slot is picked from, in X.", "Dónde se recoge de la primera ranura, en X.", "Abholposition des ersten Platzes in X.", "Position de prise du premier emplacement, en X.", "Punto di prelievo del primo posto, in X.", "最初のスロットの吸着位置 (X)。", "首个槽位的取料位置 (X)。", "Onde se recolhe da primeira ranhura, em X."]),
    "feeder_y_mm": (
        ["Feeder row (Y)", "Fila de alimentadores (Y)", "Feeder-Reihe (Y)", "Rangée des chargeurs (Y)", "Fila alimentatori (Y)", "フィーダー列 (Y)", "供料器行 (Y)", "Linha dos alimentadores (Y)"],
        ["Where the slots are picked from, in Y.", "Dónde se recoge de las ranuras, en Y.", "Abholposition der Plätze in Y.", "Position de prise des emplacements, en Y.", "Punto di prelievo dei posti, in Y.", "スロットの吸着位置 (Y)。", "各槽位的取料位置 (Y)。", "Onde se recolhe das ranhuras, em Y."]),
    "feeders": (
        ["Number of feeder slots", "Número de ranuras", "Anzahl der Feeder-Plätze", "Nombre de chargeurs", "Numero di alimentatori", "フィーダー数", "供料器槽数", "Número de ranhuras"],
        ["How many feeder slots the machine has.", "Cuántas ranuras de alimentador tiene la máquina.", "Wie viele Feeder-Plätze die Maschine hat.", "Combien d'emplacements de chargeurs a la machine.", "Quanti posti alimentatore ha la macchina.", "機械のフィーダースロット数。", "机器的供料器槽数量。", "Quantas ranhuras de alimentador tem a máquina."]),
    "focus_check": (
        ["Require focus", "Exigir enfoque", "Fokus verlangen", "Exiger la mise au point", "Richiedi la messa a fuoco", "焦点の確認", "要求对焦", "Exigir focagem"],
        ["No job while the focus input says the head is not focused.", "Ningún trabajo mientras la entrada de enfoque diga que el cabezal no está enfocado.", "Kein Auftrag, solange der Fokuseingang unscharf meldet.", "Aucun travail tant que l'entrée dit que la tête n'est pas au point.", "Nessun lavoro finché l'ingresso dice che la testa non è a fuoco.", "焦点が合っていないと入力が示す間はジョブを実行しません。", "对焦输入表示未对焦时不执行任务。", "Nenhum trabalho enquanto a entrada disser que a cabeça não está focada."]),
    "focused": (
        ["Simulated focus input", "Entrada simulada de enfoque", "Simulierter Fokuseingang", "Entrée de mise au point simulée", "Ingresso fuoco simulato", "焦点入力（模擬）", "模拟对焦输入", "Entrada simulada de focagem"],
        ["Only with the simulated inputs: true when the head is focused.", "Solo con las entradas simuladas: verdadero cuando el cabezal está enfocado.", "Nur mit simulierten Eingängen: wahr, wenn der Kopf fokussiert ist.", "Avec les entrées simulées seulement : vrai quand la tête est au point.", "Solo con ingressi simulati: vero quando la testa è a fuoco.", "模擬入力のときだけ有効：焦点が合っていれば真。", "仅用于模拟输入：已对焦时为真。", "Só com as entradas simuladas: verdadeiro quando a cabeça está focada."]),
    "grbl_address": (
        ["Controller address", "Dirección del controlador", "Adresse der Steuerung", "Adresse du contrôleur", "Indirizzo del controller", "コントローラーのアドレス", "控制器地址", "Endereço do controlador"],
        ["host:port of the GRBL controller, used with the TCP link.", "host:puerto del controlador GRBL, con el enlace TCP.", "Host:Port der GRBL-Steuerung bei TCP-Verbindung.", "hôte:port du contrôleur GRBL, avec la liaison TCP.", "host:porta del controller GRBL, con il collegamento TCP.", "TCP 接続で使う GRBL コントローラーの host:port。", "TCP 连接所用 GRBL 控制器的 host:port。", "host:porta do controlador GRBL, com a ligação TCP."]),
    "grbl_link": (
        ["Link to the GRBL controller", "Enlace con el controlador GRBL", "Verbindung zur GRBL-Steuerung", "Liaison au contrôleur GRBL", "Collegamento al controller GRBL", "GRBL コントローラーとの接続", "与 GRBL 控制器的连接", "Ligação ao controlador GRBL"],
        ["off, or tcp to read the status of the controller over the network.", "off, o tcp para leer el estado del controlador por la red.", "off oder tcp, um den Status der Steuerung über das Netz zu lesen.", "off, ou tcp pour lire l'état du contrôleur par le réseau.", "off, oppure tcp per leggere lo stato del controller via rete.", "off、または tcp でネットワーク経由で状態を読み取ります。", "off，或用 tcp 通过网络读取控制器状态。", "off, ou tcp para ler o estado do controlador pela rede."]),
    "grbl_poll_ms": (
        ["Status request interval", "Intervalo de consulta de estado", "Abfrageintervall", "Intervalle d'interrogation", "Intervallo di interrogazione", "状態問い合わせの間隔", "状态查询间隔", "Intervalo de consulta do estado"],
        ["How often the status of the controller is asked for.", "Cada cuánto se pide el estado al controlador.", "Wie oft der Status der Steuerung abgefragt wird.", "Fréquence de demande de l'état du contrôleur.", "Ogni quanto si chiede lo stato al controller.", "コントローラーの状態を問い合わせる頻度。", "向控制器查询状态的频率。", "De quanto em quanto tempo se pede o estado ao controlador."]),
    "grbl_rx_buffer_bytes": (
        ["Controller receive buffer", "Búfer de recepción del controlador", "Empfangspuffer der Steuerung", "Tampon de réception du contrôleur", "Buffer di ricezione del controller", "コントローラーの受信バッファ", "控制器接收缓冲区", "Memória de receção do controlador"],
        ["The bytes that lines sent and not yet answered may fill.", "Los bytes que pueden ocupar las líneas enviadas y aún sin responder.", "Bytes, die unbeantwortete Zeilen belegen dürfen.", "Octets que peuvent occuper les lignes envoyées sans réponse.", "I byte occupabili dalle righe inviate e non ancora confermate.", "未応答の送信行が使えるバイト数。", "已发送但未应答的行可占用的字节数。", "Os bytes que as linhas enviadas e sem resposta podem ocupar."]),
    "grbl_timeout_ms": (
        ["Controller timeout", "Tiempo de espera del controlador", "Zeitlimit der Steuerung", "Délai maximal du contrôleur", "Tempo massimo del controller", "コントローラーの応答待ち時間", "控制器超时", "Tempo limite do controlador"],
        ["How long the controller may take to connect or to answer.", "Cuánto puede tardar el controlador en conectar o responder.", "Wie lange Verbinden oder Antworten dauern darf.", "Durée maximale pour se connecter ou répondre.", "Quanto può impiegare il controller a connettersi o rispondere.", "接続や応答にかけてよい時間。", "控制器连接或应答的最长时间。", "Quanto pode demorar o controlador a ligar ou a responder."]),
    "heat_max_s": (
        ["Longest time a heater stays on", "Tiempo máximo de un calefactor encendido", "Längste Heizdauer", "Durée maximale de chauffe", "Durata massima del riscaldamento", "ヒーターの最長通電時間", "加热器最长开启时间", "Tempo máximo de um aquecedor ligado"],
        ["After this time the heater is turned off.", "Pasado este tiempo se apaga el calefactor.", "Danach wird der Heizer ausgeschaltet.", "Passé ce délai, le chauffage est coupé.", "Dopo questo tempo il riscaldatore si spegne.", "この時間が過ぎるとヒーターを切ります。", "超过此时间后关闭加热器。", "Passado este tempo o aquecedor é desligado."]),
    "heat_timeout_s": (
        ["Time to reach the temperature", "Tiempo para alcanzar la temperatura", "Zeit bis zur Temperatur", "Délai pour atteindre la température", "Tempo per raggiungere la temperatura", "目標温度までの時間", "达到温度的时限", "Tempo para atingir a temperatura"],
        ["A heater that does not reach its target in this time stops the job.", "Un calefactor que no llega a su objetivo en este tiempo para el trabajo.", "Erreicht ein Heizer sein Ziel nicht in dieser Zeit, stoppt der Auftrag.", "Un chauffage qui n'atteint pas sa consigne à temps arrête le travail.", "Un riscaldatore che non raggiunge il valore in tempo ferma il lavoro.", "この時間内に目標に達しないとジョブを停止します。", "在此时间内未达到目标则停止任务。", "Um aquecedor que não atinja o alvo neste tempo para o trabalho."]),
    "hotend_max_c": (
        ["Highest hotend temperature", "Temperatura máxima del fusor", "Höchste Düsentemperatur", "Température maximale de la tête chauffante", "Temperatura massima dell'ugello", "ホットエンドの最高温度", "喷头最高温度", "Temperatura máxima do hotend"],
        ["The hottest the hotend may be asked to be.", "Lo más caliente que se puede pedir al fusor.", "Höchste Temperatur, die für die Düse verlangt werden darf.", "La température la plus haute qu'on peut demander à la tête.", "La temperatura più alta chiedibile all'hotend.", "ホットエンドに指定できる最高温度。", "喷头允许设定的最高温度。", "O mais quente que se pode pedir ao hotend."]),
    "interlock_max_age_s": (
        ["Oldest reading of the inputs", "Antigüedad máxima de las lecturas", "Höchstalter der Eingangswerte", "Âge maximal des lectures", "Età massima delle letture", "入力値の有効時間", "输入读数最长有效期", "Idade máxima das leituras"],
        ["A reading older than this counts as missing.", "Una lectura más vieja que esto cuenta como ausente.", "Ein älterer Wert gilt als fehlend.", "Une lecture plus ancienne compte comme absente.", "Una lettura più vecchia conta come mancante.", "これより古い読み取り値は無いものと扱います。", "超过此时间的读数视为缺失。", "Uma leitura mais antiga conta como ausente."]),
    "interlock_source": (
        ["Source of the safety inputs", "Origen de las entradas de seguridad", "Quelle der Sicherheitseingänge", "Source des entrées de sécurité", "Origine degli ingressi di sicurezza", "安全入力の取得元", "安全输入来源", "Origem das entradas de segurança"],
        ["live: the readings the machine sends. simulator: the values set here.", "live: las lecturas que envía la máquina. simulator: los valores puestos aquí.", "live: Werte der Maschine. simulator: hier eingestellte Werte.", "live : les lectures de la machine. simulator : les valeurs réglées ici.", "live: le letture della macchina. simulator: i valori impostati qui.", "live は機械が送る値、simulator はここで設定した値。", "live 为机器发送的读数，simulator 为此处设定的值。", "live: as leituras da máquina. simulator: os valores definidos aqui."]),
    "item_ms": (
        ["Simulated time per step", "Tiempo simulado por paso", "Simulierte Zeit je Schritt", "Temps simulé par étape", "Tempo simulato per passo", "1ステップの模擬時間", "每步模拟时间", "Tempo simulado por passo"],
        ["Time of one step in the simulator. 0 ends the job as soon as it runs.", "Tiempo de un paso en el simulador. 0 termina el trabajo en cuanto corre.", "Zeit je Schritt im Simulator. 0 beendet den Auftrag sofort.", "Durée d'une étape dans le simulateur. 0 termine aussitôt.", "Durata di un passo nel simulatore. 0 termina subito.", "シミュレーターの1ステップ時間。0 は即時終了。", "模拟器中每步时间。0 表示立即结束。", "Tempo de um passo no simulador. 0 termina logo."]),
    "jog_max_feed": (
        ["Fastest jog feed", "Avance máximo en manual", "Höchster Jog-Vorschub", "Avance maximale en manuel", "Avanzamento jog massimo", "ジョグの最高送り", "点动最大进给", "Avanço máximo em manual"],
        ["The fastest speed of a manual move.", "La velocidad máxima de un movimiento manual.", "Höchstgeschwindigkeit einer manuellen Bewegung.", "La vitesse maximale d'un déplacement manuel.", "La velocità massima di uno spostamento manuale.", "手動移動の最高速度。", "手动移动的最高速度。", "A velocidade máxima de um movimento manual."]),
    "jog_max_mm": (
        ["Longest jog", "Desplazamiento manual máximo", "Längster Jog-Schritt", "Déplacement manuel maximal", "Spostamento jog massimo", "ジョグの最大距離", "点动最大距离", "Deslocamento manual máximo"],
        ["The longest manual move of one order.", "El movimiento manual más largo de una orden.", "Längste manuelle Bewegung je Befehl.", "Le plus long déplacement manuel par ordre.", "Lo spostamento manuale più lungo per comando.", "1回の指令で動かせる最大距離。", "单条指令的最大手动移动距离。", "O movimento manual mais longo de uma ordem."]),
    "latch_on_door_open": (
        ["Latch when the enclosure opens", "Bloquear al abrir la caja", "Sperren beim Öffnen", "Verrouiller à l'ouverture", "Blocca all'apertura", "開けたらロック", "开盖即锁定", "Bloquear ao abrir a caixa"],
        ["Opening the enclosure during a job ends it and latches the machine.", "Abrir la caja durante un trabajo lo termina y bloquea la máquina.", "Öffnen während eines Auftrags beendet ihn und sperrt die Maschine.", "Ouvrir pendant un travail l'arrête et verrouille la machine.", "Aprire durante un lavoro lo termina e blocca la macchina.", "ジョブ中に筐体を開けると停止してロックします。", "任务中打开外罩会结束任务并锁定机器。", "Abrir a caixa durante um trabalho termina-o e bloqueia a máquina."]),
    "latch_on_stop": (
        ["Latch on emergency stop", "Bloquear tras paro de emergencia", "Sperren nach Not-Halt", "Verrouiller après arrêt d'urgence", "Blocca dopo l'arresto di emergenza", "非常停止後にロック", "急停后锁定", "Bloquear após paragem de emergência"],
        ["An emergency stop latches the machine until an administrator releases it.", "Un paro de emergencia bloquea la máquina hasta que un administrador la libere.", "Ein Not-Halt sperrt die Maschine, bis ein Administrator sie freigibt.", "Un arrêt d'urgence verrouille la machine jusqu'à libération par un administrateur.", "Un arresto di emergenza blocca la macchina finché un amministratore la sblocca.", "非常停止すると管理者が解除するまでロックします。", "急停后机器锁定，直到管理员解除。", "Uma paragem de emergência bloqueia a máquina até um administrador a libertar."]),
    "m3_run_up_mm": (
        ["Run-up with the laser off", "Carrerilla con el láser apagado", "Anlauf bei ausgeschaltetem Laser", "Élan laser éteint", "Rincorsa a laser spento", "レーザーオフの助走距離", "关激光助跑距离", "Balanço com o laser desligado"],
        ["Run-up and run-out of a vector job in M3 mode.", "Carrerilla de entrada y salida de un trabajo vectorial en modo M3.", "An- und Auslauf eines Vektorauftrags im M3-Modus.", "Élan d'entrée et de sortie d'un travail vectoriel en mode M3.", "Rincorsa in entrata e uscita di un lavoro vettoriale in M3.", "M3 モードのベクタージョブの助走と減速距離。", "M3 模式矢量任务的起步和收尾距离。", "Balanço de entrada e saída de um trabalho vetorial em modo M3."]),
    "max_depth_mm": (
        ["Deepest cut", "Corte más profundo", "Tiefster Schnitt", "Passe la plus profonde", "Taglio più profondo", "最大切り込み深さ", "最大切深", "Corte mais profundo"],
        ["The deepest cut a job may ask for.", "El corte más profundo que puede pedir un trabajo.", "Tiefster Schnitt, den ein Auftrag verlangen darf.", "La profondeur maximale qu'un travail peut demander.", "Il taglio più profondo che un lavoro può chiedere.", "ジョブが指定できる最大深さ。", "任务可要求的最大切深。", "O corte mais profundo que um trabalho pode pedir."]),
    "max_drill_mm": (
        ["Biggest drilled hole", "Mayor agujero taladrado", "Größte Bohrung", "Plus grand trou percé", "Foro forato più grande", "ドリル穴の最大径", "最大钻孔直径", "Maior furo brocado"],
        ["The biggest hole that is drilled and not routed.", "El agujero más grande que se taladra y no se fresa.", "Größte Bohrung, die gebohrt und nicht gefräst wird.", "Le plus grand trou percé et non détouré.", "Il foro più grande forato e non fresato.", "ルーティングせずドリルで開ける最大径。", "用钻而非铣的最大孔径。", "O maior furo que se broca e não se fresa."]),
    "max_feed_mm_min": (
        ["Fastest cutting feed", "Avance de corte máximo", "Höchster Schnittvorschub", "Avance de coupe maximale", "Avanzamento di taglio massimo", "切削の最高送り", "最大切削进给", "Avanço de corte máximo"],
        ["The fastest feed a job may ask for.", "El avance máximo que puede pedir un trabajo.", "Höchster Vorschub, den ein Auftrag verlangen darf.", "L'avance maximale qu'un travail peut demander.", "L'avanzamento massimo che un lavoro può chiedere.", "ジョブが指定できる最高送り速度。", "任务可要求的最大进给。", "O avanço máximo que um trabalho pode pedir."]),
    "max_feed_mm_s": (
        ["Fastest program feed", "Velocidad máxima del programa", "Höchstes Programmtempo", "Vitesse maximale du programme", "Velocità massima del programma", "プログラムの最高速度", "程序最大速度", "Velocidade máxima do programa"],
        ["The fastest feed a print program may ask for.", "La velocidad máxima que puede pedir un programa de impresión.", "Höchstes Tempo, das ein Druckprogramm verlangen darf.", "La vitesse maximale qu'un programme d'impression peut demander.", "La velocità massima che un programma di stampa può chiedere.", "印刷プログラムが指定できる最高速度。", "打印程序可要求的最大速度。", "A velocidade máxima que um programa de impressão pode pedir."]),
    "max_findings": (
        ["Most findings listed", "Máximo de hallazgos", "Höchstzahl der Befunde", "Nombre maximal de constats", "Numero massimo di rilievi", "表示する指摘の上限", "最多列出问题数", "Máximo de ocorrências"],
        ["The most findings a report lists.", "Los hallazgos que como mucho lista un informe.", "Höchstzahl der Befunde in einem Bericht.", "Le nombre maximal de constats d'un rapport.", "Il numero massimo di rilievi in un rapporto.", "報告に載せる指摘の最大数。", "报告最多列出的问题数。", "O máximo de ocorrências num relatório."]),
    "max_gcode_lines": (
        ["Most lines of G-code", "Máximo de líneas de G-code", "Höchstzahl G-Code-Zeilen", "Nombre maximal de lignes G-code", "Numero massimo di righe G-code", "G コードの最大行数", "G 代码最大行数", "Máximo de linhas de G-code"],
        ["The most lines a job may make or check.", "Las líneas que como mucho puede generar o comprobar un trabajo.", "Höchstzahl der Zeilen, die ein Auftrag erzeugen oder prüfen darf.", "Le nombre maximal de lignes qu'un travail peut produire ou vérifier.", "Le righe che un lavoro può al massimo produrre o controllare.", "ジョブが生成・検査できる最大行数。", "任务可生成或检查的最大行数。", "O máximo de linhas que um trabalho pode gerar ou verificar."]),
    "max_grid_cells": (
        ["Most cells of the isolation grid", "Máximo de celdas de la rejilla", "Höchstzahl Rasterzellen", "Nombre maximal de cellules de la grille", "Numero massimo di celle della griglia", "絶縁グリッドの最大セル数", "隔离网格最大单元数", "Máximo de células da grelha"],
        ["The most cells of the grid used to compute an isolation.", "Las celdas que como mucho usa la rejilla al calcular un aislamiento.", "Höchstzahl der Rasterzellen für die Isolationsberechnung.", "Cellules maximales de la grille de calcul d'une isolation.", "Celle massime della griglia per calcolare un isolamento.", "絶縁経路の計算に使う最大セル数。", "计算隔离路径所用网格的最大单元数。", "As células máximas da grelha no cálculo de um isolamento."]),
    "max_input_mib": (
        ["Most input of a job", "Entrada máxima de un trabajo", "Größte Auftragseingabe", "Entrée maximale d'un travail", "Ingresso massimo di un lavoro", "ジョブ入力の上限", "任务输入上限", "Entrada máxima de um trabalho"],
        ["The most text a job may bring.", "El texto que como mucho puede traer un trabajo.", "Höchste Textmenge, die ein Auftrag mitbringen darf.", "La quantité maximale de texte d'un travail.", "La quantità massima di testo di un lavoro.", "ジョブが持ち込めるテキストの上限。", "任务可携带的最大文本量。", "O máximo de texto que um trabalho pode trazer."]),
    "max_items": (
        ["Most items", "Máximo de elementos", "Höchstzahl der Elemente", "Nombre maximal d'éléments", "Numero massimo di elementi", "最大項目数", "最大项目数", "Máximo de elementos"],
        ["The most items a job or a project may have.", "Los elementos que como mucho puede tener un trabajo o un proyecto.", "Höchstzahl der Elemente eines Auftrags oder Projekts.", "Le nombre maximal d'éléments d'un travail ou projet.", "Il numero massimo di elementi di un lavoro o progetto.", "ジョブやプロジェクトの最大項目数。", "任务或项目的最大项目数。", "O máximo de elementos de um trabalho ou projeto."]),
    "max_message_kb": (
        ["Largest message read", "Mensaje máximo leído", "Größte gelesene Nachricht", "Message lu maximal", "Messaggio letto massimo", "読み取る最大メッセージ", "读取的最大消息", "Maior mensagem lida"],
        ["Never more than what the server allows.", "Nunca más de lo que permite el servidor.", "Nie mehr, als der Server erlaubt.", "Jamais plus que ce que permet le serveur.", "Mai più di quanto consente il server.", "サーバーの許可を超えることはありません。", "不超过服务器允许的值。", "Nunca mais do que o servidor permite."]),
    "max_placements": (
        ["Most placements of a job", "Máximo de colocaciones", "Höchstzahl Bestückungen", "Nombre maximal de placements", "Numero massimo di posizionamenti", "1ジョブの最大実装数", "单任务最大贴装数", "Máximo de colocações"],
        ["The most placements one job may have.", "Las colocaciones que como mucho tiene un trabajo.", "Höchstzahl der Bestückungen je Auftrag.", "Le nombre maximal de placements par travail.", "Il massimo di posizionamenti per lavoro.", "1ジョブの最大実装点数。", "单个任务的最大贴装点数。", "As colocações máximas de um trabalho."]),
    "max_s": (
        ["S value of full power", "Valor S de potencia máxima", "S-Wert der vollen Leistung", "Valeur S de pleine puissance", "Valore S a piena potenza", "最大出力の S 値", "满功率的 S 值", "Valor S de potência máxima"],
        ["The value of S that the controller takes as full power.", "El valor de S que el controlador toma como potencia máxima.", "S-Wert, den die Steuerung als volle Leistung nimmt.", "La valeur de S que le contrôleur prend pour la pleine puissance.", "Il valore di S che il controller prende come piena potenza.", "コントローラーが最大出力とする S の値。", "控制器视为满功率的 S 值。", "O valor de S que o controlador toma como potência máxima."]),
    "max_safe_z_mm": (
        ["Highest safe height", "Altura segura máxima", "Höchste Sicherheitshöhe", "Hauteur de sécurité maximale", "Altezza di sicurezza massima", "退避高さの上限", "最大安全高度", "Altura segura máxima"],
        ["The highest safe height a job may ask for.", "La altura segura más alta que puede pedir un trabajo.", "Höchste Sicherheitshöhe, die ein Auftrag verlangen darf.", "La hauteur de sécurité maximale demandable.", "La massima altezza di sicurezza chiedibile.", "ジョブが指定できる最大の退避高さ。", "任务可要求的最大安全高度。", "A maior altura segura que um trabalho pode pedir."]),
    "max_spindle_rpm": (
        ["Most spindle turns", "Revoluciones máximas del husillo", "Höchste Spindeldrehzahl", "Vitesse de broche maximale", "Giri massimi del mandrino", "主軸の最高回転数", "主轴最高转速", "Rotações máximas da árvore"],
        ["The most turns a job may ask of the spindle.", "Las revoluciones que como mucho puede pedir un trabajo al husillo.", "Höchste Drehzahl, die ein Auftrag verlangen darf.", "Le régime maximal qu'un travail peut demander.", "I giri massimi che un lavoro può chiedere.", "ジョブが主軸に指定できる最高回転数。", "任务可要求的主轴最高转速。", "As rotações máximas que um trabalho pode pedir."]),
    "min_annular_ring_mm": (
        ["Least copper ring", "Corona de cobre mínima", "Kleinster Restring", "Collerette minimale", "Corona di rame minima", "最小アニュラーリング", "最小焊环", "Coroa de cobre mínima"],
        ["The least ring of copper around a hole.", "El mínimo anillo de cobre alrededor de un agujero.", "Kleinster Kupferring um eine Bohrung.", "La plus petite collerette de cuivre autour d'un trou.", "Il minimo anello di rame attorno a un foro.", "穴の周りの銅箔リングの最小幅。", "孔周围铜环的最小宽度。", "O menor anel de cobre à volta de um furo."]),
    "min_clearance_mm": (
        ["Least gap between pads", "Separación mínima entre pads", "Kleinster Abstand zwischen Pads", "Isolement minimal entre pastilles", "Distanza minima tra piazzole", "パッド間の最小間隔", "焊盘最小间距", "Folga mínima entre pads"],
        ["The least gap between two pads of one layer.", "La mínima separación entre dos pads de una capa.", "Kleinster Abstand zweier Pads einer Lage.", "Le plus petit écart entre deux pastilles d'une couche.", "La minima distanza tra due piazzole di uno strato.", "同じ層の2つのパッドの最小間隔。", "同层两个焊盘之间的最小间距。", "A menor folga entre dois pads de uma camada."]),
    "min_drill_mm": (
        ["Smallest hole", "Agujero mínimo", "Kleinste Bohrung", "Plus petit trou", "Foro minimo", "最小穴径", "最小孔径", "Furo mínimo"],
        ["The smallest hole the maker takes.", "El agujero más pequeño que admite el fabricante.", "Kleinste Bohrung, die der Hersteller annimmt.", "Le plus petit trou accepté par le fabricant.", "Il foro più piccolo accettato dal produttore.", "製造元が受け付ける最小の穴。", "厂家接受的最小孔。", "O menor furo que o fabricante aceita."]),
    "min_edge_mm": (
        ["Least hole to edge distance", "Distancia mínima de agujero al borde", "Kleinster Bohrung-Rand-Abstand", "Distance minimale trou-bord", "Distanza minima foro-bordo", "穴と基板端の最小距離", "孔到板边最小距离", "Distância mínima do furo à borda"],
        ["From the wall of a hole to the edge of the board.", "De la pared de un agujero al borde de la placa.", "Von der Bohrungswand zum Platinenrand.", "De la paroi d'un trou au bord de la carte.", "Dalla parete del foro al bordo della scheda.", "穴の壁から基板端まで。", "孔壁到板边。", "Da parede de um furo à borda da placa."]),
    "min_gap_mm": (
        ["Least gap between copper", "Separación mínima de cobre", "Kleinster Kupferabstand", "Isolement cuivre minimal", "Distanza minima del rame", "銅箔間の最小間隔", "铜箔最小间距", "Folga mínima de cobre"],
        ["The smallest gap between copper.", "La mínima separación entre zonas de cobre.", "Kleinster Abstand zwischen Kupferflächen.", "Le plus petit écart entre cuivres.", "La minima distanza tra parti in rame.", "銅箔同士の最小間隔。", "铜箔之间的最小间距。", "A menor folga entre cobre."]),
    "min_hole_mm": (
        ["Smallest hole", "Agujero mínimo", "Kleinste Bohrung", "Plus petit trou", "Foro minimo", "最小穴径", "最小孔径", "Furo mínimo"],
        ["A hole under this is reported.", "Se avisa de un agujero menor que esto.", "Kleinere Bohrungen werden gemeldet.", "Un trou plus petit est signalé.", "Un foro più piccolo viene segnalato.", "これより小さい穴は指摘されます。", "小于此值的孔会被报告。", "Um furo menor que isto é assinalado."]),
    "min_interval_s": (
        ["Least time between readings", "Tiempo mínimo entre lecturas", "Mindestabstand zwischen Lesungen", "Intervalle minimal entre lectures", "Intervallo minimo tra letture", "読み取りの最小間隔", "读取最小间隔", "Intervalo mínimo entre leituras"],
        ["Never less than what the server allows.", "Nunca menos de lo que permite el servidor.", "Nie weniger, als der Server erlaubt.", "Jamais moins que ce que permet le serveur.", "Mai meno di quanto consente il server.", "サーバーの許可より短くなりません。", "不短于服务器允许的值。", "Nunca menos do que o servidor permite."]),
    "min_temp_c": (
        ["Broken sensor threshold", "Umbral de sensor roto", "Schwelle für defekten Sensor", "Seuil de capteur en panne", "Soglia di sensore guasto", "センサー故障の判定値", "传感器故障阈值", "Limiar de sensor avariado"],
        ["A reading below this is taken as a broken sensor.", "Una lectura por debajo de esto se toma como sensor roto.", "Ein Wert darunter gilt als defekter Sensor.", "Une lecture en dessous est prise pour un capteur en panne.", "Una lettura inferiore indica un sensore guasto.", "これを下回る値はセンサー故障とみなします。", "低于此值视为传感器故障。", "Uma leitura abaixo disto é tida como sensor avariado."]),
    "min_track_mm": (
        ["Narrowest track", "Pista mínima", "Schmalste Leiterbahn", "Piste la plus étroite", "Pista più stretta", "最小パターン幅", "最小线宽", "Pista mais estreita"],
        ["A track narrower than this is reported.", "Se avisa de una pista más estrecha que esto.", "Schmalere Leiterbahnen werden gemeldet.", "Une piste plus étroite est signalée.", "Una pista più stretta viene segnalata.", "これより細いパターンは指摘されます。", "窄于此值的走线会被报告。", "Uma pista mais estreita é assinalada."]),
    "model": (
        ["Printer model", "Modelo de impresora", "Druckermodell", "Modèle d'imprimante", "Modello di stampante", "プリンターの機種", "打印机型号", "Modelo da impressora"],
        ["The profile of the model gives the temperature limits.", "El perfil del modelo da los límites de temperatura.", "Das Modellprofil liefert die Temperaturgrenzen.", "Le profil du modèle donne les limites de température.", "Il profilo del modello fornisce i limiti di temperatura.", "機種プロファイルが温度の上限を決めます。", "型号配置给出温度上限。", "O perfil do modelo dá os limites de temperatura."]),
    "nozzle_max_c": (
        ["Highest nozzle temperature", "Temperatura máxima de la boquilla", "Höchste Düsentemperatur", "Température maximale de la buse", "Temperatura massima dell'ugello", "ノズルの最高温度", "喷嘴最高温度", "Temperatura máxima do bico"],
        ["Never more than what the server allows.", "Nunca más de lo que permite el servidor.", "Nie mehr, als der Server erlaubt.", "Jamais plus que ce que permet le serveur.", "Mai più di quanto consente il server.", "サーバーの許可を超えることはありません。", "不超过服务器允许的值。", "Nunca mais do que o servidor permite."]),
    "over_limit": (
        ["Over the power limit", "Por encima del límite de potencia", "Über der Leistungsgrenze", "Au-delà de la puissance limite", "Oltre il limite di potenza", "出力上限を超えた場合", "超出功率上限时", "Acima do limite de potência"],
        ["reject refuses the job; clamp cuts the power to the limit.", "reject rechaza el trabajo; clamp recorta la potencia al límite.", "reject lehnt ab; clamp kürzt auf die Grenze.", "reject refuse le travail ; clamp ramène à la limite.", "reject rifiuta il lavoro; clamp riduce al limite.", "reject は拒否、clamp は上限に切り詰めます。", "reject 拒绝任务；clamp 将功率限制到上限。", "reject recusa o trabalho; clamp corta a potência ao limite."]),
    "pick_ms": (
        ["Time of a pick", "Tiempo de recogida", "Aufnahmezeit", "Durée d'une prise", "Tempo di prelievo", "吸着時間", "取料时间", "Tempo de recolha"],
        ["How long picking a part takes.", "Cuánto tarda en recoger una pieza.", "Wie lange das Aufnehmen dauert.", "Durée de la prise d'une pièce.", "Quanto dura il prelievo di un pezzo.", "部品を吸着する時間。", "吸取一个元件所需时间。", "Quanto demora a recolher uma peça."]),
    "pin_air_assist_on": (
        ["Pin of the air assist", "Pin del aire", "Pin der Luftunterstützung", "Broche de l'air", "Pin dell'aria", "エアアシストのピン", "吹气引脚", "Pino do ar"],
        ["Letter of the Pn: field that tells the air assist. Empty: it counts as off.", "Letra del campo Pn: que indica el aire. Vacío: cuenta como apagado.", "Buchstabe im Pn:-Feld für die Luft. Leer: gilt als aus.", "Lettre du champ Pn: pour l'air. Vide : compté comme coupé.", "Lettera del campo Pn: per l'aria. Vuoto: conta come spenta.", "エアを示す Pn: 欄の文字。空ならオフ扱い。", "表示吹气的 Pn: 字段字母。留空视为关闭。", "Letra do campo Pn: que indica o ar. Vazio: conta como desligado."]),
    "pin_enclosure_closed": (
        ["Pin of the enclosure", "Pin de la caja", "Pin des Gehäuses", "Broche du capot", "Pin dell'involucro", "筐体のピン", "外罩引脚", "Pino da caixa"],
        ["Letter of the Pn: field that tells the enclosure. Empty: it counts as open.", "Letra del campo Pn: que indica la caja. Vacío: cuenta como abierta.", "Buchstabe im Pn:-Feld für das Gehäuse. Leer: gilt als offen.", "Lettre du champ Pn: pour le capot. Vide : compté comme ouvert.", "Lettera del campo Pn: per l'involucro. Vuoto: conta come aperto.", "筐体を示す Pn: 欄の文字。空なら開扱い。", "表示外罩的 Pn: 字段字母。留空视为打开。", "Letra do campo Pn: que indica a caixa. Vazio: conta como aberta."]),
    "pin_focused": (
        ["Pin of the focus", "Pin del enfoque", "Pin des Fokus", "Broche de mise au point", "Pin del fuoco", "焦点のピン", "对焦引脚", "Pino da focagem"],
        ["Letter of the Pn: field that tells the focus. Empty: it counts as not focused.", "Letra del campo Pn: que indica el enfoque. Vacío: cuenta como sin enfocar.", "Buchstabe im Pn:-Feld für den Fokus. Leer: gilt als unscharf.", "Lettre du champ Pn: pour la mise au point. Vide : compté comme flou.", "Lettera del campo Pn: per il fuoco. Vuoto: conta come non a fuoco.", "焦点を示す Pn: 欄の文字。空なら未調整扱い。", "表示对焦的 Pn: 字段字母。留空视为未对焦。", "Letra do campo Pn: que indica a focagem. Vazio: conta como não focada."]),
    "place_ms": (
        ["Time of a placement", "Tiempo de colocación", "Bestückzeit", "Durée d'une pose", "Tempo di posa", "実装時間", "贴装时间", "Tempo de colocação"],
        ["How long placing a part takes.", "Cuánto tarda en colocar una pieza.", "Wie lange das Setzen dauert.", "Durée de la pose d'une pièce.", "Quanto dura la posa di un pezzo.", "部品を実装する時間。", "放置一个元件所需时间。", "Quanto demora a colocar uma peça."]),
    "poll_ms": (
        ["How often the printer is asked", "Frecuencia de consulta a la impresora", "Abfrageintervall des Druckers", "Fréquence d'interrogation", "Frequenza di interrogazione", "プリンターへの問い合わせ間隔", "打印机查询间隔", "Frequência de consulta à impressora"],
        ["The time between two questions to the printer.", "El tiempo entre dos consultas a la impresora.", "Zeit zwischen zwei Abfragen.", "Le temps entre deux interrogations.", "Il tempo tra due interrogazioni.", "問い合わせの間隔。", "两次查询之间的时间。", "O tempo entre duas consultas à impressora."]),
    "power_limit_pct": (
        ["Most power of a job", "Potencia máxima de un trabajo", "Höchstleistung eines Auftrags", "Puissance maximale d'un travail", "Potenza massima di un lavoro", "ジョブの出力上限", "任务功率上限", "Potência máxima de um trabalho"],
        ["The most power a job may ask for, in percent of full power.", "La potencia máxima que puede pedir un trabajo, en porcentaje de la plena.", "Höchste Leistung eines Auftrags in Prozent der vollen Leistung.", "La puissance maximale d'un travail, en pourcentage de la pleine.", "La potenza massima di un lavoro, in percentuale della piena.", "ジョブが指定できる最大出力（最大出力比）。", "任务可要求的最大功率（满功率百分比）。", "A potência máxima que um trabalho pode pedir, em percentagem da total."]),
    "preheat_default_bed_c": (
        ["Default bed preheat", "Precalentado de cama por defecto", "Standard-Vorheizen Bett", "Préchauffage du plateau par défaut", "Preriscaldo piatto predefinito", "ベッド予熱の既定値", "默认热床预热", "Pré-aquecimento da cama por omissão"],
        ["The bed target of a preheat that names none.", "El objetivo de la cama cuando el precalentado no dice ninguno.", "Bett-Zielwert, wenn das Vorheizen keinen nennt.", "La consigne du plateau si le préchauffage n'en donne pas.", "Il valore del piatto se il preriscaldo non lo indica.", "指定のない予熱で使うベッド温度。", "预热未指定时的热床目标。", "O alvo da cama quando o pré-aquecimento não indica nenhum."]),
    "preheat_default_hotend_c": (
        ["Default hotend preheat", "Precalentado de fusor por defecto", "Standard-Vorheizen Düse", "Préchauffage de la tête par défaut", "Preriscaldo hotend predefinito", "ホットエンド予熱の既定値", "默认喷头预热", "Pré-aquecimento do hotend por omissão"],
        ["The hotend target of a preheat that names none.", "El objetivo del fusor cuando el precalentado no dice ninguno.", "Düsen-Zielwert, wenn das Vorheizen keinen nennt.", "La consigne de la tête si le préchauffage n'en donne pas.", "Il valore dell'hotend se il preriscaldo non lo indica.", "指定のない予熱で使うホットエンド温度。", "预热未指定时的喷头目标。", "O alvo do hotend quando o pré-aquecimento não indica nenhum."]),
    "rapid_mm_min": (
        ["Speed of a rapid move", "Velocidad de movimiento rápido", "Eilganggeschwindigkeit", "Vitesse des déplacements rapides", "Velocità dei rapidi", "早送り速度", "快速移动速度", "Velocidade de movimento rápido"],
        ["Used to estimate the time of a job.", "Se usa para estimar la duración de un trabajo.", "Dient zur Zeitschätzung eines Auftrags.", "Sert à estimer la durée d'un travail.", "Serve a stimare la durata di un lavoro.", "ジョブ時間の見積もりに使います。", "用于估算任务时间。", "Usada para estimar a duração de um trabalho."]),
    "reference_g28": (
        ["Place of G28", "Posición de G28", "Position von G28", "Position de G28", "Posizione di G28", "G28 の位置", "G28 位置", "Posição de G28"],
        ["Where G28 goes, in machine coordinates. Not set: G28 is refused.", "A dónde va G28, en coordenadas de máquina. Sin poner: se rechaza G28.", "Ziel von G28 in Maschinenkoordinaten. Leer: G28 wird abgelehnt.", "Destination de G28 en coordonnées machine. Absent : G28 est refusé.", "Dove va G28 in coordinate macchina. Assente: G28 è rifiutato.", "G28 の移動先（機械座標）。未設定なら G28 は拒否。", "G28 的目标位置（机床坐标）。未设置则拒绝 G28。", "Para onde vai G28, em coordenadas da máquina. Sem valor: G28 é recusado."]),
    "reference_g30": (
        ["Place of G30", "Posición de G30", "Position von G30", "Position de G30", "Posizione di G30", "G30 の位置", "G30 位置", "Posição de G30"],
        ["Where G30 goes, in machine coordinates. Not set: G30 is refused.", "A dónde va G30, en coordenadas de máquina. Sin poner: se rechaza G30.", "Ziel von G30 in Maschinenkoordinaten. Leer: G30 wird abgelehnt.", "Destination de G30 en coordonnées machine. Absent : G30 est refusé.", "Dove va G30 in coordinate macchina. Assente: G30 è rifiutato.", "G30 の移動先（機械座標）。未設定なら G30 は拒否。", "G30 的目标位置（机床坐标）。未设置则拒绝 G30。", "Para onde vai G30, em coordenadas da máquina. Sem valor: G30 é recusado."]),
    "reject_out_of_travel": (
        ["Refuse programs out of travel", "Rechazar programas fuera de recorrido", "Programme außerhalb des Wegs ablehnen", "Refuser hors course", "Rifiuta fuori corsa", "可動範囲外を拒否", "拒绝超行程程序", "Recusar programas fora do curso"],
        ["A program that leaves the travel of the machine is refused.", "Se rechaza un programa que se salga del recorrido.", "Ein Programm, das den Verfahrweg verlässt, wird abgelehnt.", "Un programme qui sort de la course est refusé.", "Un programma che esce dalla corsa è rifiutato.", "可動範囲を出るプログラムは拒否されます。", "超出行程的程序会被拒绝。", "Um programa que saia do curso é recusado."]),
    "require_air_assist": (
        ["Require the air assist", "Exigir el aire", "Luftunterstützung verlangen", "Exiger l'assistance d'air", "Richiedi l'aria", "エアアシスト必須", "要求吹气", "Exigir o ar"],
        ["No job and no test fire while the air assist is off.", "Ningún trabajo ni disparo de prueba con el aire apagado.", "Weder Auftrag noch Testschuss ohne Luft.", "Ni travail ni tir d'essai sans air.", "Nessun lavoro né colpo di prova senza aria.", "エアがオフの間はジョブもテスト照射もしません。", "吹气关闭时不执行任务和试射。", "Nenhum trabalho nem disparo de teste com o ar desligado."]),
    "require_enclosure_closed": (
        ["Require the enclosure closed", "Exigir la caja cerrada", "Geschlossenes Gehäuse verlangen", "Exiger le capot fermé", "Richiedi involucro chiuso", "筐体を閉じること必須", "要求外罩关闭", "Exigir a caixa fechada"],
        ["No job and no test fire while the enclosure is open.", "Ningún trabajo ni disparo de prueba con la caja abierta.", "Weder Auftrag noch Testschuss bei offenem Gehäuse.", "Ni travail ni tir d'essai capot ouvert.", "Nessun lavoro né colpo di prova con l'involucro aperto.", "筐体が開いている間はジョブもテスト照射もしません。", "外罩打开时不执行任务和试射。", "Nenhum trabalho nem disparo de teste com a caixa aberta."]),
    "require_stock": (
        ["Require parts in the feeders", "Exigir piezas en los alimentadores", "Bauteile in den Feedern verlangen", "Exiger le stock des chargeurs", "Richiedi pezzi negli alimentatori", "部品在庫を必須", "要求供料器有料", "Exigir peças nos alimentadores"],
        ["A job is refused when a feeder does not hold enough parts.", "Se rechaza un trabajo si un alimentador no tiene bastantes piezas.", "Ein Auftrag wird abgelehnt, wenn ein Feeder zu wenig Teile hat.", "Un travail est refusé si un chargeur manque de pièces.", "Un lavoro è rifiutato se un alimentatore non ha abbastanza pezzi.", "部品が足りないフィーダーがあるジョブは拒否します。", "供料器元件不足时拒绝任务。", "Um trabalho é recusado se um alimentador não tiver peças suficientes."]),
    "seed": (
        ["Seed of the simulated print", "Semilla de la impresión simulada", "Startwert des simulierten Drucks", "Graine de l'impression simulée", "Seme della stampa simulata", "模擬印刷の乱数シード", "模拟打印种子", "Semente da impressão simulada"],
        ["The same seed gives the same simulated print.", "La misma semilla da la misma impresión simulada.", "Gleicher Startwert ergibt den gleichen Druck.", "La même graine donne la même impression.", "Lo stesso seme dà la stessa stampa.", "同じ値なら同じ模擬印刷になります。", "相同种子产生相同的模拟打印。", "A mesma semente dá a mesma impressão simulada."]),
    "sim_fail_pick_every": (
        ["Simulated pick failure", "Fallo de recogida simulado", "Simulierter Aufnahmefehler", "Échec de prise simulé", "Errore di prelievo simulato", "吸着失敗の模擬", "模拟取料失败", "Falha de recolha simulada"],
        ["The simulator loses the vacuum at every Nth placement. 0: never.", "El simulador pierde el vacío cada N colocaciones. 0: nunca.", "Der Simulator verliert bei jeder N-ten Bestückung das Vakuum. 0: nie.", "Le simulateur perd le vide tous les N placements. 0 : jamais.", "Il simulatore perde il vuoto ogni N posizionamenti. 0: mai.", "N 回ごとに真空が失われます。0 はなし。", "模拟器每 N 次贴装丢失一次真空。0 表示从不。", "O simulador perde o vácuo a cada N colocações. 0: nunca."]),
    "sim_fault": (
        ["Simulated fault", "Fallo simulado", "Simulierter Fehler", "Panne simulée", "Guasto simulato", "模擬する故障", "模拟故障", "Falha simulada"],
        ["Makes the simulator fail, to test what the machine does.", "Hace fallar el simulador para probar qué hace la máquina.", "Lässt den Simulator versagen, um die Reaktion zu testen.", "Fait échouer le simulateur pour tester la réaction.", "Fa fallire il simulatore per provare la reazione.", "動作確認のためシミュレーターに故障を起こさせます。", "使模拟器出错以测试机器反应。", "Faz o simulador falhar, para testar o que a máquina faz."]),
    "sim_rate": (
        ["Speed of the simulator", "Velocidad del simulador", "Simulatorgeschwindigkeit", "Vitesse du simulateur", "Velocità del simulatore", "シミュレーターの速度", "模拟器速度", "Velocidade do simulador"],
        ["Times faster than real time. 0: no waiting.", "Veces más rápido que el tiempo real. 0: sin esperas.", "Faktor gegenüber Echtzeit. 0: ohne Warten.", "Multiple du temps réel. 0 : sans attente.", "Multiplo del tempo reale. 0: senza attese.", "実時間の何倍か。0 は待ちなし。", "相对实时的倍数。0 表示不等待。", "Vezes mais rápido que o tempo real. 0: sem esperas."]),
    "source": (
        ["Source of the messages", "Origen de los mensajes", "Quelle der Nachrichten", "Source des messages", "Origine dei messaggi", "メッセージの取得元", "消息来源", "Origem das mensagens"],
        ["simulated, a capture file, or the real network link, which only reads.", "Simulado, un fichero de captura o la red real, que solo lee.", "Simuliert, Aufzeichnung oder echtes Netz, das nur liest.", "Simulé, fichier de capture ou réseau réel, en lecture seule.", "Simulato, file di cattura o rete reale, in sola lettura.", "模擬、キャプチャ、または読み取り専用の実ネットワーク。", "模拟、抓取记录或只读的真实网络连接。", "Simulado, ficheiro de captura ou a ligação real, que só lê."]),
    "feed_max_mm_min": (
        ["Fastest programmed feed", "Avance máximo de programa", "Höchster Programmvorschub", "Avance maximale de programme", "Avanzamento massimo di programma", "プログラムの最大送り速度", "程序最大进给速度", "Avanço máximo do programa"],
        ["The fastest feed (F) a program may ask of the machine.", "El avance (F) más rápido que puede pedir un programa.", "Schnellster Vorschub (F), den ein Programm verlangen darf.", "L'avance (F) la plus rapide qu'un programme peut demander.", "L'avanzamento (F) più veloce che un programma può chiedere.", "プログラムが指定できる最も速い送り(F)。", "程序可要求的最快进给（F）。", "O avanço (F) mais rápido que um programa pode pedir."]),
    "spindle_max_rpm": (
        ["Most spindle turns", "Revoluciones máximas del husillo", "Höchste Spindeldrehzahl", "Vitesse de broche maximale", "Giri massimi del mandrino", "主軸の最高回転数", "主轴最高转速", "Rotações máximas da árvore"],
        ["The most turns a program may ask of the spindle.", "Las revoluciones que como mucho puede pedir un programa.", "Höchste Drehzahl, die ein Programm verlangen darf.", "Le régime maximal qu'un programme peut demander.", "I giri massimi che un programma può chiedere.", "プログラムが指定できる最高回転数。", "程序可要求的主轴最高转速。", "As rotações máximas que um programa pode pedir."]),
    "step_ms": (
        ["Simulated time per line", "Tiempo simulado por línea", "Simulierte Zeit je Zeile", "Temps simulé par ligne", "Tempo simulato per riga", "1行の模擬時間", "每行模拟时间", "Tempo simulado por linha"],
        ["Time of one line or step in the simulator. 0 ends the job as soon as it runs.", "Tiempo de una línea o paso en el simulador. 0 termina el trabajo en cuanto corre.", "Zeit je Zeile oder Schritt im Simulator. 0 beendet sofort.", "Durée d'une ligne ou étape simulée. 0 termine aussitôt.", "Durata di una riga o passo simulato. 0 termina subito.", "シミュレーターの1行の時間。0 は即時終了。", "模拟器中每行或每步时间。0 表示立即结束。", "Tempo de uma linha ou passo no simulador. 0 termina logo."]),
    "steps": (
        ["Reports of the simulated print", "Informes de la impresión simulada", "Meldungen des simulierten Drucks", "Rapports de l'impression simulée", "Rapporti della stampa simulata", "模擬印刷の報告数", "模拟打印报告数", "Relatórios da impressão simulada"],
        ["How many reports follow the first whole one.", "Cuántos informes siguen al primero completo.", "Wie viele Meldungen auf die erste vollständige folgen.", "Combien de rapports suivent le premier complet.", "Quanti rapporti seguono il primo completo.", "最初の完全な報告に続く数。", "首个完整报告之后的报告数。", "Quantos relatórios seguem o primeiro completo."]),
    "temp_deviation_c": (
        ["Allowed temperature deviation", "Desviación de temperatura admitida", "Erlaubte Temperaturabweichung", "Écart de température toléré", "Scostamento di temperatura ammesso", "許容する温度偏差", "允许的温度偏差", "Desvio de temperatura admitido"],
        ["A heater this far from its target latches the machine.", "Un calefactor así de lejos de su objetivo bloquea la máquina.", "Ein Heizer so weit vom Ziel sperrt die Maschine.", "Un tel écart à la consigne verrouille la machine.", "Un riscaldatore così lontano dal valore blocca la macchina.", "目標からこれだけ外れると機械をロックします。", "偏离目标达此值时机器锁定。", "Um aquecedor tão longe do alvo bloqueia a máquina."]),
    "test_fire_max_pct": (
        ["Most power of a test fire", "Potencia máxima del disparo de prueba", "Höchstleistung des Testschusses", "Puissance maximale du tir d'essai", "Potenza massima del colpo di prova", "テスト照射の出力上限", "试射功率上限", "Potência máxima do disparo de teste"],
        ["In percent of full power.", "En porcentaje de la potencia plena.", "In Prozent der vollen Leistung.", "En pourcentage de la pleine puissance.", "In percentuale della piena potenza.", "最大出力に対する割合。", "以满功率的百分比表示。", "Em percentagem da potência total."]),
    "test_fire_max_s": (
        ["Longest test fire", "Disparo de prueba más largo", "Längster Testschuss", "Tir d'essai le plus long", "Colpo di prova più lungo", "テスト照射の最長時間", "最长试射时间", "Disparo de teste mais longo"],
        ["How long a test fire may last.", "Cuánto puede durar un disparo de prueba.", "Wie lange ein Testschuss dauern darf.", "Durée maximale d'un tir d'essai.", "Quanto può durare un colpo di prova.", "テスト照射の最長時間。", "试射可持续的最长时间。", "Quanto pode durar um disparo de teste."]),
    "tool_table": (
        ["Tool table", "Tabla de herramientas", "Werkzeugtabelle", "Table des outils", "Tabella utensili", "工具テーブル", "刀具表", "Tabela de ferramentas"],
        ["Radius and length by tool number, used by G41, G42 and G43. A tool not listed refuses the program.", "Radio y longitud por número de herramienta, para G41, G42 y G43. Si falta la herramienta se rechaza el programa.", "Radius und Länge je Werkzeugnummer für G41, G42 und G43. Fehlt das Werkzeug, wird abgelehnt.", "Rayon et longueur par numéro d'outil, pour G41, G42 et G43. Outil absent : programme refusé.", "Raggio e lunghezza per numero utensile, per G41, G42 e G43. Utensile assente: programma rifiutato.", "G41・G42・G43 で使う工具番号ごとの半径と長さ。未登録なら拒否。", "按刀号给出半径和长度，用于 G41、G42、G43。缺少刀具则拒绝程序。", "Raio e comprimento por número de ferramenta, para G41, G42 e G43. Ferramenta em falta: programa recusado."]),
    "travel_mm_s": (
        ["Speed of the head", "Velocidad del cabezal", "Kopfgeschwindigkeit", "Vitesse de la tête", "Velocità della testa", "ヘッドの速度", "贴装头速度", "Velocidade da cabeça"],
        ["How fast the head moves.", "A qué velocidad se mueve el cabezal.", "Wie schnell sich der Kopf bewegt.", "La vitesse de déplacement de la tête.", "Quanto veloce si muove la testa.", "ヘッドの移動速度。", "贴装头的移动速度。", "A que velocidade se move a cabeça."]),
    "travel_x_mm": (
        ["Travel of X", "Recorrido de X", "Verfahrweg X", "Course en X", "Corsa X", "X の可動範囲", "X 行程", "Curso de X"],
        ["A move outside 0 to this is refused. Not set: not checked.", "Se rechaza un movimiento fuera de 0 a este valor. Sin poner: no se comprueba.", "Bewegungen außerhalb 0 bis zu diesem Wert werden abgelehnt. Leer: keine Prüfung.", "Un mouvement hors de 0 à cette valeur est refusé. Absent : non vérifié.", "Un movimento fuori da 0 a questo valore è rifiutato. Assente: non controllato.", "0 からこの値の外への移動は拒否。未設定は確認なし。", "超出 0 到此值的移动会被拒绝。未设置则不检查。", "Um movimento fora de 0 a este valor é recusado. Sem valor: não se verifica."]),
    "travel_y_mm": (
        ["Travel of Y", "Recorrido de Y", "Verfahrweg Y", "Course en Y", "Corsa Y", "Y の可動範囲", "Y 行程", "Curso de Y"],
        ["A move outside 0 to this is refused. Not set: not checked.", "Se rechaza un movimiento fuera de 0 a este valor. Sin poner: no se comprueba.", "Bewegungen außerhalb 0 bis zu diesem Wert werden abgelehnt. Leer: keine Prüfung.", "Un mouvement hors de 0 à cette valeur est refusé. Absent : non vérifié.", "Un movimento fuori da 0 a questo valore è rifiutato. Assente: non controllato.", "0 からこの値の外への移動は拒否。未設定は確認なし。", "超出 0 到此值的移动会被拒绝。未设置则不检查。", "Um movimento fora de 0 a este valor é recusado. Sem valor: não se verifica."]),
    "travel_z_mm": (
        ["Travel of Z", "Recorrido de Z", "Verfahrweg Z", "Course en Z", "Corsa Z", "Z の可動範囲", "Z 行程", "Curso de Z"],
        ["A move outside minus to plus this value is refused. Not set: not checked.", "Se rechaza un movimiento fuera de menos a más este valor. Sin poner: no se comprueba.", "Bewegungen außerhalb minus bis plus dieses Werts werden abgelehnt. Leer: keine Prüfung.", "Un mouvement hors de moins à plus cette valeur est refusé. Absent : non vérifié.", "Un movimento fuori da meno a più questo valore è rifiutato. Assente: non controllato.", "この値の±を超える移動は拒否。未設定は確認なし。", "超出正负此值的移动会被拒绝。未设置则不检查。", "Um movimento fora de menos a mais este valor é recusado. Sem valor: não se verifica."]),
    "work_offsets": (
        ["Work systems G55 to G59", "Sistemas de trabajo G55 a G59", "Werkstücksysteme G55 bis G59", "Systèmes de travail G55 à G59", "Sistemi di lavoro G55-G59", "ワーク座標系 G55～G59", "工件坐标系 G55～G59", "Sistemas de trabalho G55 a G59"],
        ["The origin of each system in machine coordinates. A system not set refuses the program.", "El origen de cada sistema en coordenadas de máquina. Un sistema sin poner rechaza el programa.", "Nullpunkt jedes Systems in Maschinenkoordinaten. Fehlt er, wird abgelehnt.", "L'origine de chaque système en coordonnées machine. Système absent : programme refusé.", "L'origine di ogni sistema in coordinate macchina. Sistema assente: programma rifiutato.", "各座標系の原点（機械座標）。未設定の系は拒否。", "各坐标系原点（机床坐标）。未设置的系会拒绝程序。", "A origem de cada sistema em coordenadas da máquina. Um sistema sem valor recusa o programa."]),
    "write": (
        ["Send orders to the printer", "Enviar órdenes a la impresora", "Befehle an den Drucker senden", "Envoyer des ordres à l'imprimante", "Invia ordini alla stampante", "プリンターへの命令送信", "向打印机下达指令", "Enviar ordens à impressora"],
        ["Lets the machine send orders. The server switches must be on too.", "Permite enviar órdenes. Los interruptores del servidor también deben estar encendidos.", "Erlaubt Befehle. Die Schalter des Servers müssen auch an sein.", "Autorise les ordres. Les interrupteurs du serveur doivent aussi être activés.", "Consente gli ordini. Anche gli interruttori del server devono essere accesi.", "命令送信を許可します。サーバー側のスイッチもオンが必要です。", "允许下达指令。服务器开关也须打开。", "Permite enviar ordens. Os interruptores do servidor também têm de estar ligados."]),
}
