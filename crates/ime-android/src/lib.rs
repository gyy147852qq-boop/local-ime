//! Android JNI 桥（M2）：把 `ime-core` 的输入法引擎暴露给 Kotlin/Java 的 `InputMethodService` 薄壳。
//!
//! Java 侧类名 `org.localime.LocalIme`，全部是静态方法：
//! - `nativeInit(dataDir, userFile) -> boolean`：加载词典 / 重排模型 / 本地词频
//! - `nativeKey(codepoint) -> String`：输入一个拼音字符，返回状态串
//! - `nativeBackspace() -> String`：删一个字符，返回状态串
//! - `nativeClear() -> String`：清空组字，返回状态串
//! - `nativePick(index) -> String`：选中第 index 个候选并写入本地词频，返回上屏文本
//! - `nativePin(index) -> String`：把第 index 个候选固定到当前键的首位，返回新的状态串
//! - `nativeDeleteCandidate(index) -> String`：删除第 index 个候选（以后不再出现），返回新的状态串
//! - `nativeState() -> String`：当前状态串
//! - `nativeLastError() -> String`：最近一次初始化失败原因
//! - `nativeRerankerEnabled() -> boolean`：重排模型是否启用
//!
//! 状态串格式：第 1 行是组字拼音（preedit），其后每行一个候选。没有候选时只有 1 行。
//!
//! 本库不做任何网络请求，所有数据都在 `dataDir` 与 `userFile` 指到的本地路径。

use std::path::PathBuf;
use std::sync::{Mutex, OnceLock};

use ime_core::{context_tail, Candidate, Engine};
use jni::objects::{JClass, JString};
use jni::sys::{jboolean, jint, jstring, JNI_FALSE, JNI_TRUE};
use jni::JNIEnv;

struct State {
    engine: Engine,
    key: String,
    cands: Vec<Candidate>,
    /// 最近上屏的文字，供重排模型做上下文。
    context: String,
}

static STATE: OnceLock<Mutex<Option<State>>> = OnceLock::new();
static LAST_ERROR: OnceLock<Mutex<String>> = OnceLock::new();

fn state_lock() -> &'static Mutex<Option<State>> {
    STATE.get_or_init(|| Mutex::new(None))
}

fn set_error(msg: impl Into<String>) {
    if let Ok(mut e) = LAST_ERROR.get_or_init(|| Mutex::new(String::new())).lock() {
        *e = msg.into();
    }
}

/// 组字拼音最多允许的字符数。
const MAX_KEY_LEN: usize = 64;
/// 候选数量上限（手机候选条可横向滚动）。
const MAX_CANDS: usize = 40;

fn snapshot(st: &State) -> String {
    let mut out = String::with_capacity(64 + st.cands.len() * 8);
    out.push_str(&st.key);
    for c in &st.cands {
        out.push('\n');
        out.push_str(&c.text);
    }
    out
}

fn refresh(st: &mut State) {
    if st.key.is_empty() {
        st.cands.clear();
        return;
    }
    let ctx = context_tail(&st.context, 32);
    st.cands = st.engine.candidates(&st.key, &ctx, MAX_CANDS);
}

fn jstring_to_rust(env: &mut JNIEnv, s: &JString) -> Option<String> {
    env.get_string(s).ok().map(|v| v.into())
}

fn rust_to_jstring(env: &mut JNIEnv, s: &str) -> jstring {
    match env.new_string(s) {
        Ok(o) => o.into_raw(),
        Err(_) => std::ptr::null_mut(),
    }
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeInit(
    mut env: JNIEnv,
    _class: JClass,
    data_dir: JString,
    user_file: JString,
) -> jboolean {
    let Some(dir) = jstring_to_rust(&mut env, &data_dir) else {
        set_error("dataDir 参数为空");
        return JNI_FALSE;
    };
    let user = jstring_to_rust(&mut env, &user_file).map(PathBuf::from);
    match Engine::load(std::path::Path::new(&dir), user, true) {
        Ok(engine) => {
            let mut guard = match state_lock().lock() {
                Ok(g) => g,
                Err(_) => {
                    set_error("引擎状态锁损坏");
                    return JNI_FALSE;
                }
            };
            *guard = Some(State {
                engine,
                key: String::new(),
                cands: Vec::new(),
                context: String::new(),
            });
            set_error("");
            JNI_TRUE
        }
        Err(e) => {
            set_error(e.to_string());
            JNI_FALSE
        }
    }
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeLastError(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let msg = LAST_ERROR
        .get_or_init(|| Mutex::new(String::new()))
        .lock()
        .map(|g| g.clone())
        .unwrap_or_default();
    rust_to_jstring(&mut env, &msg)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeRerankerEnabled(
    _env: JNIEnv,
    _class: JClass,
) -> jboolean {
    let enabled = state_lock()
        .lock()
        .ok()
        .and_then(|g| g.as_ref().map(|s| s.engine.reranker_enabled()))
        .unwrap_or(false);
    if enabled {
        JNI_TRUE
    } else {
        JNI_FALSE
    }
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeKey(
    mut env: JNIEnv,
    _class: JClass,
    codepoint: jint,
) -> jstring {
    let ch = match std::char::from_u32(codepoint as u32) {
        Some(c) => c,
        None => return rust_to_jstring(&mut env, ""),
    };
    let mapped = if ch.is_ascii_alphabetic() {
        Some(ch.to_ascii_lowercase())
    } else if ch == '\'' {
        Some('\'')
    } else {
        None
    };
    let out = {
        let mut guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_mut() {
            Some(st) => {
                if let Some(c) = mapped {
                    if st.key.chars().count() < MAX_KEY_LEN {
                        st.key.push(c);
                        refresh(st);
                    }
                }
                snapshot(st)
            }
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeBackspace(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let out = {
        let mut guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_mut() {
            Some(st) => {
                st.key.pop();
                refresh(st);
                snapshot(st)
            }
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeClear(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    if let Ok(mut guard) = state_lock().lock() {
        if let Some(st) = guard.as_mut() {
            st.key.clear();
            st.cands.clear();
        }
    }
    // 清空后状态串为空字符串（Java 侧 split 后 preedit 为空）。
    rust_to_jstring(&mut env, "")
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativePick(
    mut env: JNIEnv,
    _class: JClass,
    index: jint,
) -> jstring {
    let out = {
        let mut guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_mut() {
            Some(st) => {
                if st.key.is_empty() && st.cands.is_empty() {
                    String::new()
                } else if st.cands.is_empty() {
                    // 没有候选：把原始拼音字母直接上屏。
                    let raw = st.key.clone();
                    st.key.clear();
                    st.context.push_str(&raw);
                    raw
                } else if index < 0 || index as usize >= st.cands.len() {
                    String::new()
                } else {
                    let cand = st.cands[index as usize].clone();
                    if let Err(e) = st.engine.learn(&cand) {
                        eprintln!("[local-ime-android] 本地词频写入失败：{e}");
                    }
                    st.key.clear();
                    st.cands.clear();
                    st.context.push_str(&cand.text);
                    if st.context.chars().count() > 64 {
                        let keep = context_tail(&st.context, 64);
                        st.context = keep;
                    }
                    cand.text
                }
            }
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativePin(
    mut env: JNIEnv,
    _class: JClass,
    index: jint,
) -> jstring {
    let out = {
        let mut guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_mut() {
            Some(st) => {
                if index >= 0 && (index as usize) < st.cands.len() && !st.key.is_empty() {
                    let text = st.cands[index as usize].text.clone();
                    if let Err(e) = st.engine.pin(&st.key, &text) {
                        eprintln!("[local-ime-android] 固定候选写入失败：{e}");
                    }
                    refresh(st);
                }
                snapshot(st)
            }
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeDeleteCandidate(
    mut env: JNIEnv,
    _class: JClass,
    index: jint,
) -> jstring {
    let out = {
        let mut guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_mut() {
            Some(st) => {
                if index >= 0 && (index as usize) < st.cands.len() {
                    let text = st.cands[index as usize].text.clone();
                    if let Err(e) = st.engine.block(&text) {
                        eprintln!("[local-ime-android] 删除候选写入失败：{e}");
                    }
                    refresh(st);
                }
                snapshot(st)
            }
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}

#[no_mangle]
pub extern "system" fn Java_org_localime_LocalIme_nativeState(
    mut env: JNIEnv,
    _class: JClass,
) -> jstring {
    let out = {
        let guard = match state_lock().lock() {
            Ok(g) => g,
            Err(_) => return rust_to_jstring(&mut env, ""),
        };
        match guard.as_ref() {
            Some(st) => snapshot(st),
            None => String::new(),
        }
    };
    rust_to_jstring(&mut env, &out)
}