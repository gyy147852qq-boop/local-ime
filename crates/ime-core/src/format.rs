//! 二进制词典格式（单一定义，写端在 ime-dict，读端在 ime-core）。
//!
//! 布局（小端）：
//!   magic   : 8 字节 "LIMLEX01"
//!   n_syl   : u32
//!   syllables: n_syl × (u8 len, len 字节 UTF-8)
//!   n_entry : u32
//!   entries : n_entry × {
//!       word_len : u32, word : UTF-8
//!       n_py     : u8,  n_py × u16 音节 id
//!       log_freq : f32
//!   }

use std::collections::HashMap;
use std::io;
use std::path::Path;

use crate::lexicon::{Lexicon, WordEntry};

pub const MAGIC: &[u8; 8] = b"LIMLEX01";

/// 词典构建期的原始条目。
#[derive(Debug, Clone)]
pub struct RawEntry {
    pub word: String,
    pub pinyin: Vec<String>,
    pub log_freq: f32,
}

fn put_u32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

fn put_u16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// 写出词典。`syllables` 必须已排序去重。
pub fn write_lexicon(path: &Path, syllables: &[String], entries: &[RawEntry]) -> io::Result<()> {
    let mut syl_id: HashMap<&str, u16> = HashMap::with_capacity(syllables.len());
    for (i, s) in syllables.iter().enumerate() {
        syl_id.insert(s.as_str(), i as u16);
    }

    let mut out: Vec<u8> = Vec::with_capacity(8 + 4 + syllables.len() * 8 + entries.len() * 24);
    out.extend_from_slice(MAGIC);
    put_u32(&mut out, syllables.len() as u32);
    for s in syllables {
        out.push(s.len() as u8);
        out.extend_from_slice(s.as_bytes());
    }
    put_u32(&mut out, entries.len() as u32);
    for e in entries {
        put_u32(&mut out, e.word.len() as u32);
        out.extend_from_slice(e.word.as_bytes());
        out.push(e.pinyin.len() as u8);
        for p in &e.pinyin {
            match syl_id.get(p.as_str()) {
                Some(id) => put_u16(&mut out, *id),
                None => {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidData,
                        format!("未知音节 {p:?}（词 {:?}）", e.word),
                    ))
                }
            }
        }
        out.extend_from_slice(&e.log_freq.to_le_bytes());
    }
    std::fs::write(path, out)
}

struct Cursor<'a> {
    buf: &'a [u8],
    pos: usize,
}

impl<'a> Cursor<'a> {
    fn take(&mut self, n: usize) -> io::Result<&'a [u8]> {
        let end = self
            .pos
            .checked_add(n)
            .filter(|e| *e <= self.buf.len())
            .ok_or_else(|| io::Error::new(io::ErrorKind::UnexpectedEof, "词典文件被截断"))?;
        let s = &self.buf[self.pos..end];
        self.pos = end;
        Ok(s)
    }
    fn u8(&mut self) -> io::Result<u8> {
        Ok(self.take(1)?[0])
    }
    fn u16(&mut self) -> io::Result<u16> {
        let b = self.take(2)?;
        Ok(u16::from_le_bytes([b[0], b[1]]))
    }
    fn u32(&mut self) -> io::Result<u32> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
    fn f32(&mut self) -> io::Result<f32> {
        let b = self.take(4)?;
        Ok(f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }
}

/// 读入词典并构建检索索引。
pub fn read_lexicon(path: &Path) -> io::Result<Lexicon> {
    let bytes = std::fs::read(path)?;
    let mut c = Cursor { buf: &bytes, pos: 0 };
    if c.take(8)? != MAGIC {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "不是本输入法的词典文件"));
    }
    let n_syl = c.u32()? as usize;
    if n_syl == 0 || n_syl > 512 {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "音节表异常"));
    }
    let mut syllables = Vec::with_capacity(n_syl);
    for _ in 0..n_syl {
        let len = c.u8()? as usize;
        let s = std::str::from_utf8(c.take(len)?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "音节不是 UTF-8"))?;
        syllables.push(s.to_string());
    }
    let n_entry = c.u32()? as usize;
    let mut entries = Vec::with_capacity(n_entry.min(1 << 20));
    for _ in 0..n_entry {
        let wl = c.u32()? as usize;
        let word = std::str::from_utf8(c.take(wl)?)
            .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "词不是 UTF-8"))?
            .to_string();
        let n_py = c.u8()? as usize;
        let mut pinyin = Vec::with_capacity(n_py);
        for _ in 0..n_py {
            let id = c.u16()?;
            if id as usize >= syllables.len() {
                return Err(io::Error::new(io::ErrorKind::InvalidData, "音节 id 越界"));
            }
            pinyin.push(id);
        }
        let log_freq = c.f32()?;
        entries.push(WordEntry { word, pinyin, log_freq });
    }
    Ok(Lexicon::build(syllables, entries))
}