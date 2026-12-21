//! Spelling: checks text cells against an embedded Portuguese fallback plus dictionaries installed
//! by the operating system and the user dictionary kept in the engine preferences.

use std::collections::{HashMap, HashSet};
use std::sync::OnceLock;

use gridcraft_core::{RangeRef, Value};
use serde_json::{Value as Json, json};
use unicode_normalization::UnicodeNormalization;

use super::{CommandSpec, EngineError, Result, Session, bad, bool_param, cell_param, cmd, has_doc, ok, str_param, target_range, target_sheet};

// A small offline fallback keeps the checker useful on clean Windows/Linux installations. A
// system Hunspell or Windows custom dictionary, when present, is loaded in addition to this list.
const BUILTIN_PT_BR: &str = "
a à ainda agora algo algumas alguns antes ao aos após aquela aquele aquelas aqueles aqui assim até bem cada casa com como contra da das de dela delas dele deles depois do dos e é ela elas ele eles em enquanto entre era essa essas esse esses esta está estão estas este estes eu foi foram for forma há isso isso já mais mas me mesma mesmo meu meus minha minhas muito na não nas nem no nos nossa nossas nosso nossos nós numa num ou para pela pelas pelo pelos por porque quando que quem se se sua suas seu seus sem sobre também te tem têm tenho toda todas todo todos um uma umas uns vai você vocês
aba abaixo abrir acima ação adicionar ano anos arquivo área as assumir atualizar automático antes aplicativo botão buscar campo caixa caminho célula células chave coluna colunas comentário copiar corrigir criar dado dados data direita documento dois edição erro erros esquerda entrada entre escrever estado exemplo explorar folha fórmula fonte gráfico gráficos grande imagem importar inserir intervalo janelas lado lista localizar linha linhas macro mensagem modelo nome novo nova número números objeto opção opções página páginas palavra palavras painel parte pasta planilha planilhas ponto posição primeiro primeira próximos próprio própria quando referência regra relatório salvar seleção selecionar sem série sistema sobre tabela tabelas texto título total trabalhar usuário valor valores verificar versão vista visualizar
abril agosto dezembro fevereiro janeiro julho junho março maio novembro outubro setembro segunda segundo terceiro terceira quatro cinco seis sete oito nove dez mil milhões
português portuguesa português brasileiro brasil ortografia dicionário sinônimo sugestão sugestões
";

pub fn specs() -> Vec<CommandSpec> {
    vec![
        cmd!(query "review.spelling", "Spelling", ["Review", "Proofing"], Some("F7"), "{range?, sheet?} → misspelled words with cells and suggestions", has_doc, spelling),
        cmd!(noundo "review.addToDictionary", "Add to Dictionary", [], None, "{word}", has_doc, add_word),
        cmd!("review.changeSpelling", "Change", [], None, "{cell, word, to, all?: bool}", has_doc, change),
        cmd!(query "review.thesaurus", "Thesaurus", ["Review", "Proofing"], None, "{word} → related words (words sharing the stem in the dictionary)", has_doc, thesaurus),
    ]
}

fn dictionary() -> &'static HashSet<String> {
    static DICT: OnceLock<HashSet<String>> = OnceLock::new();
    DICT.get_or_init(|| {
        let mut set: HashSet<String> = BUILTIN_PT_BR.split_whitespace().map(str::to_lowercase).collect();
        for (line, w) in include_str!("../../data/pt_BR.dic").lines().enumerate() {
            if line == 0 && w.trim().parse::<usize>().is_ok() {
                continue;
            }
            let word = w.split_whitespace().next().unwrap_or("").split('/').next().unwrap_or("").trim();
            if !word.is_empty() {
                set.insert(word.to_lowercase());
            }
        }
        #[cfg(not(target_arch = "wasm32"))]
        {
            let mut paths = vec![
                "/usr/share/dict/words".to_owned(),
                "/usr/share/dict/american-english".to_owned(),
                "/usr/share/dict/british-english".to_owned(),
                "/usr/share/hunspell/pt_BR.dic".to_owned(),
                "/usr/share/myspell/dicts/pt_BR.dic".to_owned(),
                "/usr/share/hunspell/pt_PT.dic".to_owned(),
            ];
            if let Ok(appdata) = std::env::var("APPDATA") {
                paths.push(format!("{appdata}/Microsoft/Spelling/pt-BR/default.dic"));
                paths.push(format!("{appdata}/Microsoft/Spelling/pt_PT/default.dic"));
            }
            if let Ok(localappdata) = std::env::var("LOCALAPPDATA") {
                paths.push(format!("{localappdata}/Microsoft/Spelling/pt-BR/default.dic"));
                paths.push(format!("{localappdata}/Microsoft/Spelling/pt_PT/default.dic"));
            }
            for path in paths {
                let text = std::fs::read(path).ok().and_then(|bytes| {
                    if let Some(le) = bytes.strip_prefix(&[0xFF, 0xFE]) {
                        String::from_utf16(&le.chunks_exact(2).map(|c| u16::from_le_bytes([c[0], c[1]])).collect::<Vec<_>>()).ok()
                    } else {
                        String::from_utf8(bytes).ok()
                    }
                });
                if let Some(text) = text {
                    for (line, w) in text.lines().enumerate().take(2_000_000) {
                        // Hunspell dictionaries start with a word count and may append affixes
                        // after `/`; Windows custom dictionaries are one plain word per line.
                        if line == 0 && w.trim().parse::<usize>().is_ok() {
                            continue;
                        }
                        let word = w.split_whitespace().next().unwrap_or("").split('/').next().unwrap_or("").trim();
                        if !word.is_empty() {
                            set.insert(word.to_lowercase());
                        }
                    }
                }
            }
        }
        set
    })
}

fn known(s: &Session, w: &str) -> bool {
    let l = w.to_lowercase();
    let dict = dictionary();
    if dict.contains(&l) || s.prefs.user_dictionary.iter().any(|u| u.to_lowercase() == l) {
        return true;
    }
    // Common Portuguese inflections represented by the bundled Hunspell rules. Keep
    // stem-preserving suffixes separate from gender/verb transformations: accepting every
    // final vowel would make words such as `casaa` look valid merely because `casa` exists.
    for plural in ["\u{f5}es", "\u{e3}es", "\u{e3}os"] {
        if let Some(stem) = l.strip_suffix(plural)
            && dict.contains(&format!("{stem}\u{e3}o"))
            && ["\u{f5}es", "\u{e3}es", "\u{e3}os"].into_iter().find(|candidate| dict.contains(&format!("{stem}{candidate}"))) == Some(plural)
        {
            return true;
        }
    }
    for suf in [
        "mente", "inhos", "inhas", "inho", "inha", "ando", "endo", "indo", "ariam", "eriam", "iriam", "assem", "essem", "issem", "avam", "evam",
        "ivam", "ados", "idas", "idos", "adas", "amos", "emos", "imos", "aram", "eram", "iram", "ou", "ei", "em", "am", "es", "as", "os", "s",
    ] {
        if let Some(stem) = l.strip_suffix(suf)
            && stem.chars().count() > 2
            && dict.contains(stem)
        {
            return true;
        }
    }
    // Productive gender/number changes: only accept a changed stem whose source form
    // has the complementary ending (bonito -> bonita, but not casa -> casaa).
    for (suffix, sources) in [("a", &["o", "e"][..]), ("o", &["a", "e"][..]), ("e", &["a", "o"][..])] {
        if let Some(stem) = l.strip_suffix(suffix)
            && stem.chars().count() > 2
            && sources.iter().any(|source| dict.contains(&format!("{stem}{source}")))
        {
            return true;
        }
    }
    // English rules remain useful for mixed-language workbooks.
    for suf in ["ed", "ing", "ly", "er", "ers", "'s"] {
        if let Some(stem) = l.strip_suffix(suf)
            && stem.len() > 2
            && (dict.contains(stem) || dict.contains(&format!("{stem}e")))
        {
            return true;
        }
    }
    if let Some(stem) = l.strip_suffix("ies")
        && dict.contains(&format!("{stem}y"))
    {
        return true;
    }
    false
}

/// Longest word we generate suggestions for. Candidate text grows with the square of the word length, so longer
/// tokens (no real word is this long) get no suggestions instead of an unbounded allocation.
const MAX_SUGGEST_LEN: usize = 64;

fn edits1(w: &str) -> Vec<String> {
    if w.chars().count() > MAX_SUGGEST_LEN {
        return Vec::new();
    }
    let chars: Vec<char> = w.chars().collect();
    let mut out = Vec::new();
    let letters = "abcdefghijklmnopqrstuvwxyzáàâãéêíóôõúüç";
    for i in 0..=chars.len() {
        if i < chars.len() {
            let mut d = chars.clone();
            d.remove(i);
            out.push(d.iter().collect());
            if i + 1 < chars.len() {
                let mut t = chars.clone();
                t.swap(i, i + 1);
                out.push(t.iter().collect());
            }
            for c in letters.chars() {
                let mut r = chars.clone();
                r[i] = c;
                out.push(r.iter().collect());
            }
        }
        for c in letters.chars() {
            let mut ins = chars.clone();
            ins.insert(i, c);
            out.push(ins.iter().collect());
        }
    }
    out
}

/// Return a bounded Damerau-Levenshtein distance.  The old checker only generated
/// one-edit candidates, which made ordinary Portuguese mistakes such as missing
/// two accents or transposing two letters produce no useful suggestion.
fn distance_at_most(a: &str, b: &str, limit: usize) -> Option<usize> {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    if a.len().abs_diff(b.len()) > limit {
        return None;
    }
    let mut previous: Vec<usize> = (0..=b.len()).collect();
    let mut previous_previous = Vec::new();
    for (i, &ca) in a.iter().enumerate() {
        let mut current = vec![i + 1; b.len() + 1];
        for (j, &cb) in b.iter().enumerate() {
            let substitution = previous[j] + usize::from(ca != cb);
            current[j + 1] = (previous[j + 1] + 1).min(current[j] + 1).min(substitution);
            if i > 0 && j > 0 && ca == b[j - 1] && a[i - 1] == cb {
                current[j + 1] = current[j + 1].min(previous_previous[j - 1] + 1);
            }
        }
        if current.iter().copied().min().unwrap_or(limit + 1) > limit {
            return None;
        }
        previous_previous = std::mem::replace(&mut previous, current);
    }
    previous.last().copied().filter(|&d| d <= limit)
}

fn fold_initial(c: char) -> char {
    match c {
        '\u{e1}' | '\u{e0}' | '\u{e2}' | '\u{e3}' | '\u{e4}' => 'a',
        '\u{e9}' | '\u{e8}' | '\u{ea}' | '\u{eb}' => 'e',
        '\u{ed}' | '\u{ec}' | '\u{ee}' | '\u{ef}' => 'i',
        '\u{f3}' | '\u{f2}' | '\u{f4}' | '\u{f5}' | '\u{f6}' => 'o',
        '\u{fa}' | '\u{f9}' | '\u{fb}' | '\u{fc}' => 'u',
        '\u{e7}' => 'c',
        other => other,
    }
}

fn suggestion_buckets() -> &'static HashMap<(usize, char), Vec<&'static str>> {
    static BUCKETS: OnceLock<HashMap<(usize, char), Vec<&'static str>>> = OnceLock::new();
    BUCKETS.get_or_init(|| {
        let mut buckets = HashMap::new();
        for word in dictionary().iter() {
            let Some(first) = word.chars().next().map(fold_initial) else { continue };
            if !word.chars().all(char::is_alphabetic) {
                continue;
            }
            buckets.entry((word.chars().count(), first)).or_insert_with(Vec::new).push(word.as_str());
        }
        for words in buckets.values_mut() {
            words.sort_unstable();
        }
        buckets
    })
}

fn suggestions(w: &str) -> Vec<String> {
    let dict = dictionary();
    let l = w.to_lowercase();
    let length = l.chars().count();
    if length > MAX_SUGGEST_LEN {
        return Vec::new();
    }
    let prefix: String = l.chars().take(2).collect();
    let first = l.chars().next().map(fold_initial);
    let mut ranked: Vec<(usize, usize, String)> = Vec::new();

    // Keep the fast one-edit path, then search the real dictionary for distance
    // two.  Searching only words of a plausible length avoids unrelated words
    // while still fixing common omitted accents and double typos.
    let mut candidates: HashSet<String> = edits1(&l).into_iter().filter(|c| dict.contains(c)).collect();
    if let Some(first) = first {
        let buckets = suggestion_buckets();
        for candidate_len in length.saturating_sub(2)..=length.saturating_add(2) {
            if let Some(bucket) = buckets.get(&(candidate_len, first)) {
                for &candidate in bucket {
                    if candidate.starts_with(&prefix) || candidate.chars().next().map(fold_initial) == Some(first) {
                        candidates.insert(candidate.to_owned());
                    }
                }
            }
        }
    }
    for candidate in candidates {
        let Some(distance) = distance_at_most(&l, &candidate, 2) else { continue };
        // Prefer words sharing the beginning and candidates with fewer accents
        // only as a final tie-breaker; edit distance remains authoritative.
        let prefix_penalty = usize::from(!candidate.starts_with(&prefix) && first != candidate.chars().next().map(fold_initial));
        ranked.push((distance, prefix_penalty, candidate));
    }
    ranked.sort_by(|a, b| a.cmp(b));
    let mut out: Vec<String> = ranked.into_iter().map(|(_, _, word)| word).collect();
    out.dedup();
    out.truncate(6);
    // Keep the original capitalisation.
    let cap = w.chars().next().is_some_and(char::is_uppercase);
    out.into_iter()
        .map(|s| {
            if cap {
                let mut c = s.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or(s)
            } else {
                s
            }
        })
        .collect()
}

fn spelling(s: &mut Session, p: &Json) -> Result<Json> {
    let si = target_sheet(s, p)?;
    let d = s.doc()?;
    let sh = d.wb.sheet(si).ok_or(EngineError::NoDocument)?;
    let scope = match str_param(p, "range") {
        Some(_) => target_range(s, p)?,
        None => sh.used_range().unwrap_or(RangeRef::cell(d.selection.active)),
    };
    let mut issues = Vec::new();
    for (c, cell) in sh.cells.iter_range(scope) {
        if cell.formula.is_some() {
            continue;
        }
        let Value::Text(t) = &cell.value else { continue };
        let normalized = t.nfkc().collect::<String>();
        for raw in normalized.split_whitespace() {
            let compound = raw.trim_matches(|ch: char| !ch.is_alphabetic() && ch != '-' && ch != '\'');
            if compound.contains('-') && known(s, compound) {
                continue;
            }
            for w in raw.split(|ch: char| !(ch.is_alphabetic() || ch == '\'')) {
                let w = w.trim_matches('\'');
                if w.chars().count() < 2 || w.chars().all(char::is_uppercase) {
                    continue;
                }
                if !known(s, w) {
                    issues.push(json!({"cell": c.a1(), "word": w, "suggestions": suggestions(w)}));
                }
            }
        }
        if issues.len() >= 500 {
            break;
        }
    }
    Ok(json!({"issues": issues, "done": issues.is_empty()}))
}

fn add_word(s: &mut Session, p: &Json) -> Result<Json> {
    let w = str_param(p, "word").ok_or_else(|| bad("review.addToDictionary", "missing `word`"))?.to_string();
    if !s.prefs.user_dictionary.iter().any(|u| u.to_lowercase() == w.to_lowercase()) {
        s.prefs.user_dictionary.push(w);
    }
    ok()
}

fn change(s: &mut Session, p: &Json) -> Result<Json> {
    let word = str_param(p, "word").ok_or_else(|| bad("review.changeSpelling", "missing `word`"))?.to_string();
    let to = str_param(p, "to").ok_or_else(|| bad("review.changeSpelling", "missing `to`"))?.to_string();
    if bool_param(p, "all").unwrap_or(false) {
        return s.execute("edit.replace", json!({"what": word, "with": to, "matchCase": true, "all": true}));
    }
    let c = cell_param(s, p, "cell")?.ok_or_else(|| bad("review.changeSpelling", "missing `cell`"))?;
    let text = s.doc()?.wb.active().and_then(|sh| sh.cell(c)).map(|x| x.input_text()).unwrap_or_default();
    s.execute("cell.set", json!({"cell": c.a1(), "input": text.replacen(&word, &to, 1)}))
}

fn thesaurus(_: &mut Session, p: &Json) -> Result<Json> {
    let w = str_param(p, "word").unwrap_or("").to_lowercase();
    if w.len() < 3 {
        return Ok(json!([]));
    }
    let stem: String = w.chars().take(w.chars().count().saturating_sub(2).max(3)).collect();
    let mut related: Vec<&String> = dictionary().iter().filter(|d| d.starts_with(&stem) && **d != w && d.len() <= w.len() + 4).collect();
    related.sort();
    related.truncate(20);
    Ok(json!(related))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn edits1_is_capped_for_very_long_words() {
        assert!(!edits1("helo").is_empty());
        assert!(!edits1(&"a".repeat(MAX_SUGGEST_LEN)).is_empty());
        assert!(edits1(&"a".repeat(MAX_SUGGEST_LEN + 1)).is_empty());
        assert!(edits1(&"a".repeat(1_000_000)).is_empty());
    }

    #[test]
    fn distance_handles_accents_and_transpositions() {
        assert_eq!(distance_at_most("voce", "você", 1), Some(1));
        assert_eq!(distance_at_most("csaa", "casa", 1), Some(1));
        assert_eq!(distance_at_most("abc", "xyz", 2), None);
    }

    #[test]
    fn portuguese_suggestions_include_accented_words() {
        assert!(suggestions("voce").iter().any(|word| word == "você"));
    }
}
