//! Windows TSF 文本服务（M1 骨架，windows-rs 0.61）。
//!
//! 行为：
//! - 选中本输入法后，字母被吞进组字串；组字串内联显示「拼音 + 候选列表」（骨架阶段不弹独立候选窗）。
//! - 数字 1-9 选候选；空格/回车上屏首选；退格删字母；Esc 取消组字。
//! - 每次选词回写 ime-core 的本地词频文件。
//!
//! 注意：这是骨架实现，尚未在真实桌面做过上机验证；安装脚本见 scripts/install-tsf.ps1。

#![cfg(windows)]

use std::sync::{Arc, Mutex};

mod attr;
mod popup;

use popup::CandidateWindow;

use windows::core::{implement, Interface, Ref, Result, BOOL, GUID, HRESULT, IUnknown};
use windows::Win32::Foundation::{
    CLASS_E_CLASSNOTAVAILABLE, CLASS_E_NOAGGREGATION, E_FAIL, LPARAM, POINT, RECT, WPARAM,
};
use windows::Win32::System::Com::{IClassFactory, IClassFactory_Impl};
use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, ITfComposition, ITfCompositionSink, ITfCompositionSink_Impl,
    ITfContext, ITfContextComposition, ITfDisplayAttributeInfo, ITfDisplayAttributeProvider,
    ITfDisplayAttributeProvider_Impl, ITfEditSession, ITfEditSession_Impl, ITfInsertAtSelection,
    ITfKeyEventSink, ITfKeyEventSink_Impl, ITfKeystrokeMgr, ITfRange, ITfTextInputProcessor,
    ITfTextInputProcessor_Impl, ITfThreadMgr, TF_ES_READWRITE, TF_ES_SYNC, TF_IAS_QUERYONLY,
};
use windows::Win32::UI::WindowsAndMessaging::GetCursorPos;

use ime_core::{Candidate, Engine};

/// 文本服务类 CLSID（自定，安装/卸载脚本里保持一致）。
const CLSID_TEXTSERVICE: GUID = GUID::from_u128(0xA7E3B1C2_5D4F_4E6A_9B8C_1D2E3F4A5B6C);
/// 语言配置（Profile）GUID。
const GUID_PROFILE: GUID = GUID::from_u128(0xB8F4C2D3_6E5A_4F7B_AC9D_2E3F4A5B6C7D);
/// {34745C63-B2F0-4784-8B67-5E12C8701A31}
const GUID_TFCAT_TIP_KEYBOARD: GUID = GUID::from_u128(0x34745C63_B2F0_4784_8B67_5E12C8701A31);
const LANGID_CHINESE_SIMPLIFIED: u16 = 0x0804;

const VK_BACK: u32 = 0x08;
const VK_RETURN: u32 = 0x0D;
const VK_ESCAPE: u32 = 0x1B;
const VK_SPACE: u32 = 0x20;
const VK_PRIOR: u32 = 0x21;
const VK_NEXT: u32 = 0x22;
const VK_OEM_COMMA: u32 = 0xBC;
const VK_OEM_PERIOD: u32 = 0xBE;
const VK_OEM_MINUS: u32 = 0xBD;
const VK_OEM_PLUS: u32 = 0xBB;
const VK_OEM_1: u32 = 0xBA; // ; :
const VK_OEM_2: u32 = 0xBF; // / ?
const PAGE_SIZE: usize = 9;

/// Ctrl/Alt/Win/Shift 等修饰键是否按下（高位置 1）。
fn mod_down(vk: u32) -> bool {
    unsafe { (GetKeyState(vk as i32) as u16 & 0x8000) != 0 }
}

fn dbg(msg: impl AsRef<str>) {
    if std::env::var_os("LOCAL_IME_DEBUG").is_some() {
        eprintln!("[local-ime-tsf] {}", msg.as_ref());
    }
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().collect()
}

enum EditAction {
    /// 用当前组字串刷新显示
    Update,
    /// 提交（上屏）文本
    Commit(String),
    /// 取消组字
    Cancel,
    /// 未组字时直接插入文本（中文标点等）
    Insert(String),
}

pub(crate) struct Inner {
    tid: u32,
    thread_mgr: Option<ITfThreadMgr>,
    key_sink: Option<ITfKeyEventSink>,
    comp_sink: Option<ITfCompositionSink>,
    engine: Option<Engine>,
    /// 当前组字拼音（小写字母）。
    key: String,
    cands: Vec<Candidate>,
    /// 候选分页（每页 9 个）
    page: usize,
    context: Option<ITfContext>,
    composition: Option<ITfComposition>,
    popup: Option<CandidateWindow>,
}

impl Inner {
    fn new() -> Self {
        Inner {
            tid: 0,
            thread_mgr: None,
            key_sink: None,
            comp_sink: None,
            engine: None,
            key: String::new(),
            cands: Vec::new(),
            page: 0,
            context: None,
            composition: None,
            popup: None,
        }
    }

    /// 组字串的显示文本：只显示拼音（候选在独立候选窗里）。
    fn preedit_text(&self) -> String {
        self.key.clone()
    }
}

/// 用同步读写编辑会话把改动写进 TSF 上下文。
fn request_edit(inner: &Arc<Mutex<Inner>>, ctx: &ITfContext, action: EditAction) {
    let tid = inner.lock().unwrap().tid;
    let session: ITfEditSession = EditSession { inner: Arc::clone(inner), action }.into();
    let _ = unsafe { ctx.RequestEditSession(tid, &session, TF_ES_SYNC | TF_ES_READWRITE) };
}

/// 鼠标点选候选窗里的第 `idx` 个候选：学习 + 清空组字 + 提交上屏。
/// 由候选窗 WndProc 调用（同一 UI 线程）。
pub(crate) fn popup_clicked(inner_arc: &Arc<Mutex<Inner>>, idx: usize) {
    let (ctx, text) = {
        let mut inner = inner_arc.lock().unwrap();
        let real = inner.page * PAGE_SIZE + idx;
        let Some(c) = inner.cands.get(real).cloned() else { return };
        if let Some(engine) = inner.engine.as_mut() {
            if let Err(e) = engine.learn(&c) {
                eprintln!("[local-ime-tsf] 本地词频写入失败：{e}");
            }
        }
        inner.key.clear();
        inner.cands.clear();
        inner.page = 0;
        (inner.context.clone(), c.text)
    };
    if let Some(ctx) = ctx {
        request_edit(inner_arc, &ctx, EditAction::Commit(text));
    }
}

#[implement(ITfEditSession)]
struct EditSession {
    inner: Arc<Mutex<Inner>>,
    action: EditAction,
}

/// 光标所在屏幕位置（候选窗左上角）。
/// 优先用 TSF 视图的 `ITfContextView::GetTextExt`（精确），其次焦点窗口光标位置，最后退回鼠标位置。
fn caret_pos(ctx: &ITfContext, ec: u32, range: &ITfRange) -> Option<(i32, i32)> {
    unsafe {
        if let Ok(view) = ctx.GetActiveView() {
            let mut rc = RECT::default();
            let mut clipped = BOOL::from(false);
            if view.GetTextExt(ec, range, &mut rc, &mut clipped).is_ok() && rc.right >= rc.left {
                return Some((rc.left, rc.bottom + 4));
            }
        }
        let focus = windows::Win32::UI::Input::KeyboardAndMouse::GetFocus();
        if !focus.0.is_null() {
            let mut pt = POINT::default();
            if windows::Win32::UI::WindowsAndMessaging::GetCaretPos(&mut pt).is_ok() {
                let _ = windows::Win32::Graphics::Gdi::ClientToScreen(focus, &mut pt);
                return Some((pt.x, pt.y + 24));
            }
        }
        let mut pt = POINT::default();
        if GetCursorPos(&mut pt).is_ok() {
            return Some((pt.x + 12, pt.y + 20));
        }
        None
    }
}

impl ITfEditSession_Impl for EditSession_Impl {
    fn DoEditSession(&self, ec: u32) -> Result<()> {
        let mut guard = self.inner.lock().unwrap();
        let inner = &mut *guard;
        match &self.action {
            EditAction::Update => {
                let text = inner.preedit_text();
                let wtext = wide(&text);
                let Some(ctx) = inner.context.clone() else {
                    return Err(E_FAIL.into());
                };
                if inner.composition.is_none() {
                    // 用 ITfInsertAtSelection 查询当前光标/选区处的范围，而不是文档开头。
                    let insert: ITfInsertAtSelection = match ctx.cast() {
                        Ok(v) => v,
                        Err(e) => { dbg(format!("QI ITfInsertAtSelection 失败 {e}")); return Err(e); }
                    };
                    let range: ITfRange = match unsafe { insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[]) } {
                        Ok(v) => v,
                        Err(e) => { dbg(format!("InsertTextAtSelection 失败 {e}")); return Err(e); }
                    };
                    let comp_mgr: ITfContextComposition = match ctx.cast() {
                        Ok(v) => v,
                        Err(e) => { dbg(format!("QI ITfContextComposition 失败 {e}")); return Err(e); }
                    };
                    let comp = match unsafe { comp_mgr.StartComposition(ec, &range, inner.comp_sink.as_ref()) } {
                        Ok(v) => v,
                        Err(e) => { dbg(format!("StartComposition 失败 {e}")); return Err(e); }
                    };
                    inner.composition = Some(comp);
                    dbg("StartComposition ok");
                }
                let last_range = if let Some(comp) = &inner.composition {
                    let range: ITfRange = match unsafe { comp.GetRange() } {
                        Ok(v) => v,
                        Err(e) => { dbg(format!("GetRange 失败 {e}")); return Err(e); }
                    };
                    if let Err(e) = unsafe { range.SetText(ec, 0, &wtext) } {
                        dbg(format!("SetText 失败 {e}"));
                        return Err(e);
                    }
                    attr::apply_display_attribute(&ctx, ec, &range);
                    dbg(format!("SetText ok text={}", text));
                    Some(range)
                } else {
                    None
                };
                // 独立候选窗：有候选就贴光标显示，否则隐藏。
                let Inner { popup, cands, page, .. } = &mut *inner;
                if let Some(pw) = popup.as_mut() {
                    if cands.is_empty() {
                        pw.hide();
                    } else {
                        let max_page = (cands.len() - 1) / PAGE_SIZE;
                        if *page > max_page {
                            *page = max_page;
                        }
                        let start = *page * PAGE_SIZE;
                        let items: Vec<String> = cands
                            .iter()
                            .skip(start)
                            .take(PAGE_SIZE)
                            .enumerate()
                            .map(|(i, c)| format!("{}.{}", i + 1, c.text))
                            .collect();
                        let (x, y) = last_range
                            .as_ref()
                            .and_then(|r| caret_pos(&ctx, ec, r))
                            .unwrap_or((600, 400));
                        let pages = (cands.len() + PAGE_SIZE - 1) / PAGE_SIZE;
                        let label = if pages > 1 { Some(format!("‹ {}/{} ›", *page + 1, pages)) } else { None };
                        pw.update(&items, label.as_deref(), x, y);
                    }
                }
                Ok(())
            }
            EditAction::Commit(text) => {
                let wtext = wide(text);
                if let Some(p) = inner.popup.as_mut() {
                    p.hide();
                }
                finish(&mut inner.composition, ec, Some(&wtext))
            }
            EditAction::Cancel => {
                if let Some(p) = inner.popup.as_mut() {
                    p.hide();
                }
                finish(&mut inner.composition, ec, None)
            }
            EditAction::Insert(text) => {
                let wtext = wide(text);
                if let Some(p) = inner.popup.as_mut() {
                    p.hide();
                }
                if let Some(ctx) = inner.context.clone() {
                    match ctx.cast::<ITfInsertAtSelection>() {
                        Ok(insert) => {
                            // 先用 QUERYONLY 拿到选区范围，再用 SetText 写入（对齐已有组字路径）
                            match unsafe { insert.InsertTextAtSelection(ec, TF_IAS_QUERYONLY, &[]) } {
                                Ok(range) => {
                                    if let Err(e) = unsafe { range.SetText(ec, 0, &wtext) } {
                                        dbg(format!("标点 SetText 失败 {e}"));
                                    } else {
                                        dbg("Insert ok 标点已插入");
                                    }
                                }
                                Err(e) => dbg(format!("InsertTextAtSelection 取范围失败 {e}")),
                            }
                        }
                        Err(e) => dbg(format!("QI ITfInsertAtSelection 失败 {e}")),
                    }
                }
                Ok(())
            }
        }
    }
}

/// 结束组字：`wtext` 为 Some 时把组字范围替换为上屏文本，否则清空。
fn finish(composition: &mut Option<ITfComposition>, ec: u32, wtext: Option<&[u16]>) -> Result<()> {
    let Some(comp) = composition.take() else { return Ok(()) };
    if let Ok(range) = unsafe { comp.GetRange() } {
        let _ = unsafe { range.SetText(ec, 0, wtext.unwrap_or(&[])) };
    }
    unsafe { comp.EndComposition(ec) }
}

impl ITfDisplayAttributeProvider_Impl for TextService_Impl {
    fn EnumDisplayAttributeInfo(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        attr::enum_attributes()
    }

    fn GetDisplayAttributeInfo(&self, guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
        attr::get_attribute(guid)
    }
}

impl ITfCompositionSink_Impl for TextService_Impl {
    fn OnCompositionTerminated(&self, _ecwrite: u32, _pcomposition: Ref<'_, ITfComposition>) -> Result<()> {
        dbg("OnCompositionTerminated（组字被终止）");
        let mut inner = self.inner.lock().unwrap();
        inner.composition = None;
        inner.key.clear();
        inner.cands.clear();
        if let Some(p) = inner.popup.as_mut() {
            p.hide();
        }
        Ok(())
    }
}

#[implement(
    ITfTextInputProcessor,
    ITfKeyEventSink,
    ITfCompositionSink,
    ITfDisplayAttributeProvider
)]
struct TextService {
    inner: Arc<Mutex<Inner>>,
}

fn resolve_data_dir() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("LOCAL_IME_DATA") {
        return dir.into();
    }
    // 默认：DLL 同级的 data 目录
    if let Ok(exe) = std::env::current_exe() {
        if let Some(dir) = exe.parent() {
            return dir.join("data");
        }
    }
    "data".into()
}

fn resolve_user_file() -> Option<std::path::PathBuf> {
    let base = std::env::var_os("LOCALAPPDATA")?;
    Some(std::path::PathBuf::from(base).join("local-ime").join("user_model.json"))
}

impl ITfTextInputProcessor_Impl for TextService_Impl {
    fn Activate(&self, ptim: Ref<'_, ITfThreadMgr>, tid: u32) -> Result<()> {
        let (tm, sink) = {
            let mut inner = self.inner.lock().unwrap();
            inner.tid = tid;
            inner.thread_mgr = ptim.as_ref().cloned();
            inner.engine = Engine::load(&resolve_data_dir(), resolve_user_file(), true).ok();
            dbg(format!("Activate tid={tid} data={} engine_ok={}", resolve_data_dir().display(), inner.engine.is_some()));
            inner.popup = CandidateWindow::new(Arc::downgrade(&self.inner));
            if inner.engine.is_none() {
                eprintln!(
                    "[local-ime-tsf] 引擎未加载：请确认 {} 下有 lexicon.bin",
                    resolve_data_dir().display()
                );
            }
            (inner.thread_mgr.clone(), inner.key_sink.clone())
        };
        if let (Some(tm), Some(sink)) = (tm, sink) {
            if let Ok(ks) = tm.cast::<ITfKeystrokeMgr>() {
                let hr = unsafe { ks.AdviseKeyEventSink(tid, &sink, true) };
                dbg(format!("AdviseKeyEventSink tid={tid} => {hr:?}"));
            }
        }
        Ok(())
    }

    fn Deactivate(&self) -> Result<()> {
        dbg("Deactivate");
        let (tm, tid) = {
            let mut inner = self.inner.lock().unwrap();
            inner.key.clear();
            inner.cands.clear();
            inner.composition = None;
            inner.context = None;
            inner.engine = None;
            if let Some(mut p) = inner.popup.take() {
                p.destroy();
            }
            (inner.thread_mgr.take(), inner.tid)
        };
        if let Some(tm) = tm {
            if let Ok(ks) = tm.cast::<ITfKeystrokeMgr>() {
                let _ = unsafe { ks.UnadviseKeyEventSink(tid) };
            }
        }
        Ok(())
    }
}

impl TextService_Impl {
    /// 是否需要吞掉这个按键。
    fn wants_key(&self, vk: u32) -> bool {
        let inner = self.inner.lock().unwrap();
        let composing = !inner.key.is_empty();
        let has_cands = !inner.cands.is_empty();
        // 组字时：Ctrl+数字 = 删除该候选，Ctrl+Shift+数字 = 固定该候选到首位
        if composing && has_cands
            && !mod_down(0x12) && !mod_down(0x5B) && !mod_down(0x5C)
            && mod_down(0x11)
            && (0x31..=0x39).contains(&vk)
        {
            return true;
        }
        // Ctrl/Alt/Win 组合键（Ctrl+C、Ctrl+N、Alt+Tab、Win+…）一律不拦截
        if mod_down(0x11) || mod_down(0x12) || mod_down(0x5B) || mod_down(0x5C) {
            return false;
        }
        match vk {
            // Shift+字母直接输入大写英文，不组拼音
            0x41..=0x5A => inner.engine.is_some() && !mod_down(0x10),
            0x31..=0x39 => (composing && has_cands) || (vk == 0x31 && !composing && mod_down(0x10)),
            VK_SPACE | VK_ESCAPE | VK_BACK => composing,
            VK_RETURN => composing && has_cands,
            // 候选超过一页时：PageUp/PageDown 或 - / = 翻页
            VK_PRIOR | VK_NEXT | VK_OEM_MINUS | VK_OEM_PLUS => composing && inner.cands.len() > PAGE_SIZE,
            // 未组字且没按 Shift：逗号、句号转中文标点
            VK_OEM_COMMA | VK_OEM_PERIOD => !composing && !mod_down(0x10),
            // 未组字：; : → ；：，/ ? → 、？
            VK_OEM_1 | VK_OEM_2 => !composing,
            _ => false,
        }
    }

    /// 重新求解候选并刷新组字显示。
    fn refresh(&self, ctx: &ITfContext) {
        {
            let mut inner = self.inner.lock().unwrap();
            let key = inner.key.clone();
            let cands = match inner.engine.as_mut() {
                Some(engine) => engine.candidates(&key, "", PAGE_SIZE * 5),
                None => Vec::new(),
            };
            inner.cands = cands;
            inner.context = Some(ctx.clone());
        }
        request_edit(&self.inner, ctx, EditAction::Update);
    }

    fn commit(&self, ctx: &ITfContext, index: usize) {
        let committed = {
            let mut inner = self.inner.lock().unwrap();
            dbg(format!("commit idx={index} cands={:?}", inner.cands.iter().take(5).map(|c| c.text.clone()).collect::<Vec<_>>()));
            let Some(c) = inner.cands.get(index).cloned() else { return };
            if let Some(engine) = inner.engine.as_mut() {
                if let Err(e) = engine.learn(&c) {
                    eprintln!("[local-ime-tsf] 本地词频写入失败：{e}");
                }
            }
            inner.key.clear();
            inner.cands.clear();
            inner.page = 0;
            inner.context = None;
            c.text
        };
        request_edit(&self.inner, ctx, EditAction::Commit(committed));
    }

    /// Ctrl+数字：删除当前页第 index 个候选（写入本地 blocked，以后不再出现）。
    fn block_candidate(&self, ctx: &ITfContext, index: usize) {
        {
            let mut inner = self.inner.lock().unwrap();
            let Some(c) = inner.cands.get(index).cloned() else { return };
            if let Some(engine) = inner.engine.as_mut() {
                if let Err(e) = engine.block(&c.text) {
                    eprintln!("[local-ime-tsf] 删除候选写入失败：{e}");
                }
            }
        }
        self.refresh(ctx);
    }

    /// Ctrl+Shift+数字：把当前页第 index 个候选固定到当前拼音首位（写入本地 pinned）。
    fn pin_candidate(&self, ctx: &ITfContext, index: usize) {
        {
            let mut inner = self.inner.lock().unwrap();
            let Some(c) = inner.cands.get(index).cloned() else { return };
            let key = inner.key.clone();
            if let Some(engine) = inner.engine.as_mut() {
                if let Err(e) = engine.pin(&key, &c.text) {
                    eprintln!("[local-ime-tsf] 固定候选写入失败：{e}");
                }
            }
            inner.page = 0;
        }
        self.refresh(ctx);
    }

    /// 未组字时直接上屏一段文本（中文标点）。
    fn insert_text(&self, ctx: &ITfContext, text: &str) {
        self.inner.lock().unwrap().context = Some(ctx.clone());
        request_edit(&self.inner, ctx, EditAction::Insert(text.to_string()));
    }

    fn cancel(&self, ctx: &ITfContext) {
        {
            let mut inner = self.inner.lock().unwrap();
            inner.key.clear();
            inner.cands.clear();
            inner.page = 0;
            inner.context = None;
        }
        request_edit(&self.inner, ctx, EditAction::Cancel);
    }
}

impl ITfKeyEventSink_Impl for TextService_Impl {
    fn OnSetFocus(&self, fforeground: BOOL) -> Result<()> {
        dbg(format!("OnSetFocus fg={}", fforeground.as_bool()));
        Ok(())
    }

    fn OnTestKeyDown(&self, _pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let w = self.wants_key(wparam.0 as u32);
        dbg(format!("OnTestKeyDown vk={:#x} => {w}", wparam.0));
        Ok(BOOL::from(w))
    }

    fn OnTestKeyUp(&self, _pic: Ref<'_, ITfContext>, _wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }

    fn OnKeyDown(&self, pic: Ref<'_, ITfContext>, wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        let vk = wparam.0 as u32;
        let Some(ctx) = pic.as_ref() else { return Ok(BOOL::from(false)) };
        dbg(format!("OnKeyDown vk={vk:#x}"));
        if !self.wants_key(vk) {
            return Ok(BOOL::from(false));
        }
        match vk {
            0x41..=0x5A => {
                {
                    let mut inner = self.inner.lock().unwrap();
                    inner.key.push((b'a' + (vk as u8 - b'A')) as char);
                    inner.page = 0;
                }
                self.refresh(ctx);
            }
            VK_BACK => {
                let still_composing = {
                    let mut inner = self.inner.lock().unwrap();
                    inner.key.pop();
                    !inner.key.is_empty()
                };
                if still_composing {
                    self.inner.lock().unwrap().page = 0;
                    self.refresh(ctx);
                } else {
                    self.cancel(ctx);
                }
            }
            0x31..=0x39 => {
                let composing = !self.inner.lock().unwrap().key.is_empty();
                if !composing {
                    // 未组字时只有 Shift+1 会进来：输出全角感叹号
                    self.insert_text(ctx, "！");
                } else {
                    let page = self.inner.lock().unwrap().page;
                    let idx = page * PAGE_SIZE + (vk - 0x31) as usize;
                    if mod_down(0x11) {
                        if mod_down(0x10) {
                            self.pin_candidate(ctx, idx);
                        } else {
                            self.block_candidate(ctx, idx);
                        }
                    } else {
                        self.commit(ctx, idx);
                    }
                }
            }
            VK_OEM_1 => {
                let t = if mod_down(0x10) { "：" } else { "；" };
                self.insert_text(ctx, t);
            }
            VK_OEM_2 => {
                let t = if mod_down(0x10) { "？" } else { "、" };
                self.insert_text(ctx, t);
            }
            VK_PRIOR | VK_OEM_MINUS => {
                let changed = {
                    let mut inner = self.inner.lock().unwrap();
                    let old = inner.page;
                    inner.page = inner.page.saturating_sub(1);
                    inner.page != old
                };
                if changed {
                    self.refresh(ctx);
                }
            }
            VK_NEXT | VK_OEM_PLUS => {
                let changed = {
                    let mut inner = self.inner.lock().unwrap();
                    let total = inner.cands.len();
                    let old = inner.page;
                    if (inner.page + 1) * PAGE_SIZE < total {
                        inner.page += 1;
                    }
                    inner.page != old
                };
                if changed {
                    self.refresh(ctx);
                }
            }
            VK_OEM_COMMA | VK_OEM_PERIOD => {
                let text = if vk == VK_OEM_COMMA { "，" } else { "。" };
                self.insert_text(ctx, text);
            }
            VK_SPACE | VK_RETURN => {
                self.commit(ctx, 0);
            }
            VK_ESCAPE => {
                self.cancel(ctx);
            }
            _ => return Ok(BOOL::from(false)),
        }
        Ok(BOOL::from(true))
    }

    fn OnKeyUp(&self, _pic: Ref<'_, ITfContext>, _wparam: WPARAM, _lparam: LPARAM) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }

    fn OnPreservedKey(&self, _pic: Ref<'_, ITfContext>, _rguid: *const GUID) -> Result<BOOL> {
        Ok(BOOL::from(false))
    }
}

#[implement(IClassFactory)]
struct ClassFactory;

impl IClassFactory_Impl for ClassFactory_Impl {
    fn CreateInstance(
        &self,
        punkouter: Ref<'_, IUnknown>,
        riid: *const GUID,
        ppvobject: *mut *mut core::ffi::c_void,
    ) -> Result<()> {
        if punkouter.as_ref().is_some() {
            return Err(CLASS_E_NOAGGREGATION.into());
        }
        unsafe {
            let inner = Arc::new(Mutex::new(Inner::new()));
            let svc = TextService { inner: Arc::clone(&inner) };
            let unknown: IUnknown = svc.into();
            // 预先把接口指针交给 Inner，供 Activate/StartComposition 使用，避免在实现体里自转换。
            {
                let mut g = inner.lock().unwrap();
                g.comp_sink = unknown.cast::<ITfCompositionSink>().ok();
                g.key_sink = unknown.cast::<ITfKeyEventSink>().ok();
            }
            let _ = unknown.query(riid, ppvobject);
        }
        Ok(())
    }

    fn LockServer(&self, _flock: BOOL) -> Result<()> {
        Ok(())
    }
}

#[no_mangle]
pub extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut core::ffi::c_void,
) -> HRESULT {
    unsafe {
        if rclsid.is_null() || ppv.is_null() || *rclsid != CLSID_TEXTSERVICE {
            return CLASS_E_CLASSNOTAVAILABLE;
        }
        *ppv = std::ptr::null_mut();
        let factory: IClassFactory = ClassFactory.into();
        let unknown: IUnknown = match factory.cast() {
            Ok(u) => u,
            Err(e) => return e.code(),
        };
        unknown.query(riid, ppv)
    }
}

#[no_mangle]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    // 骨架实现：不主动卸载 DLL（返回 S_FALSE）。
    HRESULT(1)
}

/// 由 regsvr32 调用：向 TSF 注册/反注册文本服务与键盘类别（COM 注册表项由安装脚本写入 HKCU）。
#[no_mangle]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    match register_profiles(true) {
        Ok(()) => HRESULT(0),
        Err(e) => {
            eprintln!("[local-ime-tsf] 注册失败：{e}");
            HRESULT(0x80004005u32 as i32)
        }
    }
}

#[no_mangle]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    match register_profiles(false) {
        Ok(()) => HRESULT(0),
        Err(e) => {
            eprintln!("[local-ime-tsf] 反注册失败：{e}");
            HRESULT(0x80004005u32 as i32)
        }
    }
}

fn register_profiles(add: bool) -> Result<()> {
    use windows::Win32::System::Com::{CoCreateInstance, CLSCTX_INPROC_SERVER};
    use windows::Win32::UI::Input::KeyboardAndMouse::HKL;
    use windows::Win32::UI::Input::KeyboardAndMouse::GetKeyState;
use windows::Win32::UI::TextServices::{ITfCategoryMgr, ITfInputProcessorProfileMgr};

    // TSF 管理器对象的 CLSID（windows crate 未导出，按系统已知 GUID 创建）。
    const CLSID_TF_IP_PROFILES: GUID = GUID::from_u128(0x33C53A50_F456_4884_B049_85FD643ECFED);
    const CLSID_TF_CATEGORY_MGR: GUID = GUID::from_u128(0xA4B544A1_438D_4B41_9325_869523E2D6C7);

    unsafe {
        if add {
            let prof_mgr: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_IP_PROFILES, None, CLSCTX_INPROC_SERVER)?;
            let desc = wide("本地拼音（local-ime）");
            prof_mgr.RegisterProfile(
                &CLSID_TEXTSERVICE,
                LANGID_CHINESE_SIMPLIFIED,
                &GUID_PROFILE,
                &desc,
                &[],
                0,
                HKL(core::ptr::null_mut()),
                0,
                true,
                0,
            )?;
            let cat: ITfCategoryMgr =
                CoCreateInstance(&CLSID_TF_CATEGORY_MGR, None, CLSCTX_INPROC_SERVER)?;
            // 第三个参数应为文本服务 CLSID（Microsoft SampleIME 约定），不是 Profile GUID
            cat.RegisterCategory(
                &CLSID_TEXTSERVICE,
                &GUID_TFCAT_TIP_KEYBOARD,
                &CLSID_TEXTSERVICE,
            )?;
            // 注册为显示属性提供者（组字下划线样式）。
            use windows::Win32::UI::TextServices::GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER;
            let _ = cat.RegisterCategory(
                &CLSID_TEXTSERVICE,
                &GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
                &CLSID_TEXTSERVICE,
            );
        } else {
            let prof_mgr: ITfInputProcessorProfileMgr =
                CoCreateInstance(&CLSID_TF_IP_PROFILES, None, CLSCTX_INPROC_SERVER)?;
            let _ = prof_mgr.UnregisterProfile(&CLSID_TEXTSERVICE, LANGID_CHINESE_SIMPLIFIED, &GUID_PROFILE, 0);
            if let Ok(cat) =
                CoCreateInstance::<_, ITfCategoryMgr>(&CLSID_TF_CATEGORY_MGR, None, CLSCTX_INPROC_SERVER)
            {
                let _ = cat.UnregisterCategory(
                    &CLSID_TEXTSERVICE,
                    &GUID_TFCAT_TIP_KEYBOARD,
                    &CLSID_TEXTSERVICE,
                );
                use windows::Win32::UI::TextServices::GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER;
                let _ = cat.UnregisterCategory(
                    &CLSID_TEXTSERVICE,
                    &GUID_TFCAT_DISPLAYATTRIBUTEPROVIDER,
                    &CLSID_TEXTSERVICE,
                );
            }
        }
    }
    Ok(())
}