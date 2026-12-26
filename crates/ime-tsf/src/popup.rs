//! Win32 悬浮候选窗（无激活、置顶、单行横向排列）。
//!
//! 说明：这是 TSF 宿主自绘的轻量窗口，不接收焦点（WS_EX_NOACTIVATE），点击穿透行为由系统处理；
//! 骨架阶段只展示候选，不支持鼠标点选。

#![cfg(windows)]

use std::sync::{Mutex, Once, Weak};

use crate::Inner;
use windows::core::{w, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HINSTANCE, HWND, LPARAM, LRESULT, RECT, SIZE, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BeginPaint, CreateFontW, CreateSolidBrush, DeleteObject, DrawTextW, EndPaint, FillRect,
    GetDC, GetTextExtentPoint32W, InvalidateRect, ReleaseDC, SelectObject, SetBkMode, SetTextColor,
    CLEARTYPE_QUALITY, CLIP_DEFAULT_PRECIS, DEFAULT_CHARSET, DRAW_TEXT_FORMAT, DT_LEFT,
    DT_NOPREFIX, DT_RIGHT, DT_SINGLELINE, DT_VCENTER, HBRUSH, HFONT, HGDIOBJ, OUT_DEFAULT_PRECIS,
    PAINTSTRUCT, TRANSPARENT,
};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetClientRect, LoadCursorW, RegisterClassExW,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, CS_HREDRAW, GWLP_USERDATA, HWND_TOPMOST, IDC_ARROW,
    SWP_NOACTIVATE, SWP_SHOWWINDOW, SW_HIDE, WINDOW_EX_STYLE, WINDOW_STYLE, WM_ERASEBKGND,
    WM_LBUTTONDOWN, WM_MOUSEACTIVATE, WM_NCDESTROY, WM_PAINT, WNDCLASSEXW, WS_BORDER,
    WS_EX_NOACTIVATE, WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_POPUP,
};

const FONT_NAME: PCWSTR = w!("Microsoft YaHei");
const TEXT_COLOR: COLORREF = COLORREF(0x0020_201e); // RGB(30,30,30)
const FIRST_COLOR: COLORREF = COLORREF(0x0014_50e6); // RGB(230,80,20)
const BG_COLOR: COLORREF = COLORREF(0x00ff_ffff);
const PAGE_COLOR: COLORREF = COLORREF(0x0088_8888); // 页码灰色

const PAD_X: i32 = 10;
const PAD_Y: i32 = 6;
const GAP: i32 = 14;
const FONT_HEIGHT: i32 = -18;

struct PopupState {
    items: Vec<Vec<u16>>,
    widths: Vec<i32>,
    /// 每个候选的点击热区（x0, x1），客户区坐标。
    ranges: Vec<(i32, i32)>,
    /// 右下角页码提示（如 "1/5"），空则隐藏
    page_label: Vec<u16>,
    label_w: i32,
    font: HFONT,
    bg: HBRUSH,
    line_h: i32,
    /// 回指输入法服务，用于鼠标点选后提交候选（弱引用避免循环）。
    inner: Weak<Mutex<Inner>>,
}

static REGISTER_ONCE: Once = Once::new();

fn ensure_class(hinstance: HINSTANCE) {
    REGISTER_ONCE.call_once(|| unsafe {
        let wc = WNDCLASSEXW {
            cbSize: std::mem::size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW,
            lpfnWndProc: Some(wnd_proc),
            hInstance: hinstance,
            hCursor: LoadCursorW(None, IDC_ARROW).unwrap_or_default(),
            lpszClassName: w!("LocalImeCandidateWindow"),
            ..Default::default()
        };
        RegisterClassExW(&wc);
    });
}

unsafe extern "system" fn wnd_proc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_PAINT => {
            let mut ps = PAINTSTRUCT::default();
            let hdc = BeginPaint(hwnd, &mut ps);
            let mut rc = RECT::default();
            let _ = GetClientRect(hwnd, &mut rc);
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut PopupState;
            if !ptr.is_null() {
                let state = &mut *ptr;
                let _ = FillRect(hdc, &rc, state.bg);
                let _ = SelectObject(hdc, HGDIOBJ(state.font.0));
                let _ = SetBkMode(hdc, TRANSPARENT);
                let mut x = PAD_X;
                for (i, item) in state.items.iter_mut().enumerate() {
                    let _ = SetTextColor(hdc, if i == 0 { FIRST_COLOR } else { TEXT_COLOR });
                    let mut item_rc = RECT { left: x, top: PAD_Y, right: rc.right - PAD_X, bottom: rc.bottom - PAD_Y };
                    let flags = DRAW_TEXT_FORMAT(
                        DT_LEFT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0,
                    );
                    let _ = DrawTextW(hdc, item.as_mut_slice(), &mut item_rc, flags);
                    x += state.widths.get(i).copied().unwrap_or(0) + GAP;
                }
                if !state.page_label.is_empty() {
                    let _ = SetTextColor(hdc, PAGE_COLOR);
                    let mut label_rc = RECT {
                        left: x,
                        top: PAD_Y,
                        right: rc.right - PAD_X,
                        bottom: rc.bottom - PAD_Y,
                    };
                    let flags = DRAW_TEXT_FORMAT(
                        DT_RIGHT.0 | DT_VCENTER.0 | DT_SINGLELINE.0 | DT_NOPREFIX.0,
                    );
                    let _ = DrawTextW(hdc, state.page_label.as_mut_slice(), &mut label_rc, flags);
                }
            }
            let _ = EndPaint(hwnd, &ps);
            LRESULT(0)
        }
        WM_ERASEBKGND => LRESULT(1),
        // 点候选窗不抢焦点。
        WM_MOUSEACTIVATE => LRESULT(3), // MA_NOACTIVATE
        WM_LBUTTONDOWN => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut PopupState;
            if !ptr.is_null() {
                let state = &*ptr;
                let x = (lp.0 & 0xffff) as i16 as i32;
                if let Some(idx) = state.ranges.iter().position(|&(a, b)| x >= a && x <= b) {
                    if let Some(arc) = state.inner.upgrade() {
                        crate::popup_clicked(&arc, idx);
                    }
                }
            }
            LRESULT(0)
        }
        WM_NCDESTROY => {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(hwnd, GWLP_USERDATA)
                as *mut PopupState;
            if !ptr.is_null() {
                let state = Box::from_raw(ptr);
                let _ = DeleteObject(HGDIOBJ(state.font.0));
                let _ = DeleteObject(HGDIOBJ(state.bg.0));
                let _ = SetWindowLongPtrW(hwnd, GWLP_USERDATA, 0);
            }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

pub struct CandidateWindow {
    hwnd: HWND,
}

impl CandidateWindow {
    /// 创建隐藏的候选窗（必须在有消息循环的 UI 线程调用，TSF 线程满足）。
    pub fn new(inner: Weak<Mutex<Inner>>) -> Option<Self> {
        unsafe {
            let hmodule = GetModuleHandleW(None).ok()?;
            let hinstance = HINSTANCE(hmodule.0);
            ensure_class(hinstance);
            let hwnd = CreateWindowExW(
                WINDOW_EX_STYLE(WS_EX_NOACTIVATE.0 | WS_EX_TOPMOST.0 | WS_EX_TOOLWINDOW.0),
                w!("LocalImeCandidateWindow"),
                w!("local-ime candidates"),
                WINDOW_STYLE(WS_POPUP.0 | WS_BORDER.0),
                0,
                0,
                10,
                10,
                None,
                None,
                Some(hinstance),
                None,
            )
            .ok()?;
            let font = CreateFontW(
                FONT_HEIGHT,
                0,
                0,
                0,
                500,
                0,
                0,
                0,
                DEFAULT_CHARSET,
                OUT_DEFAULT_PRECIS,
                CLIP_DEFAULT_PRECIS,
                CLEARTYPE_QUALITY,
                0,
                FONT_NAME,
            );
            let bg = CreateSolidBrush(BG_COLOR);
            let state = Box::new(PopupState {
                items: Vec::new(),
                widths: Vec::new(),
                ranges: Vec::new(),
                page_label: Vec::new(),
                label_w: 0,
                font,
                bg,
                line_h: -FONT_HEIGHT,
                inner,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Box::into_raw(state) as isize);
            Some(CandidateWindow { hwnd })
        }
    }


        /// 更新候选内容并显示在 (x, y)（屏幕坐标，窗口左上角）；`page_label` 为 None 时不显示页码。
    pub fn update(&mut self, items: &[String], page_label: Option<&str>, x: i32, y: i32) {
        unsafe {
            let ptr = windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(self.hwnd, GWLP_USERDATA)
                as *mut PopupState;
            if ptr.is_null() {
                return;
            }
            let state = &mut *ptr;
            state.items = items.iter().map(|s| s.encode_utf16().collect()).collect();
            state.page_label = page_label.map(|s| s.encode_utf16().collect()).unwrap_or_default();
            state.widths.clear();
            let hdc = GetDC(Some(self.hwnd));
            let _ = SelectObject(hdc, HGDIOBJ(state.font.0));
            let mut total_w = PAD_X * 2;
            let mut max_h = state.line_h;
            state.ranges.clear();
            let mut cx = PAD_X;
            for item in &state.items {
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(hdc, item.as_slice(), &mut size);
                state.widths.push(size.cx);
                state.ranges.push((cx, cx + size.cx));
                cx += size.cx + GAP;
                total_w += size.cx + GAP;
                if size.cy > max_h {
                    max_h = size.cy;
                }
            }
            if !state.items.is_empty() {
                total_w -= GAP;
            }
            state.label_w = 0;
            if !state.page_label.is_empty() {
                let mut size = SIZE::default();
                let _ = GetTextExtentPoint32W(hdc, state.page_label.as_slice(), &mut size);
                state.label_w = size.cx;
                total_w += GAP * 2 + size.cx;
            }
            let _ = ReleaseDC(Some(self.hwnd), hdc);
            let h = max_h + PAD_Y * 2;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), x, y, total_w.max(20), h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(self.hwnd), None, true);
        }
    }

    pub fn hide(&mut self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
    }

    /// 销毁窗口（释放 PopupState 由 WM_NCDESTROY 完成）。
    pub fn destroy(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
            self.hwnd = HWND::default();
        }
    }
}