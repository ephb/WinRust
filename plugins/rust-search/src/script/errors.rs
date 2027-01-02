//! A script error in words: the line, and for a typo the function that was probably meant.
use super::*;

/// Every name a script can call: for "did you mean" in errors.
const API: &[&str] = &[
    "open", "say", "now", "time", "today", "setting", "save", "load", "copy", "paste", "windows", "active", "focus", "close", "minimize", "maximize", "restore", "snap", "move", "cpu", "ram", "battery", "play_pause", "next_track", "previous_track", "volume_up", "volume_down", "mute", "keys", "type", "fetch", "hotkey", "command", "every", "at", "on", "widget", "search", "expand", "print", "parse_json", "to_json",
];

fn distance(a: &str, b: &str) -> usize {
    let (a, b): (Vec<char>, Vec<char>) = (a.chars().collect(), b.chars().collect());
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.iter().enumerate() {
        let mut cur = vec![i + 1];
        for (j, cb) in b.iter().enumerate() {
            cur.push((prev[j] + usize::from(ca != cb)).min(prev[j + 1] + 1).min(cur[j] + 1));
        }
        prev = cur;
    }
    prev[b.len()]
}

/// An error in words: "line 4: unknown function `cpy` — did you mean `copy`?".
pub fn friendly(e: &EvalAltResult) -> String {
    let pos = e.position();
    let line = pos.line().map(|l| tf!("строка {l}: ", "line {l}: ", ja: "{l} 行目: ", pt: "linha {l}: ", zh: "第 {l} 行：", es: "línea {l}:", de: "Zeile {l}: ", fr: "ligne {l} : ", tr: "satır {l}: ", tw: "第 {l} 行：", uk: "рядок {l}: ")).unwrap_or_default();
    let msg = match e {
        EvalAltResult::ErrorFunctionNotFound(sig, _) => {
            let name = sig.split([' ', '(']).next().unwrap_or(sig).to_string();
            let near = API.iter().map(|a| (distance(a, &name), *a)).min().filter(|(d, _)| *d <= 2 && *d > 0).map(|(_, a)| a);
            match near {
                Some(a) => tf!("неизвестная функция `{name}` — может быть, `{a}`?", "unknown function `{name}` — did you mean `{a}`?", ja: "不明な関数 `{name}` — `{a}` のことですか?", pt: "função desconhecida `{name}` — você quis dizer `{a}`?", zh: "未知函数 `{name}`——是不是 `{a}`？", es: "función desconocida `{name}`: ¿quisiste decir `{a}`?", de: "unbekannte Funktion `{name}` — meinten Sie `{a}`?", fr: "fonction inconnue `{name}` — vouliez-vous dire `{a}` ?", tr: "`{name}` işlevi bilinmiyor; `{a}` demek istemiş olabilir misin?", tw: "未知函式 `{name}`——您是指 `{a}` 嗎？", uk: "невідома функція `{name}` — можливо, `{a}`?"),
                None if API.contains(&name.as_str()) => tf!("`{name}` вызвана с неподходящими аргументами", "`{name}` was called with the wrong arguments", ja: "`{name}` の引数が正しくありません", pt: "`{name}` foi chamada com argumentos errados", zh: "`{name}` 的参数不对", es: "`{name}` se llamó con argumentos incorrectos", de: "`{name}` wurde mit falschen Argumenten aufgerufen", fr: "`{name}` a été appelée avec des arguments incorrects", tr: "`{name}` yanlış parametrelerle çağrıldı", tw: "呼叫 `{name}` 的參數錯誤", uk: "`{name}` викликано з невідповідними аргументами"),
                None => tf!("неизвестная функция `{name}`", "unknown function `{name}`", ja: "不明な関数 `{name}`", pt: "função desconhecida `{name}`", zh: "未知函数 `{name}`", es: "función desconocida `{name}`", de: "unbekannte Funktion `{name}`", fr: "fonction inconnue `{name}`", tr: "`{name}` işlevi bilinmiyor", tw: "未知函式 `{name}`", uk: "невідома функція `{name}`"),
            }
        }
        EvalAltResult::ErrorVariableNotFound(v, _) => tf!("неизвестная переменная `{v}`", "unknown variable `{v}`", ja: "不明な変数 `{v}`", pt: "variável desconhecida `{v}`", zh: "未知变量 `{v}`", es: "variable desconocida `{v}`", de: "unbekannte Variable `{v}`", fr: "variable inconnue `{v}`", tr: "`{v}` değişkeni bilinmiyor", tw: "未知變數 `{v}`", uk: "невідома змінна `{v}`"),
        EvalAltResult::ErrorTooManyOperations(_) => t!("мод работает слишком долго (бесконечный цикл?) и остановлен", "the mod ran too long (an endless loop?) and was stopped", ja: "MOD の実行が長すぎるため停止しました (無限ループ?)", pt: "o mod rodou tempo demais (um loop infinito?) e foi parado", zh: "模组运行太久（死循环？），已停止", es: "el mod tardó demasiado (¿un bucle infinito?) y se detuvo", de: "Der Mod lief zu lange (Endlosschleife?) und wurde angehalten", fr: "le mod a pris trop de temps (boucle infinie ?) et a été interrompu", tr: "Mod çok uzun çalıştı (sonsuz döngü mü?) ve durduruldu", tw: "模組執行過久（無窮迴圈？），已停止執行", uk: "мод працює занадто довго (нескінченний цикл?) і його зупинено").to_string(),
        EvalAltResult::ErrorRuntime(v, _) => v.to_string(),
        EvalAltResult::ErrorInFunctionCall(_, _, inner, _) => return friendly(inner),
        EvalAltResult::ErrorParsing(p, _) => tf!("ошибка в записи: {p}", "syntax error: {p}", ja: "構文エラー: {p}", pt: "erro de sintaxe: {p}", zh: "语法错误：{p}", es: "error de sintaxis: {p}", de: "Syntaxfehler: {p}", fr: "erreur de syntaxe : {p}", tr: "Sözdizimi hatası: {p}", tw: "語法錯誤：{p}", uk: "помилка синтаксису: {p}"),
        other => {
            let s = other.to_string();
            s.split(" (line ").next().unwrap_or(&s).to_string()
        }
    };
    format!("{line}{msg}")
}

