//! 神经重排：封装 `chinese-ime-lm`，只在模型可用且门控放行时使用。
//!
//! 模型只做一件事：在引擎已经给出的、覆盖整个按键的候选之间，按上文挑一个更合适的首选。
//! 它不解码拼音，也不会推翻可信的词典整键命中（由 crate 内部强制）。

use std::path::Path;
use std::sync::Arc;

use chinese_ime_lm::{CandidateFacts, Reranker, SentenceModel};
use sha2::{Digest, Sha256};

use crate::decoder::Candidate;

/// 官方 4M 重排模型的文件名、大小与 SHA-256（模型卡给出）。
pub const MODEL_4M_FILE: &str = "sentence-model-4m.safetensors";
pub const MODEL_4M_BYTES: u64 = 4_486_280;
pub const MODEL_4M_SHA256: &str = "86ac529510cb3b4968a5e6ade83ec8080f5b34a0a681e75c362accbbd387d1c1";

#[derive(Debug, thiserror::Error)]
pub enum ModelError {
    #[error("读取模型文件失败：{0}")]
    Io(#[from] std::io::Error),
    #[error("模型文件大小不符：期望 {expect} 字节，实际 {actual} 字节")]
    BadSize { expect: u64, actual: u64 },
    #[error("模型文件 SHA-256 不符：期望 {expect}，实际 {actual}")]
    BadDigest { expect: String, actual: String },
    #[error("模型文件被拒绝：{0}")]
    Rejected(String),
}

/// 校验并加载 4M 重排模型。模型文件是进入输入法进程的不可信二进制，先验摘要再解析。
pub fn load_model_verified(path: &Path) -> Result<SentenceModel, ModelError> {
    let bytes = std::fs::read(path)?;
    let actual = bytes.len() as u64;
    if actual != MODEL_4M_BYTES {
        return Err(ModelError::BadSize { expect: MODEL_4M_BYTES, actual });
    }
    let digest = hex(&Sha256::digest(&bytes));
    if digest != MODEL_4M_SHA256 {
        return Err(ModelError::BadDigest { expect: MODEL_4M_SHA256.to_string(), actual: digest });
    }
    SentenceModel::load(&bytes).map_err(|e| ModelError::Rejected(e.to_string()))
}

fn hex(bytes: &[u8]) -> String {
    let mut s = String::with_capacity(bytes.len() * 2);
    for b in bytes {
        s.push_str(&format!("{b:02x}"));
    }
    s
}

pub struct NeuralReranker {
    /// 保留 Arc 供跨按键复用前缀状态；`reranker` 内部也用同一份只读权重。
    _model: Arc<SentenceModel>,
    reranker: Reranker,
}

impl NeuralReranker {
    pub fn new(model: SentenceModel) -> Self {
        let model = Arc::new(model);
        let reranker = Reranker::new(Arc::clone(&model));
        NeuralReranker { _model: model, reranker }
    }

    /// 在候选列表上重排：若模型更偏好某个非首位候选，就把它提到首位。
    /// 返回被提升的原下标（`Some(0)` 表示模型认可当前首选，`None` 表示门控未触发或维持原序）。
    pub fn rerank(&mut self, committed_text: &str, cands: &mut Vec<Candidate>) -> Option<usize> {
        if cands.len() < 2 {
            return None;
        }
        let texts: Vec<&str> = cands.iter().map(|c| c.text.as_str()).collect();
        let promoted = self.reranker.best_where(committed_text, &texts, |i| CandidateFacts {
            answers_key: cands[i].answers_key,
            trusted_dictionary_hit: cands[i].trusted_dictionary_hit,
        });
        if let Some(idx) = promoted {
            if idx != 0 && idx < cands.len() {
                let c = cands.remove(idx);
                cands.insert(0, c);
            }
            return Some(idx);
        }
        None
    }
}