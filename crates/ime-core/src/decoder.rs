//! 整句解码：把连写拼音切成词格（word lattice），用 k-best 动态规划求最优句子。
//!
//! 说明：M0 只做全拼（带 `'` 或空格隔音也行，规范化时直接删掉）。词与词可任意拼接，
//! 单字也是词条，所以任意合法拼音串都一定能被整句解码覆盖。

use crate::lexicon::{fuzzy_key, Lexicon};

/// 每个位置保留的最优部分路径数。
const K_PER_POS: usize = 16;
/// 同一个连写键最多考虑多少词条（同音字可能很多，如 `shi`）。
const MAX_PER_KEY: usize = 16;
/// 多字词奖励：每多一个字加多少分（自然对数域，轻微偏好成词）。
const LEN_BONUS: f32 = 0.3;
/// 每多切一个词扣多少分，抑制过度拆分。
const WORD_PENALTY: f32 = 0.0;
/// 模糊音命中比精确拼音低多少分（精确拼音优先，模糊音只做兜底与补位）。
const FUZZY_PENALTY: f32 = 1.6;
/// 简拼整词命中的基础扣分。
const INITIAL_PENALTY: f32 = 2.2;
/// 简拼只敲了部分首字母（如 `zg` 命中 `zgrm`）时每少一个首字母再扣多少分。
const INITIAL_PREFIX_PENALTY: f32 = 0.9;

#[derive(Debug, Clone)]
pub struct Candidate {
    pub text: String,
    pub score: f32,
    /// 是否覆盖了整个按键（前缀候选、补全候选为 false）。
    pub answers_key: bool,
    /// 是否是「单个词典词精确命中整个按键」——重排模型会礼让这种首选。
    pub trusted_dictionary_hit: bool,
    /// 组成该候选的词条（已上屏的词，用于本地学习）。
    pub words: Vec<String>,
}

impl Candidate {
    pub fn plain(text: impl Into<String>, score: f32) -> Self {
        Candidate {
            text: text.into(),
            score,
            answers_key: true,
            trusted_dictionary_hit: false,
            words: Vec::new(),
        }
    }
}

/// 规范化按键：只保留 a-z，`ü` 写作 `v`，丢弃空格、`'`、连字符等分隔符。
pub fn normalize_key(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    for ch in raw.chars() {
        match ch {
            'a'..='z' | 'A'..='Z' => out.push(ch.to_ascii_lowercase()),
            'ü' | 'Ü' => out.push('v'),
            _ => {}
        }
    }
    out
}

#[derive(Clone)]
struct Partial {
    score: f32,
    words: Vec<u32>,
}

impl Lexicon {
    /// 对规范化后的按键求候选，按引擎打分降序返回，最多 `limit` 条。
    ///
    /// `boost` 是本地学习给出的词级加权（自然对数域）。
    pub fn decode(&self, key: &str, boost: &dyn Fn(&str) -> f32, limit: usize) -> Vec<Candidate> {
        if key.is_empty() || limit == 0 {
            return Vec::new();
        }
        let mut out = if self.can_segment(key) {
            self.decode_full(key, boost, limit)
        } else {
            // 尾部没打完的音节走补全；补不出来时再试整串（模糊音可能让本来不合法的键整词命中，如 zongguo → 中国）。
            let partial = self.decode_partial(key, boost, limit);
            if partial.is_empty() {
                self.decode_full(key, boost, limit)
            } else {
                partial
            }
        };
        // 简拼/首字母（如 nh → 你好，zgr → 中国人）与全拼结果合并去重。
        let ini = self.decode_initials(key, boost, limit);
        if !ini.is_empty() {
            for c in ini {
                if !out.iter().any(|x| x.text == c.text) {
                    out.push(c);
                }
            }
            out.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
            out.truncate(limit);
        }
        out
    }

    /// 简拼/首字母候选：把用户敲的字母串当作多音节词各音节首字母的连写（`nh` → 你好，`zg` → 中国/中国人民…）。
    ///
    /// 只索引两音节及以上的词条；整词命中比前缀命中分数高；所有命中的词条按扣分后的分数排序。
    fn decode_initials(&self, key: &str, boost: &dyn Fn(&str) -> f32, limit: usize) -> Vec<Candidate> {
        if key.len() < 2 || key.len() > 8 || !key.bytes().all(|b| b.is_ascii_lowercase()) {
            return Vec::new();
        }
        const PER_KEY: usize = MAX_PER_KEY;
        let mut scored: Vec<(f32, u32, bool)> = Vec::new();
        for (ik, ids) in &self.initials {
            if !ik.starts_with(key) {
                continue;
            }
            let exact = ik.len() == key.len();
            let penalty = INITIAL_PENALTY
                + if exact { 0.0 } else { INITIAL_PREFIX_PENALTY * (ik.len() - key.len()) as f32 };
            for &id in ids.iter().take(PER_KEY) {
                scored.push((self.word_score(id, boost) - penalty, id, exact));
            }
        }
        if scored.is_empty() {
            return Vec::new();
        }
        scored.sort_by(|a, b| {
            b.0.partial_cmp(&a.0)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then_with(|| a.1.cmp(&b.1))
        });
        let mut out = Vec::new();
        let mut seen: Vec<u32> = Vec::new();
        for (sc, id, exact) in scored {
            if seen.contains(&id) {
                continue;
            }
            seen.push(id);
            let text = self.entries[id as usize].word.clone();
            out.push(Candidate {
                text: text.clone(),
                score: sc,
                answers_key: exact,
                trusted_dictionary_hit: false,
                words: vec![text],
            });
            if out.len() >= limit {
                break;
            }
        }
        out
    }

    fn word_score(&self, id: u32, boost: &dyn Fn(&str) -> f32) -> f32 {
        let e = &self.entries[id as usize];
        let chars = e.word.chars().count() as f32;
        e.log_freq + LEN_BONUS * (chars - 1.0) - WORD_PENALTY + boost(&e.word)
    }

    fn text_of(&self, words: &[u32]) -> String {
        let mut s = String::new();
        for &w in words {
            s.push_str(&self.entries[w as usize].word);
        }
        s
    }

    fn decode_full(&self, key: &str, boost: &dyn Fn(&str) -> f32, limit: usize) -> Vec<Candidate> {
        let n = key.len();
        let mut dp: Vec<Vec<Partial>> = vec![Vec::new(); n + 1];
        dp[0].push(Partial { score: 0.0, words: Vec::new() });
        let mut reachable = vec![false; n + 1];
        reachable[0] = true;

        for i in 0..n {
            if !reachable[i] {
                continue;
            }
            // 所有入边都来自 < i 的位置，此时 dp[i] 已经完整。
            {
                let cur = &mut dp[i];
                cur.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
                cur.truncate(K_PER_POS);
            }
            let hi = (i + self.max_key_len).min(n);
            for j in (i + 1)..=hi {
                let sub = &key[i..j];
                let exact_ids = self.keys.get(sub);
                let fsub = fuzzy_key(sub);
                // 注意：fsub == sub 时模糊桶里仍可能有「规范化后同形」的词（如 zongguo 桶里有 zhongguo→中国），必须照查。
                let fuzzy_ids = self.fuzzy_keys.get(&fsub);
                if exact_ids.is_none() && fuzzy_ids.is_none() {
                    continue;
                }
                // 同一个键下按「语料词频 + 本地学习」取前 MAX_PER_KEY 个词条；精确拼音优先，模糊音扣分补位。
                let mut scored: Vec<(f32, u32)> = Vec::new();
                let mut exact_kept: Vec<u32> = Vec::new();
                if let Some(ids) = exact_ids {
                    let take = MAX_PER_KEY * 3;
                    for &id in ids.iter().take(take) {
                        scored.push((self.word_score(id, boost), id));
                        exact_kept.push(id);
                    }
                }
                if let Some(ids) = fuzzy_ids {
                    for &id in ids.iter().take(MAX_PER_KEY * 3) {
                        if exact_kept.contains(&id) {
                            continue;
                        }
                        scored.push((self.word_score(id, boost) - FUZZY_PENALTY, id));
                    }
                }
                if scored.len() > MAX_PER_KEY {
                    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                    scored.truncate(MAX_PER_KEY);
                }
                if scored.is_empty() {
                    continue;
                }
                let src: Vec<Partial> = dp[i].clone();
                let dst = &mut dp[j];
                for (ws, id) in &scored {
                    for p in &src {
                        let mut words = p.words.clone();
                        words.push(*id);
                        dst.push(Partial { score: p.score + ws, words });
                    }
                }
                // 防止入边多时桶无限膨胀。
                if dst.len() > K_PER_POS * 8 {
                    dst.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
                    dst.truncate(K_PER_POS * 4);
                }
                reachable[j] = true;
            }
        }

        let mut out: Vec<Candidate> = Vec::new();
        if reachable[n] {
            let mut finals = std::mem::take(&mut dp[n]);
            finals.sort_by(|a, b| b.score.partial_cmp(&a.score).unwrap_or(std::cmp::Ordering::Equal));
            for p in finals {
                let text = self.text_of(&p.words);
                if out.iter().any(|c| c.text == text) {
                    continue;
                }
                out.push(Candidate {
                    text,
                    score: p.score,
                    answers_key: true,
                    trusted_dictionary_hit: p.words.len() == 1,
                    words: p.words.iter().map(|&w| self.entries[w as usize].word.clone()).collect(),
                });
                if out.len() >= limit {
                    break;
                }
            }
        }

        // 追加「只覆盖前半段」的前缀候选（如 nihao → 你），给用户多一个选择。
        if out.len() < limit {
            let mut best_prefix = 0usize;
            for k in (1..n).rev() {
                if self.can_segment(&key[..k]) {
                    best_prefix = k;
                    break;
                }
            }
            if best_prefix > 0 {
                if let Some(ids) = self.keys.get(&key[..best_prefix]) {
                    let mut scored: Vec<(f32, u32)> = ids
                        .iter()
                        .take(MAX_PER_KEY * 2)
                        .map(|&id| (self.word_score(id, boost), id))
                        .collect();
                    scored.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
                    let floor = out.last().map(|c| c.score).unwrap_or(0.0) - 1.0;
                    for (idx, (_sc, id)) in scored.into_iter().take(3).enumerate() {
                        let text = self.entries[id as usize].word.clone();
                        if out.iter().any(|c| c.text == text) {
                            continue;
                        }
                        out.push(Candidate {
                            score: floor - idx as f32 * 0.01,
                            trusted_dictionary_hit: false,
                            answers_key: false,
                            words: vec![text.clone()],
                            text,
                        });
                        if out.len() >= limit {
                            break;
                        }
                    }
                }
            }
        }
        out
    }

    /// 尾部是没打完的音节（如 `nih`）：前缀部分正常解码，再接上以该前缀开头的单字。
    fn decode_partial(&self, key: &str, boost: &dyn Fn(&str) -> f32, limit: usize) -> Vec<Candidate> {
        // 从尾部回退，直到余下的尾巴是某个音节的前缀。
        let n = key.len();
        let mut cut = None;
        for k in (0..n).rev() {
            let tail = &key[k..];
            if self.is_syllable_prefix(tail) {
                cut = Some(k);
                break;
            }
        }
        let Some(k) = cut else { return Vec::new() };
        let tail = &key[k..];

        // 尾部可接的单字（按音节前缀筛）。
        let mut tail_chars: Vec<(f32, u32)> = Vec::new();
        for syl in self.syl_id.keys() {
            if !syl.starts_with(tail) {
                continue;
            }
            if let Some(ids) = self.keys.get(syl) {
                for &id in ids.iter().take(3) {
                    let e = &self.entries[id as usize];
                    if e.word.chars().count() == 1 {
                        let sc = e.log_freq + boost(&e.word);
                        tail_chars.push((sc, id));
                    }
                }
            }
        }
        tail_chars.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal));
        tail_chars.dedup_by_key(|(_, id)| *id);
        tail_chars.truncate(limit);

        if k == 0 {
            return tail_chars
                .into_iter()
                .map(|(sc, id)| {
                    let text = self.entries[id as usize].word.clone();
                    Candidate {
                        text: text.clone(),
                        score: sc,
                        answers_key: false,
                        trusted_dictionary_hit: false,
                        words: vec![text],
                    }
                })
                .collect();
        }

        let bases = self.decode_full(&key[..k], boost, 3);
        let mut out: Vec<Candidate> = Vec::new();
        for (bi, base) in bases.iter().enumerate() {
            for (ti, (tsc, tid)) in tail_chars.iter().enumerate() {
                let ch = &self.entries[*tid as usize].word;
                let text = format!("{}{}", base.text, ch);
                if out.iter().any(|c| c.text == text) {
                    continue;
                }
                let mut words = base.words.clone();
                words.push(ch.clone());
                out.push(Candidate {
                    text,
                    score: base.score + tsc - bi as f32 * 0.5 - ti as f32 * 0.02,
                    answers_key: false,
                    trusted_dictionary_hit: false,
                    words,
                });
                if out.len() >= limit {
                    return out;
                }
            }
        }
        out
    }
}