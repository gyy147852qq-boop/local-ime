//! 输入法内核入口：加载词典 / 本地学习 / 可选重排模型，对外提供 `candidates` 与 `learn`。

use std::io;
use std::path::{Path, PathBuf};

use crate::{format, rerank};
use crate::decoder::{normalize_key, Candidate};
use crate::learning::UserModel;
use crate::lexicon::Lexicon;
use crate::rerank::{load_model_verified, ModelError, NeuralReranker};

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("读取词典失败：{0}")]
    Io(#[from] io::Error),
    #[error("加载重排模型失败：{0}")]
    Model(#[from] ModelError),
}

/// 数字 + 单位字母转换（如 `2026n12y25r` → 2026年12月25日，另附 2026-12-25）。
///
/// 单位字母：n 年、y 月、r 日、h 时、m 分、s 秒、w 万、q 千、b 百、t 天。
/// 按键必须由「数字串 + 一个单位字母」若干段组成；不符合返回 None。
pub fn convert_number_key(raw: &str) -> Option<Vec<String>> {
    let b = raw.trim().as_bytes();
    if b.is_empty() {
        return None;
    }
    let mut i = 0;
    let mut units: Vec<(u64, char)> = Vec::new();
    while i < b.len() {
        let start = i;
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        // 没有数字开头，或数字后面没有单位字母
        if i == start || i >= b.len() || i - start > 9 {
            return None;
        }
        let num: u64 = raw.trim()[start..i].parse().ok()?;
        let letter = (b[i] as char).to_ascii_lowercase();
        if !"nyrhmswqbt".contains(letter) {
            return None;
        }
        units.push((num, letter));
        i += 1;
    }
    if units.is_empty() {
        return None;
    }
    let unit_name = |c: char| match c {
        'n' => "年",
        'y' => "月",
        'r' => "日",
        'h' => "时",
        'm' => "分",
        's' => "秒",
        'w' => "万",
        'q' => "千",
        'b' => "百",
        't' => "天",
        _ => "",
    };
    let mut zh = String::new();
    for (num, c) in &units {
        zh.push_str(&num.to_string());
        zh.push_str(unit_name(*c));
    }
    let mut out = vec![zh];
    // 年-月-日形式额外给一个 2026-12-25
    if units.len() == 3 && units.iter().map(|u| u.1).eq(['n', 'y', 'r']) {
        let (m, d) = (units[1].0, units[2].0);
        if (1..=12).contains(&m) && (1..=31).contains(&d) {
            out.push(format!("{}-{:02}-{:02}", units[0].0, m, d));
        }
    }
    Some(out)
}

pub struct Engine {
    pub lexicon: Lexicon,
    pub user: UserModel,
    reranker: Option<NeuralReranker>,
    /// 最近一次候选求解中，重排模型提升的原下标（便于宿主做诊断/对比）。
    pub last_rerank: Option<usize>,
}

impl Engine {
    /// 加载引擎。
    ///
    /// - `data_dir` 下必须有 `lexicon.bin`；若存在 `sentence-model-4m.safetensors` 则自动校验加载。
    /// - `user_file` 为本地词频文件路径（`None` 表示只在内存中学习）。
    /// - `use_reranker` 为 false 时即使模型存在也不加载（对比测试用）。
    pub fn load(
        data_dir: &Path,
        user_file: Option<PathBuf>,
        use_reranker: bool,
    ) -> Result<Self, EngineError> {
        let lexicon_path = data_dir.join("lexicon.bin");
        let lexicon = format::read_lexicon(&lexicon_path)?;
        let user = UserModel::open_compat(user_file);

        let model_path = data_dir.join(rerank::MODEL_4M_FILE);
        let reranker = if use_reranker && model_path.exists() {
            match load_model_verified(&model_path) {
                Ok(model) => Some(NeuralReranker::new(model)),
                Err(e) => {
                    eprintln!("[ime] 重排模型未启用：{e}");
                    None
                }
            }
        } else {
            None
        };

        Ok(Engine { lexicon, user, reranker, last_rerank: None })
    }

    pub fn reranker_enabled(&self) -> bool {
        self.reranker.is_some()
    }

    /// 求候选。`raw_key` 是用户刚敲的拼音串（可带 `'` 或空格），`context` 是光标前已上屏的文字。
    pub fn candidates(&mut self, raw_key: &str, context: &str, limit: usize) -> Vec<Candidate> {
        // 数字 + 单位（日期/时间/金额）：不走拼音解码。
        if raw_key.bytes().any(|b| b.is_ascii_digit()) {
            self.last_rerank = None;
            if let Some(list) = convert_number_key(raw_key) {
                return list
                    .into_iter()
                    .enumerate()
                    .map(|(i, text)| Candidate::plain(text, 100.0 - i as f32))
                    .collect();
            }
            return Vec::new();
        }
        let key = normalize_key(raw_key);
        if key.is_empty() {
            self.last_rerank = None;
            return Vec::new();
        }
        let mut cands: Vec<Candidate> = {
            let user = &self.user;
            self.lexicon
                .decode(&key, &|w| user.boost(w), limit + 8)
                .into_iter()
                // 用户长按删除过的候选不再出现
                .filter(|c| !user.is_blocked(&c.text))
                .collect()
        };
        self.last_rerank = None;
        if let Some(rr) = &mut self.reranker {
            if !cands.is_empty() {
                self.last_rerank = rr.rerank(context, &mut cands);
            }
        }
        // 用户固定的候选永远排在最前
        for p in self.user.pinned_for(&key).into_iter().rev() {
            if let Some(pos) = cands.iter().position(|c| c.text == p) {
                let mut c = cands.remove(pos);
                c.score = 1000.0;
                cands.insert(0, c);
            } else if !p.is_empty() {
                let mut c = Candidate::plain(p.clone(), 1000.0);
                c.words = vec![p];
                cands.insert(0, c);
            }
        }
        cands.truncate(limit);
        cands
    }

    /// 把某个键下的候选固定到首位并落盘。
    pub fn pin(&mut self, raw_key: &str, text: &str) -> io::Result<()> {
        let key = normalize_key(raw_key);
        self.user.pin(&key, text);
        self.user.save()
    }

    /// 长按删除某个键下的候选（以后不再出现）并落盘。
    pub fn block(&mut self, text: &str) -> io::Result<()> {
        self.user.block(text);
        self.user.save()
    }

    /// 记录用户选择并落盘本地词频文件。
    pub fn learn(&mut self, cand: &Candidate) -> io::Result<()> {
        self.user.learn(&cand.words, &cand.text);
        self.user.save()
    }

    /// 清空本地学习数据（词频、固定、删除）并删掉本地文件。
    pub fn reset_user(&mut self) -> io::Result<()> {
        let path = self.user.path().map(|p| p.to_path_buf());
        if let Some(p) = &path {
            if p.exists() {
                std::fs::remove_file(p)?;
            }
        }
        self.user = UserModel::fresh(path);
        Ok(())
    }
}

/// 把光标前文截到模型上下文窗口内（模型上下文 64 字，留点余量）。
pub fn context_tail(context: &str, max_chars: usize) -> String {
    let n = context.chars().count();
    if n <= max_chars {
        return context.to_string();
    }
    context.chars().skip(n - max_chars).collect()
}