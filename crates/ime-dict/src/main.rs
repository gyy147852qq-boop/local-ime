//! 词典构建工具：读取 `data/raw/luna_pinyin.dict.yaml` 与 `data/raw/jieba_dict.txt`，
//! 合并、推导拼音、过滤，写出 `data/lexicon.bin`。
//!
//! 做法：
//! - 单字/词的「主读音」由 `pinyin` crate（短语级多音字表）给出，避免明月词典单字权重失真；
//! - jieba 词频提供语料词频；
//! - 明月词典补充多音字备选读音（低权重）与繁体过滤；
//! - 最终把词频换算成对数概率 `ln(freq) - ln(total)`，供整句解码直接相加。
//!
//! 用法：
//!   ime-dict [--raw data/raw] [--out data]

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::process::ExitCode;

use ime_core::format::{write_lexicon, RawEntry};
use pinyin::ToPinyin;

fn is_cjk_word(s: &str) -> bool {
    let mut n = 0usize;
    for ch in s.chars() {
        let ok = ('\u{4E00}'..='\u{9FFF}').contains(&ch) || ch == '〇';
        if !ok {
            return false;
        }
        n += 1;
    }
    (1..=8).contains(&n)
}

fn valid_syllable(s: &str) -> bool {
    !s.is_empty() && s.len() <= 6 && s.bytes().all(|b| b.is_ascii_lowercase())
}

fn normalize_syllable(s: &str) -> String {
    s.to_ascii_lowercase().replace('ü', "v").replace("u:", "v")
}

/// 用短语级拼音表推导整个词的读音（每个字一个音节）。
fn derive_pinyin(word: &str) -> Option<Vec<String>> {
    let mut out = Vec::with_capacity(word.chars().count());
    for ch in word.chars() {
        let p = ch.to_pinyin()?;
        let syl = normalize_syllable(p.plain());
        if !valid_syllable(&syl) {
            return None;
        }
        out.push(syl);
    }
    if out.is_empty() {
        None
    } else {
        Some(out)
    }
}

struct LunaEntry {
    word: String,
    pinyin: Vec<String>,
    weight: f32,
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("ime-dict 失败：{e}");
            ExitCode::FAILURE
        }
    }
}

fn run() -> Result<(), String> {
    let mut raw = PathBuf::from("data/raw");
    let mut out = PathBuf::from("data");
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--raw" => {
                i += 1;
                raw = PathBuf::from(args.get(i).ok_or("--raw 缺少参数")?);
            }
            "--out" => {
                i += 1;
                out = PathBuf::from(args.get(i).ok_or("--out 缺少参数")?);
            }
            other => return Err(format!("未知参数 {other}")),
        }
        i += 1;
    }
    std::fs::create_dir_all(&out).map_err(|e| e.to_string())?;

    // ---------- 1. 明月拼音词典 ----------
    let luna_path = raw.join("luna_pinyin.dict.yaml");
    let luna_text = std::fs::read_to_string(&luna_path)
        .map_err(|e| format!("读取 {} 失败：{e}", luna_path.display()))?;
    let mut luna: Vec<LunaEntry> = Vec::new();
    let mut all_syllables: HashSet<String> = HashSet::new();
    let mut in_body = false;
    let mut skipped_bad = 0usize;
    for line in luna_text.lines() {
        let line = line.trim_end();
        if !in_body {
            if line == "..." {
                in_body = true;
            }
            continue;
        }
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let mut parts = line.split('\t');
        let Some(word) = parts.next() else { continue };
        let Some(py_col) = parts.next() else { continue };
        if !is_cjk_word(word) {
            continue;
        }
        let pinyin: Vec<String> = py_col.split_whitespace().map(normalize_syllable).collect();
        if pinyin.is_empty() || pinyin.len() != word.chars().count() || !pinyin.iter().all(|s| valid_syllable(s)) {
            skipped_bad += 1;
            continue;
        }
        for s in &pinyin {
            all_syllables.insert(s.clone());
        }
        let weight = match parts.next() {
            Some(w) => {
                let w = w.trim().trim_end_matches('%');
                w.parse::<f32>().unwrap_or(100.0) / 100.0
            }
            None => 1.0,
        };
        luna.push(LunaEntry { word: word.to_string(), pinyin, weight });
    }
    if luna.is_empty() {
        return Err("明月拼音词典没有解析出任何词条".into());
    }
    let mut luna_max_weight: HashMap<&str, f32> = HashMap::new();
    for e in &luna {
        let slot = luna_max_weight.entry(e.word.as_str()).or_insert(0.0);
        if e.weight > *slot {
            *slot = e.weight;
        }
    }

    // ---------- 2. jieba 词频 ----------
    let jieba_path = raw.join("jieba_dict.txt");
    let jieba_text = std::fs::read_to_string(&jieba_path)
        .map_err(|e| format!("读取 {} 失败：{e}", jieba_path.display()))?;
    let mut jieba_freq: HashMap<String, f64> = HashMap::new();
    let mut jieba_char_set: HashSet<char> = HashSet::new();
    for line in jieba_text.lines() {
        let mut it = line.split_whitespace();
        let (Some(word), Some(freq)) = (it.next(), it.next()) else { continue };
        if !is_cjk_word(word) {
            continue;
        }
        let Ok(f) = freq.parse::<f64>() else { continue };
        if f < 1.0 {
            continue;
        }
        let e = jieba_freq.entry(word.to_string()).or_insert(0.0);
        if f > *e {
            *e = f;
        }
        if word.chars().count() == 1 {
            if let Some(ch) = word.chars().next() {
                jieba_char_set.insert(ch);
            }
        }
    }

    // ---------- 3. 合并 ----------
    let mut merged: HashMap<(String, String), f32> = HashMap::new();
    // 3a. jieba 词：主读音用短语级拼音表推导
    let mut derived_words: HashSet<String> = HashSet::new();
    let mut derive_fail = 0usize;
    for (word, &jf) in &jieba_freq {
        match derive_pinyin(word) {
            Some(py) => {
                for s in &py {
                    all_syllables.insert(s.clone());
                }
                let key = py.join(" ");
                merged.insert((word.clone(), key), jf as f32);
                derived_words.insert(word.clone());
            }
            None => derive_fail += 1,
        }
    }

    // 3b. 明月词条：同一主读音跳过；其余作为多音字/备选读音，或补 jieba 未收的词
    let mut alt_readings = 0usize;
    let mut luna_only = 0usize;
    let mut skipped_trad = 0usize;
    let mut skipped_zero = 0usize;
    for e in &luna {
        let key = e.pinyin.join(" ");
        let in_jieba = jieba_freq.contains_key(&e.word);
        if in_jieba && derived_words.contains(&e.word) {
            if merged.contains_key(&(e.word.clone(), key.clone())) {
                continue; // 主读音已由 jieba + 拼音表给出
            }
            if e.weight <= 0.0 {
                skipped_zero += 1;
                continue;
            }
            let freq = (80.0 * e.weight).min(200.0);
            merged.entry((e.word.clone(), key)).or_insert(freq);
            alt_readings += 1;
            continue;
        }
        // jieba 未收，或 jieba 收了但拼音表推导失败
        if e.weight <= 0.0 {
            skipped_zero += 1;
            continue;
        }
        if in_jieba {
            // 推导失败：用 jieba 词频按权重分摊
            let jf = *jieba_freq.get(&e.word).unwrap_or(&0.0) as f32;
            let slot = merged.entry((e.word.clone(), key)).or_insert(0.0);
            if jf > *slot {
                *slot = jf;
                luna_only += 1;
            }
            continue;
        }
        // 纯明月词：含 jieba 未收录的字（多为繁体/异体）则丢弃
        if !e.word.chars().all(|c| jieba_char_set.contains(&c)) {
            skipped_trad += 1;
            continue;
        }
        let freq = 50.0 * e.weight;
        let slot = merged.entry((e.word.clone(), key)).or_insert(0.0);
        if freq > *slot {
            *slot = freq;
            luna_only += 1;
        }
    }

    // ---------- 4. 过滤 + 换算成对数概率 ----------
    let kept: Vec<((String, String), f32)> = merged.into_iter().filter(|(_, f)| *f >= 0.5).collect();
    let ln_total: f32 = kept.iter().map(|(_, f)| *f as f64).sum::<f64>().max(1.0).ln() as f32;
    let mut entries: Vec<RawEntry> = kept
        .into_iter()
        .map(|((word, key), freq)| RawEntry {
            word,
            pinyin: key.split(' ').map(|s| s.to_string()).collect(),
            log_freq: freq.ln() - ln_total,
        })
        .collect();
    entries.sort_by(|a, b| a.word.cmp(&b.word).then_with(|| a.pinyin.cmp(&b.pinyin)));
    entries.dedup_by(|a, b| a.word == b.word && a.pinyin == b.pinyin);

    let mut syllables: Vec<String> = all_syllables.into_iter().collect();
    syllables.sort();
    syllables.dedup();

    let out_path = out.join("lexicon.bin");
    write_lexicon(&out_path, &syllables, &entries).map_err(|e| format!("写词典失败：{e}"))?;
    let size = std::fs::metadata(&out_path).map(|m| m.len()).unwrap_or(0);

    println!("音节 {} 个", syllables.len());
    println!(
        "词条 {} 条｜jieba {} 词（拼音推导失败 {}）｜明月补多音/备选读音 {} 条，补词 {} 条；丢弃：繁体/异体 {}，零权重 {}，格式异常 {}｜ln(total)={:.2}",
        entries.len(),
        jieba_freq.len(),
        derive_fail,
        alt_readings,
        luna_only,
        skipped_trad,
        skipped_zero,
        skipped_bad,
        ln_total
    );
    println!("输出 {}（{:.1} MB）", out_path.display(), size as f64 / 1_048_576.0);
    Ok(())
}