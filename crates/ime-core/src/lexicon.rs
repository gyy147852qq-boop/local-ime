//! 词典与检索索引：按「连写拼音键」（如 `nihao`）查词。

use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone)]
pub struct WordEntry {
    pub word: String,
    /// 每个汉字对应的音节 id（与 `Lexicon::syllables` 对应）。
    pub pinyin: Vec<u16>,
    /// 语料对数词频（自然对数）。
    pub log_freq: f32,
}

pub struct Lexicon {
    pub syllables: Vec<String>,
    pub syllables_sorted: Vec<String>,
    pub syl_id: HashMap<String, u16>,
    pub entries: Vec<WordEntry>,
    /// 连写拼音键 → 词条 id（按 log_freq 降序）。
    pub keys: HashMap<String, Vec<u32>>,
    /// 简拼键（多音节词各音节首字母连写，如 `nh`→你好、`zgrm`→中国人民）→ 词条 id（按 log_freq 降序）。
    pub initials: HashMap<String, Vec<u32>>,
    /// 模糊音规范化键（平翘舌、前后鼻音、首字母 n→l）→ 词条 id（按 log_freq 降序）。
    pub fuzzy_keys: HashMap<String, Vec<u32>>,
    /// 所有音节的合法前缀（用于判断输入尾部是否是「没打完的音节」）。
    syl_prefixes: HashSet<String>,
    pub max_key_len: usize,
    pub max_syl_len: usize,
}

impl Lexicon {
    pub fn build(mut syllables: Vec<String>, entries: Vec<WordEntry>) -> Self {
        syllables.sort();
        syllables.dedup();
        let mut syl_id = HashMap::with_capacity(syllables.len());
        for (i, s) in syllables.iter().enumerate() {
            syl_id.insert(s.clone(), i as u16);
        }
        let mut syl_prefixes = HashSet::new();
        let mut max_syl_len = 0usize;
        for s in &syllables {
            max_syl_len = max_syl_len.max(s.len());
            for l in 1..=s.len() {
                syl_prefixes.insert(s[..l].to_string());
            }
        }

        // 补全缺失的连写键并建立索引。
        let mut keys: HashMap<String, Vec<u32>> = HashMap::new();
        let mut initials: HashMap<String, Vec<u32>> = HashMap::new();
        let mut fuzzy_keys: HashMap<String, Vec<u32>> = HashMap::new();
        let mut max_key_len = 0usize;
        for (id, e) in entries.iter().enumerate() {
            let mut key = String::with_capacity(e.pinyin.len() * 4);
            let mut ini = String::with_capacity(e.pinyin.len());
            for &s in &e.pinyin {
                if let Some(syl) = syllables.get(s as usize) {
                    key.push_str(syl);
                    if let Some(c) = syl.chars().next() {
                        ini.push(c);
                    }
                }
            }
            if key.is_empty() {
                continue;
            }
            max_key_len = max_key_len.max(key.len());
            keys.entry(key.clone()).or_default().push(id as u32);
            fuzzy_keys.entry(fuzzy_key(&key)).or_default().push(id as u32);
            // 单字词做简拼没意义（一个首字母对应太多字），只索引两音节及以上的词。
            if e.pinyin.len() >= 2 && ini.len() >= 2 && ini.chars().all(|c| c.is_ascii_lowercase()) {
                initials.entry(ini).or_default().push(id as u32);
            }
        }
        let by_freq = |a: &u32, b: &u32| {
            entries[*b as usize]
                .log_freq
                .partial_cmp(&entries[*a as usize].log_freq)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| entries[*a as usize].word.cmp(&entries[*b as usize].word))
        };
        for ids in keys.values_mut() {
            ids.sort_by(by_freq);
        }
        for ids in initials.values_mut() {
            ids.sort_by(by_freq);
        }
        for ids in fuzzy_keys.values_mut() {
            ids.sort_by(by_freq);
        }

        let syllables_sorted = syllables.clone();
        Lexicon {
            syllables,
            syllables_sorted,
            syl_id,
            entries,
            keys,
            initials,
            fuzzy_keys,
            syl_prefixes,
            max_key_len,
            max_syl_len,
        }
    }

    pub fn is_syllable(&self, s: &str) -> bool {
        self.syl_id.contains_key(s)
    }

    /// `s` 是否是某个合法音节的前缀（含完整音节本身）。
    pub fn is_syllable_prefix(&self, s: &str) -> bool {
        self.syl_prefixes.contains(s)
    }

    /// 整个键能否被完整切分为合法音节（动态规划）。
    pub fn can_segment(&self, key: &str) -> bool {
        let b = key.as_bytes();
        let n = b.len();
        let mut ok = vec![false; n + 1];
        ok[0] = true;
        for i in 0..n {
            if !ok[i] {
                continue;
            }
            let hi = (i + self.max_syl_len).min(n);
            for j in (i + 1)..=hi {
                if self.syl_prefixes.contains(&key[i..j]) && self.is_syllable(&key[i..j]) {
                    ok[j] = true;
                }
            }
        }
        ok[n]
    }

    /// 最长的、可完整切分的真前缀长度（用于把「完整部分 + 没打完的音节」拆开）。
    pub fn longest_segmented_prefix(&self, key: &str) -> usize {
        let n = key.len();
        for k in (0..n).rev() {
            if self.can_segment(&key[..k]) {
                return k;
            }
        }
        0
    }

    pub fn char_count(word: &str) -> usize {
        word.chars().count()
    }
}

/// 模糊音规范化键（只处理 a-z 串）：
/// - 平翘舌：zh/ch/sh → z/c/s
/// - 前后鼻音：ang/eng/ing → an/en/in
/// - n/l 不分：整串首字母 n → l
///
/// 词典建立模糊索引和用户输入查模糊索引时都用这同一个函数，保证两边口径一致。
pub fn fuzzy_key(key: &str) -> String {
    let b = key.as_bytes();
    let mut out = String::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        let rest = &b[i..];
        if rest.starts_with(b"zh") {
            out.push('z');
            i += 2;
        } else if rest.starts_with(b"ch") {
            out.push('c');
            i += 2;
        } else if rest.starts_with(b"sh") {
            out.push('s');
            i += 2;
        } else if rest.starts_with(b"ang") {
            out.push_str("an");
            i += 3;
        } else if rest.starts_with(b"eng") {
            out.push_str("en");
            i += 3;
        } else if rest.starts_with(b"ing") {
            out.push_str("in");
            i += 3;
        } else {
            let c = b[i] as char;
            if i == 0 && c == 'n' {
                out.push('l');
            } else {
                out.push(c);
            }
            i += 1;
        }
    }
    out
}