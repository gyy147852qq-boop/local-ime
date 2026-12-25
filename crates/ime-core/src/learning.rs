//! 本地学习：只记录「用户选过什么词」，统计文件只保存在本机。
//! 不记录原始按键串、不记录上下文、不联网。

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// 用户选词对候选分数的最大影响（自然对数域）。
const USER_WEIGHT: f32 = 1.6;
/// 单个词计数上限，防止长期使用后溢出或权重失控。
const MAX_COUNT: u32 = 2000;
/// 词表条目上限，超出后按计数裁剪（只留最常用的）。
const MAX_ENTRIES: usize = 50_000;

#[derive(Debug, Default, Serialize, Deserialize)]
pub struct UserModel {
    /// 词 → 被选次数。
    counts: HashMap<String, u32>,
    /// 固定到首位的候选：候选文本 → 触发它的规范化拼音键。
    #[serde(default)]
    pinned: BTreeMap<String, String>,
    /// 用户长按删除的候选文本（以后不再出现，直到清空本地学习数据）。
    #[serde(default)]
    blocked: BTreeSet<String>,
    #[serde(skip)]
    path: Option<PathBuf>,
    #[serde(skip)]
    dirty: bool,
}

impl UserModel {
    /// 词级加权（没有记录时为 0）。
    pub fn boost(&self, word: &str) -> f32 {
        match self.counts.get(word) {
            Some(&n) if n > 0 => ((1 + n) as f32).ln() * USER_WEIGHT,
            _ => 0.0,
        }
    }

    /// 记下一次选择：整条候选与组成它的词都计入。
    pub fn learn(&mut self, words: &[String], whole: &str) {
        for w in words {
            self.bump(w);
        }
        if !whole.is_empty() && !words.iter().any(|w| w == whole) {
            self.bump(whole);
        }
        self.dirty = true;
        self.trim();
    }

    fn bump(&mut self, word: &str) {
        if word.is_empty() || word.chars().count() > 16 {
            return;
        }
        let c = self.counts.entry(word.to_string()).or_insert(0);
        *c = c.saturating_add(1).min(MAX_COUNT);
    }

    /// 记住对某个键的候选做了「固定到首位」。
    pub fn pin(&mut self, key: &str, text: &str) {
        if text.is_empty() || text.chars().count() > 16 || key.is_empty() {
            return;
        }
        self.blocked.remove(text);
        self.pinned.insert(text.to_string(), key.to_string());
        self.dirty = true;
    }

    /// 记住对某个键的候选做了「删除」：以后该文本不再作为候选出现。
    pub fn block(&mut self, text: &str) {
        if text.is_empty() || text.chars().count() > 16 {
            return;
        }
        self.pinned.remove(text);
        self.blocked.insert(text.to_string());
        self.dirty = true;
    }

    pub fn is_blocked(&self, text: &str) -> bool {
        self.blocked.contains(text)
    }

    /// 该键下被用户固定的候选文本（按文本字典序，稳定输出）。
    pub fn pinned_for(&self, key: &str) -> Vec<String> {
        self.pinned
            .iter()
            .filter(|(_, k)| k.as_str() == key)
            .map(|(t, _)| t.clone())
            .collect()
    }

    fn trim(&mut self) {
        if self.counts.len() <= MAX_ENTRIES {
            return;
        }
        let mut v: Vec<(String, u32)> = self.counts.iter().map(|(k, &c)| (k.clone(), c)).collect();
        v.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.cmp(&b.0)));
        v.truncate(MAX_ENTRIES);
        self.counts = v.into_iter().collect();
    }

    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// 写回本地文件（临时文件 + 重命名，避免中途断电写坏）。
    pub fn save(&mut self) -> io::Result<()> {
        if !self.dirty {
            return Ok(());
        }
        let Some(path) = &self.path else {
            self.dirty = false;
            return Ok(());
        };
        if let Some(dir) = path.parent() {
            if !dir.as_os_str().is_empty() {
                std::fs::create_dir_all(dir)?;
            }
        }
        // 存整个结构（counts + pinned + blocked）；旧版裸 map 文件仍能经 open_compat 读入。
        let data = serde_json::to_vec(&self)
            .map_err(|e| io::Error::new(io::ErrorKind::Other, e))?;
        let tmp = path.with_extension("json.tmp");
        std::fs::write(&tmp, data)?;
        if path.exists() {
            let _ = std::fs::remove_file(path);
        }
        std::fs::rename(&tmp, path)?;
        self.dirty = false;
        Ok(())
    }

    /// 载入时兼容两种格式：裸 map 或带 counts 字段的结构。
    pub fn open_compat(path: Option<PathBuf>) -> Self {
        let mut model = UserModel { path: path.clone(), ..Default::default() };
        let Some(p) = path else { return model };
        let Some(bytes) = std::fs::read(&p).ok() else { return model };
        if let Ok(map) = serde_json::from_slice::<HashMap<String, u32>>(&bytes) {
            model.counts = map;
            return model;
        }
        match serde_json::from_slice::<UserModel>(&bytes) {
            Ok(m) => {
                model.counts = m.counts;
                model.pinned = m.pinned;
                model.blocked = m.blocked;
            }
            Err(_) => eprintln!("[ime] 警告：本地词频文件无法解析，本次以空模型运行：{}", p.display()),
        }
        model
    }

    /// 一个全新的空模型（只带路径），用于「清空本地学习数据」。
    pub fn fresh(path: Option<PathBuf>) -> Self {
        UserModel { path, dirty: false, ..Default::default() }
    }

    pub fn path(&self) -> Option<&Path> {
        self.path.as_deref()
    }

    pub fn len(&self) -> usize {
        self.counts.len()
    }
}