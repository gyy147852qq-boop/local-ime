//! 本地优先中文输入法内核（M0）。
//!
//! 设计红线：
//! - 不引入任何网络依赖；本 crate 不会发起联网请求。
//! - 所有数据（词典、模型、用户词频）都在本机文件系统上。

pub mod decoder;
pub mod engine;
pub mod format;
pub mod learning;
pub mod lexicon;
pub mod rerank;

pub use decoder::{normalize_key, Candidate};
pub use engine::{context_tail, convert_number_key, Engine, EngineError};
pub use learning::UserModel;
pub use lexicon::Lexicon;
pub use rerank::{load_model_verified, ModelError, NeuralReranker};