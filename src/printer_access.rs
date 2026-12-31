// =============================================================================
// EH3D-SERVER - src/printer_access.rs
// Copyright (C) 2026 JuanenRac (Electro Hobby 3D) <electrohobby3d@gmail.com>
// GPL-3.0-or-later - see LICENSE
// =============================================================================
//! What a printer says, put in plain words for a person who needs it clear (`eh3d.printers.access/1`): one sentence for the state, each alert explained in a few plain
//! words in the language asked for (the eight languages of the programs, the Portuguese of Portugal; no native speaker has reviewed them), how urgent the whole is and
//! what a client may do with it: a `sound` to play (`none`, `soft` or `alarm`), a `speak` text for a voice, and a `large_text` hint. The server plays nothing and speaks
//! nothing: it only says what is worth a sound or a voice, and the clients decide.
//!
//! Everything here is pure and **read-only**: it turns the view of a printer that the list already shows into words. The explanations of the health codes (HMS) of a
//! Bambu printer are general, by the part of the printer the code names and by how serious it is; they never claim a cause, and they send the person to the screen of the
//! printer for the exact message. The numbers of the parts come from public descriptions of the codes and were not checked on a printer.

use serde_json::{json, Value};

/// The name and version of the contract of this document.
pub const CONTRACT: &str = "eh3d.printers.access/1";

/// The languages of the texts, in the order of the tables below.
pub const LANGS: &[&str] = &["en", "es", "de", "fr", "it", "ja", "zh", "pt-PT"];

/// The longest detail of a printer that is repeated (it was cut before, this is a second guard).
const MAX_DETAIL: usize = 128;

/// The place of a language tag in [`LANGS`]: `es`, `es-ES`, `pt`, `pt_PT` and `PT-pt` are read; a tag that is not one of the eight is `None`.
pub fn lang_index(tag: &str) -> Option<usize> {
    let lower = tag.trim().to_ascii_lowercase().replace('_', "-");
    let primary = lower.split('-').next().unwrap_or("");
    LANGS
        .iter()
        .position(|l| l.to_ascii_lowercase().split('-').next() == Some(primary))
}

/// The words of a sentence, in the eight languages.
#[derive(Clone, Copy)]
enum K {
    StUnknown,
    StIdle,
    StPreparing,
    StPrinting,
    StPaused,
    StFinished,
    StFailed,
    StCancelled,
    StError,
    StEmergency,
    NotCurrent,
    NotRead,
    Percent,
    Left,
    UnitHour,
    UnitMin,
    AreaMotion,
    AreaMain,
    AreaAms,
    AreaHead,
    AreaCamera,
    AreaOther,
    AlertFatal,
    AlertError,
    AlertWarning,
    AlertInfo,
    PrintError,
    Firmware,
    Alarm,
}

fn word(k: K, lang: usize) -> &'static str {
    let t: [&str; 8] = match k {
        K::StUnknown => [
            "State unknown",
            "Estado desconocido",
            "Zustand unbekannt",
            "État inconnu",
            "Stato sconosciuto",
            "状態は不明です",
            "状态未知",
            "Estado desconhecido",
        ],
        K::StIdle => [
            "Idle, ready for a job",
            "En reposo, lista para un trabajo",
            "Bereit, wartet auf einen Auftrag",
            "Au repos, prête pour un travail",
            "Inattiva, pronta per un lavoro",
            "待機中、作業の準備ができています",
            "空闲，可以接收任务",
            "Em repouso, pronta para um trabalho",
        ],
        K::StPreparing => [
            "Getting ready to print",
            "Preparando la impresión",
            "Der Druck wird vorbereitet",
            "Préparation de l'impression",
            "Preparazione della stampa",
            "印刷の準備中です",
            "正在准备打印",
            "A preparar a impressão",
        ],
        K::StPrinting => [
            "Printing",
            "Imprimiendo",
            "Druckt",
            "Impression en cours",
            "Stampa in corso",
            "印刷中です",
            "正在打印",
            "A imprimir",
        ],
        K::StPaused => [
            "Print paused",
            "Impresión en pausa",
            "Druck pausiert",
            "Impression en pause",
            "Stampa in pausa",
            "印刷は一時停止中です",
            "打印已暂停",
            "Impressão em pausa",
        ],
        K::StFinished => [
            "Print finished",
            "Impresión terminada",
            "Druck fertig",
            "Impression terminée",
            "Stampa terminata",
            "印刷が終わりました",
            "打印已完成",
            "Impressão terminada",
        ],
        K::StFailed => [
            "The print failed",
            "La impresión ha fallado",
            "Der Druck ist fehlgeschlagen",
            "L'impression a échoué",
            "La stampa è fallita",
            "印刷に失敗しました",
            "打印失败",
            "A impressão falhou",
        ],
        K::StCancelled => [
            "The print was cancelled",
            "La impresión se ha cancelado",
            "Der Druck wurde abgebrochen",
            "L'impression a été annulée",
            "La stampa è stata annullata",
            "印刷は取り消されました",
            "打印已取消",
            "A impressão foi cancelada",
        ],
        K::StError => [
            "The printer reports an error",
            "La impresora indica un error",
            "Der Drucker meldet einen Fehler",
            "L'imprimante signale une erreur",
            "La stampante segnala un errore",
            "プリンターがエラーを報告しています",
            "打印机报告了错误",
            "A impressora indica um erro",
        ],
        K::StEmergency => [
            "Emergency stop",
            "Parada de emergencia",
            "Notstopp",
            "Arrêt d'urgence",
            "Arresto di emergenza",
            "非常停止",
            "紧急停止",
            "Paragem de emergência",
        ],
        K::NotCurrent => [
            "No recent report from the printer: what is known may be out of date",
            "Sin informe reciente de la impresora: lo que se sabe puede estar desactualizado",
            "Kein aktueller Bericht vom Drucker: Die Angaben können veraltet sein",
            "Aucun rapport récent de l'imprimante : ce qu'on sait peut être périmé",
            "Nessun rapporto recente dalla stampante: ciò che si sa potrebbe essere superato",
            "プリンターから最近の報告がありません。情報が古い可能性があります",
            "最近没有收到打印机的报告，已知信息可能已过时",
            "Sem relatório recente da impressora: o que se sabe pode estar desatualizado",
        ],
        K::NotRead => [
            "This printer is not being read",
            "Esta impresora no se está leyendo",
            "Dieser Drucker wird nicht gelesen",
            "Cette imprimante n'est pas lue",
            "Questa stampante non viene letta",
            "このプリンターは読み取られていません",
            "当前没有读取这台打印机",
            "Esta impressora não está a ser lida",
        ],
        K::Percent => [
            "{n} percent done",
            "{n} por ciento hecho",
            "{n} Prozent geschafft",
            "{n} pour cent fait",
            "{n} per cento fatto",
            "{n} パーセント完了",
            "已完成 {n}%",
            "{n} por cento feito",
        ],
        K::Left => [
            "{t} left",
            "faltan {t}",
            "noch {t}",
            "encore {t}",
            "mancano {t}",
            "残り {t}",
            "还剩 {t}",
            "faltam {t}",
        ],
        K::UnitHour => ["h", "h", "Std", "h", "h", "時間", "小时", "h"],
        K::UnitMin => ["min", "min", "Min", "min", "min", "分", "分钟", "min"],
        K::AreaMotion => [
            "the motion control",
            "el control de movimiento",
            "die Bewegungssteuerung",
            "le contrôle des mouvements",
            "il controllo del movimento",
            "動作制御",
            "运动控制",
            "o controlo de movimento",
        ],
        K::AreaMain => [
            "the main board",
            "la placa principal",
            "die Hauptplatine",
            "la carte principale",
            "la scheda principale",
            "メインボード",
            "主板",
            "a placa principal",
        ],
        K::AreaAms => [
            "the filament changer (AMS)",
            "el cambiador de filamento (AMS)",
            "der Filamentwechsler (AMS)",
            "le changeur de filament (AMS)",
            "il cambio filamento (AMS)",
            "フィラメントチェンジャー (AMS)",
            "换料器 (AMS)",
            "o trocador de filamento (AMS)",
        ],
        K::AreaHead => [
            "the print head",
            "el cabezal de impresión",
            "der Druckkopf",
            "la tête d'impression",
            "la testina di stampa",
            "プリントヘッド",
            "打印头",
            "a cabeça de impressão",
        ],
        K::AreaCamera => [
            "the camera system",
            "el sistema de cámara",
            "das Kamerasystem",
            "le système de caméra",
            "il sistema della telecamera",
            "カメラシステム",
            "摄像头系统",
            "o sistema de câmara",
        ],
        K::AreaOther => [
            "a part of the printer",
            "una parte de la impresora",
            "ein Teil des Druckers",
            "une partie de l'imprimante",
            "una parte della stampante",
            "プリンターの一部",
            "打印机的某个部分",
            "uma parte da impressora",
        ],
        K::AlertFatal => [
            "{area} reports a very serious problem. Stop and look at the printer now; its screen gives the exact message.",
            "{area} indica un problema muy grave. Pare y mire la impresora ahora; su pantalla da el mensaje exacto.",
            "{area} meldet ein sehr ernstes Problem. Jetzt anhalten und den Drucker ansehen; sein Bildschirm zeigt die genaue Meldung.",
            "{area} signale un problème très grave. Arrêtez et regardez l'imprimante maintenant ; son écran donne le message exact.",
            "{area} segnala un problema molto grave. Fermarsi e guardare ora la stampante; il suo schermo mostra il messaggio esatto.",
            "{area}で非常に重大な問題が報告されています。今すぐ止めてプリンターを確認してください。画面に正確なメッセージが出ます。",
            "{area}报告了非常严重的问题。请立即停下并查看打印机，屏幕上有确切的提示。",
            "{area} indica um problema muito grave. Pare e olhe para a impressora agora; o ecrã mostra a mensagem exata.",
        ],
        K::AlertError => [
            "{area} reports a problem and the print may have stopped. Look at the printer; its screen gives the exact message.",
            "{area} indica un problema y la impresión puede haberse detenido. Mire la impresora; su pantalla da el mensaje exacto.",
            "{area} meldet ein Problem, der Druck kann angehalten haben. Sehen Sie am Drucker nach; sein Bildschirm zeigt die genaue Meldung.",
            "{area} signale un problème et l'impression a pu s'arrêter. Regardez l'imprimante ; son écran donne le message exact.",
            "{area} segnala un problema e la stampa potrebbe essersi fermata. Guardare la stampante; il suo schermo mostra il messaggio esatto.",
            "{area}で問題が報告されており、印刷が止まった可能性があります。プリンターを確認してください。画面に正確なメッセージが出ます。",
            "{area}报告了问题，打印可能已经停止。请查看打印机，屏幕上有确切的提示。",
            "{area} indica um problema e a impressão pode ter parado. Veja a impressora; o ecrã mostra a mensagem exata.",
        ],
        K::AlertWarning => [
            "{area} gives a warning. The print can go on, but look at the printer when you can.",
            "{area} da un aviso. La impresión puede seguir, pero mire la impresora cuando pueda.",
            "{area} gibt eine Warnung. Der Druck kann weitergehen, sehen Sie aber bald am Drucker nach.",
            "{area} donne un avertissement. L'impression peut continuer, mais regardez l'imprimante dès que possible.",
            "{area} dà un avviso. La stampa può continuare, ma guardare la stampante appena possibile.",
            "{area}から警告が出ています。印刷は続けられますが、時間のあるときにプリンターを確認してください。",
            "{area}发出了警告。打印可以继续，但请尽快查看打印机。",
            "{area} dá um aviso. A impressão pode continuar, mas veja a impressora quando puder.",
        ],
        K::AlertInfo => [
            "{area} has a note for you; it needs no action now.",
            "{area} tiene una nota para usted; no hace falta actuar ahora.",
            "{area} hat einen Hinweis für Sie; jetzt ist nichts zu tun.",
            "{area} a une note pour vous ; aucune action n'est nécessaire maintenant.",
            "{area} ha una nota per lei; non serve fare nulla ora.",
            "{area}からのお知らせです。今すぐの対応は不要です。",
            "{area}有一条提示，现在无需操作。",
            "{area} tem uma nota para si; não é preciso agir agora.",
        ],
        K::PrintError => [
            "The print stopped with an error. Look at the screen of the printer for the exact message.",
            "La impresión se detuvo con un error. Mire la pantalla de la impresora para ver el mensaje exacto.",
            "Der Druck wurde mit einem Fehler angehalten. Die genaue Meldung steht auf dem Bildschirm des Druckers.",
            "L'impression s'est arrêtée avec une erreur. Regardez l'écran de l'imprimante pour le message exact.",
            "La stampa si è fermata con un errore. Guardare lo schermo della stampante per il messaggio esatto.",
            "印刷はエラーで止まりました。正確なメッセージはプリンターの画面で確認してください。",
            "打印因错误而停止。请在打印机屏幕上查看确切的提示。",
            "A impressão parou com um erro. Veja o ecrã da impressora para a mensagem exata.",
        ],
        K::Firmware => [
            "The firmware of the printer reports a problem.",
            "El firmware de la impresora indica un problema.",
            "Die Firmware des Druckers meldet ein Problem.",
            "Le micrologiciel de l'imprimante signale un problème.",
            "Il firmware della stampante segnala un problema.",
            "プリンターのファームウェアが問題を報告しています。",
            "打印机固件报告了问题。",
            "O firmware da impressora indica um problema.",
        ],
        K::Alarm => [
            "Attention:",
            "Atención:",
            "Achtung:",
            "Attention :",
            "Attenzione:",
            "注意：",
            "注意：",
            "Atenção:",
        ],
    };
    t[lang.min(7)]
}

/// How urgent something is, in the order of the words: `none`, `info`, `attention`, `urgent`.
pub const URGENCY: &[&str] = &["none", "info", "attention", "urgent"];

fn sound_of(urgency: usize) -> &'static str {
    match urgency {
        3 => "alarm",
        2 => "soft",
        _ => "none",
    }
}

/// The part of the printer a code of the health list names, from its first group (`HMS_0C00_...`: the high byte is the part). The numbers come from public descriptions of
/// the codes and were not checked on a printer; any other number is "a part of the printer".
fn area(code: &str, lang: usize) -> &'static str {
    let group = code
        .strip_prefix("HMS_")
        .and_then(|rest| rest.split('_').next())
        .and_then(|g| u32::from_str_radix(g, 16).ok());
    let key = match group.map(|g| g >> 8) {
        Some(0x03) => K::AreaMotion,
        Some(0x05) => K::AreaMain,
        Some(0x07) => K::AreaAms,
        Some(0x08) => K::AreaHead,
        Some(0x0C) => K::AreaCamera,
        _ => K::AreaOther,
    };
    word(key, lang)
}

/// Whether a code of the health list is of the most serious kind: the third group of `HMS_AAAA_BBBB_CCCC_DDDD` is 0001 (fatal).
fn fatal(code: &str) -> bool {
    let mut groups = code.strip_prefix("HMS_").unwrap_or("").split('_');
    groups.nth(2).and_then(|g| u32::from_str_radix(g, 16).ok()) == Some(1)
}

fn cut(text: &str) -> String {
    text.chars()
        .filter(|c| !c.is_control())
        .take(MAX_DETAIL)
        .collect()
}

/// One alert explained: its code, how urgent it is, the sound that goes with it and the plain words. `detail` repeats what the printer said in words, when it did.
pub fn explain_alert(alert: &Value, lang: usize) -> Value {
    let source = alert["source"].as_str().unwrap_or("");
    let severity = alert["severity"].as_str().unwrap_or("warning");
    let code = alert["code"].as_str().unwrap_or("");
    let is_fatal = source == "hms" && fatal(code);
    let urgency = match (severity, is_fatal) {
        (_, true) => 3,
        ("error", _) => 3,
        ("info", _) => 1,
        _ => 2,
    };
    let plain = match source {
        "hms" => {
            let key = match (severity, is_fatal) {
                (_, true) => K::AlertFatal,
                ("error", _) => K::AlertError,
                ("info", _) => K::AlertInfo,
                _ => K::AlertWarning,
            };
            word(key, lang).replace("{area}", &capitalise(area(code, lang)))
        }
        "print" => word(K::PrintError, lang).to_string(),
        _ => word(K::Firmware, lang).to_string(),
    };
    json!({
        "source": source,
        "code": code,
        "severity": severity,
        "urgency": URGENCY[urgency],
        "sound": sound_of(urgency),
        "plain": plain,
        "detail": cut(alert["message"].as_str().unwrap_or("")),
    })
}

fn capitalise(text: &str) -> String {
    let mut chars = text.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

/// `1 h 5 min`, `42 min` or `under a minute`, with the units of the language.
fn duration(seconds: u64, lang: usize) -> String {
    let (h, m) = (seconds / 3600, seconds % 3600 / 60);
    let (uh, um) = (word(K::UnitHour, lang), word(K::UnitMin, lang));
    match (h, m) {
        (0, 0) => format!("< 1 {um}"),
        (0, m) => format!("{m} {um}"),
        (h, 0) => format!("{h} {uh}"),
        (h, m) => format!("{h} {uh} {m} {um}"),
    }
}

fn state_key(state: &str) -> K {
    match state {
        "idle" => K::StIdle,
        "preparing" => K::StPreparing,
        "printing" => K::StPrinting,
        "paused" => K::StPaused,
        "finished" => K::StFinished,
        "failed" => K::StFailed,
        "cancelled" => K::StCancelled,
        "error" => K::StError,
        "emergency" => K::StEmergency,
        _ => K::StUnknown,
    }
}

/// The document for one printer: `view` is what `GET /api/v1/printers/{id}` gives (an entry of the list or of a machine), `lang` the place in [`LANGS`].
pub fn access_document(view: &Value, lang: usize) -> Value {
    let lang = lang.min(7);
    let id = view["id"].as_str().unwrap_or("");
    let health = view["health"].as_str().unwrap_or("unknown");
    // only what is current is described as it is; the rest says that it is not
    let current = view["current"].as_bool().unwrap_or(false);
    let status = &view["status"];
    let state = if current {
        status["state"].as_str().unwrap_or("unknown")
    } else {
        "unknown"
    };
    let mut parts: Vec<String> = Vec::new();
    let mut urgency = 0usize;
    if matches!(health, "disabled" | "off") {
        parts.push(word(K::NotRead, lang).to_string());
    } else if !current {
        parts.push(word(K::NotCurrent, lang).to_string());
    } else {
        parts.push(word(state_key(state), lang).to_string());
        if state == "printing" || state == "paused" {
            if let Some(p) = status["progress_pct"].as_f64() {
                parts.push(word(K::Percent, lang).replace("{n}", &format!("{}", p.round())));
            }
            if let Some(r) = status["remaining_s"].as_u64() {
                parts.push(word(K::Left, lang).replace("{t}", &duration(r, lang)));
            }
        }
        urgency = match state {
            "error" | "emergency" => 3,
            "failed" | "cancelled" => 2,
            _ => 0,
        };
    }
    let alerts: Vec<Value> = if current {
        status["alerts"]
            .as_array()
            .map(|list| list.iter().map(|a| explain_alert(a, lang)).collect())
            .unwrap_or_default()
    } else {
        Vec::new()
    };
    for a in &alerts {
        let u = URGENCY
            .iter()
            .position(|w| Some(*w) == a["urgency"].as_str())
            .unwrap_or(0);
        urgency = urgency.max(u);
    }
    let summary = format!("{}.", parts.join(". "));
    // a voice reads the summary and what is urgent, and nothing else
    let mut speak = String::new();
    if urgency >= 2 {
        speak.push_str(word(K::Alarm, lang));
        speak.push(' ');
        speak.push_str(&summary);
        for a in &alerts {
            if matches!(a["urgency"].as_str(), Some("urgent")) {
                speak.push(' ');
                speak.push_str(a["plain"].as_str().unwrap_or(""));
            }
        }
    }
    json!({
        "schema": CONTRACT,
        "read_only": true,
        "printer": id,
        "name": view["name"].as_str().unwrap_or(""),
        "lang": LANGS[lang],
        "state": state,
        "summary": summary,
        "urgency": URGENCY[urgency],
        "sound": sound_of(urgency),
        "speak": speak,
        "large_text": urgency >= 3,
        "alerts": alerts,
        "translations_reviewed": false,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_portuguese_words_are_those_of_portugal() {
        assert_eq!(word(K::AreaHead, 7), "a cabeça de impressão");
    }

    fn printing() -> Value {
        json!({
            "id": "a1", "name": "A1", "health": "online", "current": true,
            "status": {
                "state": "printing", "progress_pct": 41.6, "remaining_s": 4500, "job_name": "box",
                "alerts": [
                    {"source": "hms", "severity": "warning", "code": "HMS_0700_0100_0003_0002", "message": ""},
                ],
            },
        })
    }

    #[test]
    fn the_languages_are_the_eight_and_the_tags_are_read() {
        assert_eq!(LANGS.len(), 8);
        assert_eq!(lang_index("en"), Some(0));
        assert_eq!(lang_index("ES-es"), Some(1));
        assert_eq!(lang_index("pt"), Some(7));
        assert_eq!(lang_index("pt_PT"), Some(7));
        assert_eq!(lang_index("zh-CN"), Some(6));
        assert_eq!(lang_index("ja"), Some(5));
        assert_eq!(lang_index("xx"), None);
        assert_eq!(lang_index(""), None);
    }

    #[test]
    fn every_word_exists_in_every_language_and_keeps_its_places() {
        let all = [
            K::StUnknown,
            K::StIdle,
            K::StPreparing,
            K::StPrinting,
            K::StPaused,
            K::StFinished,
            K::StFailed,
            K::StCancelled,
            K::StError,
            K::StEmergency,
            K::NotCurrent,
            K::NotRead,
            K::Percent,
            K::Left,
            K::UnitHour,
            K::UnitMin,
            K::AreaMotion,
            K::AreaMain,
            K::AreaAms,
            K::AreaHead,
            K::AreaCamera,
            K::AreaOther,
            K::AlertFatal,
            K::AlertError,
            K::AlertWarning,
            K::AlertInfo,
            K::PrintError,
            K::Firmware,
            K::Alarm,
        ];
        for k in all {
            for lang in 0..8 {
                assert!(!word(k, lang).is_empty(), "{lang}");
            }
        }
        for lang in 0..8 {
            assert!(word(K::Percent, lang).contains("{n}"), "{lang}");
            assert!(word(K::Left, lang).contains("{t}"), "{lang}");
            for k in [K::AlertFatal, K::AlertError, K::AlertWarning, K::AlertInfo] {
                assert!(word(k, lang).contains("{area}"), "{lang}");
            }
        }
    }

    #[test]
    fn a_printing_printer_says_its_state_progress_and_time_left() {
        let doc = access_document(&printing(), 0);
        assert_eq!(doc["schema"], CONTRACT);
        assert_eq!(
            doc["summary"],
            "Printing. 42 percent done. 1 h 15 min left."
        );
        assert_eq!(doc["lang"], "en");
        assert_eq!(doc["state"], "printing");
        assert_eq!(doc["read_only"], true);
        assert_eq!(doc["translations_reviewed"], false);
        let es = access_document(&printing(), 1);
        assert_eq!(
            es["summary"],
            "Imprimiendo. 42 por ciento hecho. faltan 1 h 15 min."
        );
    }

    #[test]
    fn a_warning_gets_a_soft_sound_and_names_the_part() {
        let doc = access_document(&printing(), 0);
        assert_eq!(doc["urgency"], "attention");
        assert_eq!(doc["sound"], "soft");
        assert_eq!(doc["large_text"], false);
        let alert = &doc["alerts"][0];
        assert_eq!(alert["code"], "HMS_0700_0100_0003_0002");
        assert!(
            alert["plain"]
                .as_str()
                .unwrap()
                .starts_with("The filament changer (AMS) gives a warning"),
            "{alert}"
        );
        assert!(doc["speak"].as_str().unwrap().starts_with("Attention:"));
    }

    #[test]
    fn a_fatal_code_is_urgent_with_an_alarm_large_text_and_a_voice() {
        let mut view = printing();
        view["status"]["alerts"] = json!([
            {"source": "hms", "severity": "error", "code": "HMS_0C00_0300_0001_0001", "message": ""},
        ]);
        let doc = access_document(&view, 0);
        assert_eq!(doc["urgency"], "urgent");
        assert_eq!(doc["sound"], "alarm");
        assert_eq!(doc["large_text"], true);
        let plain = doc["alerts"][0]["plain"].as_str().unwrap();
        assert!(
            plain.starts_with("The camera system reports a very serious problem"),
            "{plain}"
        );
        assert!(doc["speak"].as_str().unwrap().contains(plain));
    }

    #[test]
    fn a_code_of_an_unknown_part_is_a_part_of_the_printer_and_never_a_made_up_one() {
        for code in ["HMS_FF00_0100_0003_0002", "HMS_ZZZZ", "weird", ""] {
            let a = explain_alert(
                &json!({"source": "hms", "severity": "warning", "code": code, "message": ""}),
                0,
            );
            let plain = a["plain"].as_str().unwrap();
            assert!(
                plain.starts_with("A part of the printer"),
                "{code}: {plain}"
            );
        }
    }

    #[test]
    fn a_stale_or_unread_printer_is_never_described_as_current() {
        let mut view = printing();
        view["current"] = json!(false);
        view["health"] = json!("stale");
        let doc = access_document(&view, 0);
        assert_eq!(doc["state"], "unknown");
        assert!(doc["summary"]
            .as_str()
            .unwrap()
            .starts_with("No recent report"));
        assert_eq!(doc["alerts"].as_array().unwrap().len(), 0);
        assert_eq!(doc["urgency"], "none");
        assert_eq!(doc["speak"], "");
        view["health"] = json!("off");
        let doc = access_document(&view, 0);
        assert_eq!(doc["summary"], "This printer is not being read.");
    }

    #[test]
    fn the_states_of_failure_raise_the_urgency() {
        for (state, urgency) in [
            ("idle", "none"),
            ("finished", "none"),
            ("failed", "attention"),
            ("cancelled", "attention"),
            ("error", "urgent"),
            ("emergency", "urgent"),
        ] {
            let view = json!({"id": "x", "health": "online", "current": true, "status": {"state": state, "alerts": []}});
            let doc = access_document(&view, 0);
            assert_eq!(doc["urgency"], urgency, "{state}");
        }
    }

    #[test]
    fn a_print_error_and_a_firmware_alert_have_their_own_words_and_a_detail_is_cut() {
        let long = "x".repeat(500);
        let p = explain_alert(
            &json!({"source": "print", "severity": "error", "code": "0300_4001", "message": ""}),
            0,
        );
        assert!(p["plain"]
            .as_str()
            .unwrap()
            .starts_with("The print stopped"));
        assert_eq!(p["urgency"], "urgent");
        let f = explain_alert(
            &json!({"source": "firmware", "severity": "error", "code": "klipper", "message": long}),
            2,
        );
        assert!(f["plain"].as_str().unwrap().contains("Firmware"));
        assert_eq!(f["detail"].as_str().unwrap().chars().count(), MAX_DETAIL);
    }

    #[test]
    fn an_empty_or_odd_view_gives_a_document_without_panicking() {
        for view in [
            json!({}),
            json!(null),
            json!([1]),
            json!({"status": 5, "current": "yes"}),
        ] {
            for lang in 0..9 {
                let doc = access_document(&view, lang);
                assert_eq!(doc["schema"], CONTRACT);
                assert_eq!(doc["urgency"], "none");
            }
        }
    }

    #[test]
    fn the_durations_use_the_units_of_the_language() {
        assert_eq!(duration(0, 0), "< 1 min");
        assert_eq!(duration(59, 0), "< 1 min");
        assert_eq!(duration(120, 0), "2 min");
        assert_eq!(duration(7200, 2), "2 Std");
        assert_eq!(duration(3900, 5), "1 時間 5 分");
        assert_eq!(duration(3900, 6), "1 小时 5 分钟");
    }
}
