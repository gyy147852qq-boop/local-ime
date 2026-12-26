//! Windows TSF 真机测试宿主：建一个 RichEdit 文本框，激活「本地拼音（local-ime）」Profile，
//! 然后按命令行脚本注入按键并读回文本 / 截屏。
//!
//! 用法： ime-tsf-harness.exe type:nihao sleep:500 text: shot:C:\tmp\a.bmp vk:space sleep:400 text: quit
//! 步骤： type:<ascii> 逐键输入；vk:space|return|esc|back|1..9；sleep:<ms>；text: 打印文本框内容；
//!       shot:<bmp路径> 全屏截图；quit 退出。
#![cfg(windows)]

use std::cell::RefCell;
use std::ffi::c_void;
use std::fs::File;
use std::io::Write as _;
use std::sync::atomic::{AtomicIsize, Ordering};
use std::thread;
use std::time::Duration;

use windows::core::{w, GUID, PCWSTR};
use windows::Win32::Foundation::{HINSTANCE, HWND, LPARAM, LRESULT, WPARAM};
use windows::Win32::Graphics::Gdi::{
    BitBlt, CreateCompatibleBitmap, CreateCompatibleDC, CreateDCW, DeleteDC, DeleteObject, GetDIBits,
    SelectObject, BITMAPINFO, BITMAPINFOHEADER, BI_RGB, DIB_RGB_COLORS, HDC, SRCCOPY,
};
use windows::Win32::System::Com::{CoCreateInstance, CoInitializeEx, CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED};
use windows::Win32::System::LibraryLoader::{GetModuleHandleW, LoadLibraryW};
use windows::Win32::System::Threading::{AttachThreadInput, GetCurrentThreadId};
use windows::Win32::UI::Input::KeyboardAndMouse::{
    MapVirtualKeyW, SendInput, SetFocus, HKL, INPUT, INPUT_0, INPUT_KEYBOARD, KEYBDINPUT, KEYEVENTF_KEYUP,
    MAP_VIRTUAL_KEY_TYPE, VIRTUAL_KEY,
};
use windows::Win32::UI::TextServices::{
    ITfInputProcessorProfileMgr, ITfThreadMgr, TF_INPUTPROCESSORPROFILE, TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
    TF_IPPMF_FORPROCESS, TF_PROFILETYPE_INPUTPROCESSOR,
};
use windows::Win32::UI::WindowsAndMessaging::{
    BringWindowToTop, CreateWindowExW, DefWindowProcW, DispatchMessageW, GetClientRect, GetForegroundWindow,
    GetMessageW, GetSystemMetrics, GetWindowThreadProcessId, MoveWindow, PostMessageW, RegisterClassW,
    SendMessageW, SetForegroundWindow, ShowWindow, TranslateMessage, WM_CANCELMODE, SW_SHOWNOACTIVATE, WS_EX_TOOLWINDOW, ES_AUTOVSCROLL,
    ES_MULTILINE, MSG, SM_CXSCREEN, SM_CYSCREEN, SW_SHOW, WINDOW_EX_STYLE, WINDOW_STYLE, WM_CLOSE, WM_DESTROY,
    WM_GETTEXT, WM_GETTEXTLENGTH, WM_SIZE, WNDCLASSW, WS_CHILD, WS_OVERLAPPEDWINDOW, WS_VISIBLE, WS_VSCROLL,
};

const CLSID_TEXTSERVICE: GUID = GUID::from_u128(0xA7E3B1C2_5D4F_4E6A_9B8C_1D2E3F4A5B6C);
const GUID_PROFILE: GUID = GUID::from_u128(0xB8F4C2D3_6E5A_4F7B_AC9D_2E3F4A5B6C7D);
const CLSID_TF_IP_PROFILES: GUID = GUID::from_u128(0x33C53A50_F456_4884_B049_85FD643ECFED);
const LANGID_ZH_CN: u16 = 0x0804;
const WM_APP_FOCUS: u32 = 0x8000 + 1;
const WM_APP_ACTIVATE: u32 = 0x8000 + 2;

static MAIN_HWND: AtomicIsize = AtomicIsize::new(0);
static EDIT_HWND: AtomicIsize = AtomicIsize::new(0);

thread_local! {
    static COM_STATE: RefCell<Option<(ITfThreadMgr, ITfInputProcessorProfileMgr)>> = const { RefCell::new(None) };
}

unsafe extern "system" fn wndproc(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    match msg {
        WM_SIZE => {
            let e = HWND(EDIT_HWND.load(Ordering::Relaxed) as *mut c_void);
            if !e.0.is_null() {
                let mut rc = windows::Win32::Foundation::RECT::default();
                let _ = GetClientRect(hwnd, &mut rc);
                let _ = MoveWindow(e, 0, 0, rc.right - rc.left, rc.bottom - rc.top, true);
            }
            LRESULT(0)
        }
        WM_APP_FOCUS => {
            let e = HWND(EDIT_HWND.load(Ordering::Relaxed) as *mut c_void);
            let _ = SetFocus(Some(e));
            println!(
                "[harness] WM_APP_FOCUS: focus_is_edit={} fg_is_host={}",
                windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == e,
                GetForegroundWindow() == hwnd
            );
            LRESULT(0)
        }
        WM_APP_ACTIVATE => {
            run_activate(hwnd);
            LRESULT(0)
        }
        WM_APP_SHOT => {
            let p = String::from_utf16_lossy(std::slice::from_raw_parts(wp.0 as *const u16, lp.0 as usize));
            match shot(&p) {
                Ok(()) => println!("[shot] {p}"),
                Err(e) => println!("[shot] 失败 {p}: {e}"),
            }
            LRESULT(0)
        }
        WM_APP_TEXT => {
            println!("[text] {}", edit_text().replace('\r', "\\r").replace('\n', "\\n"));
            LRESULT(0)
        }
        WM_DESTROY => {
            windows::Win32::UI::WindowsAndMessaging::PostQuitMessage(0);
            LRESULT(0)
        }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

const WM_APP_SHOT: u32 = 0x8000 + 3;
const WM_APP_TEXT: u32 = 0x8000 + 4;

unsafe fn run_activate(hwnd: HWND) {
    println!(
        "[harness] activate: fg_is_host={} focus_is_edit={}",
        GetForegroundWindow() == hwnd,
        windows::Win32::UI::Input::KeyboardAndMouse::GetFocus() == HWND(EDIT_HWND.load(Ordering::Relaxed) as *mut c_void)
    );
    let tm: windows::core::Result<ITfThreadMgr> =
        CoCreateInstance(&windows::Win32::UI::TextServices::CLSID_TF_ThreadMgr, None, CLSCTX_INPROC_SERVER);
    let Ok(tm) = tm else {
        println!("[harness] 创建 ThreadMgr 失败");
        return;
    };
    let tid = tm.Activate().unwrap_or(0);
    println!("[harness] ITfThreadMgr.Activate tid={tid}");
    let mgr: windows::core::Result<ITfInputProcessorProfileMgr> =
        CoCreateInstance(&CLSID_TF_IP_PROFILES, None, CLSCTX_INPROC_SERVER);
    let Ok(mgr) = mgr else {
        println!("[harness] 创建 ProfileMgr 失败");
        return;
    };
    let mut p0 = TF_INPUTPROCESSORPROFILE::default();
    let gp = mgr.GetProfile(
        TF_PROFILETYPE_INPUTPROCESSOR,
        LANGID_ZH_CN,
        &CLSID_TEXTSERVICE,
        &GUID_PROFILE,
        HKL(core::ptr::null_mut()),
        &mut p0,
    );
    println!("[harness] GetProfile(mine) => {gp:?} type={} langid={:#x} clsid={:?}", p0.dwProfileType, p0.langid, p0.clsid);
    let r1 = mgr.ActivateProfile(
        TF_PROFILETYPE_INPUTPROCESSOR,
        LANGID_ZH_CN,
        &CLSID_TEXTSERVICE,
        &GUID_PROFILE,
        HKL(core::ptr::null_mut()),
        TF_IPPMF_FORPROCESS | TF_IPPMF_DONTCARECURRENTINPUTLANGUAGE,
    );
    println!("[harness] ActivateProfile(flag1) => {r1:?}");
    let mut prof = TF_INPUTPROCESSORPROFILE::default();
    let g = mgr.GetActiveProfile(&windows::Win32::UI::TextServices::GUID_TFCAT_TIP_KEYBOARD, &mut prof);
    println!(
        "[harness] GetActiveProfile => {g:?} clsid={:?} profile={:?} langid={:#x}",
        prof.clsid, prof.guidProfile, prof.langid
    );
    let dll = GetModuleHandleW(w!("ime_tsf.dll"));
    println!("[harness] ime_tsf.dll loaded={}", dll.is_ok());
    COM_STATE.with(|c| *c.borrow_mut() = Some((tm, mgr)));
}

/// 抢前台并让主线程把焦点设回 RichEdit；失败返回 false（此时不发送按键，避免误输入）。
unsafe fn grab_foreground(hwnd: HWND) -> bool {
    for _ in 0..5 {
        if GetForegroundWindow() != hwnd {
            key_press(0x12);
            thread::sleep(Duration::from_millis(60));
            let fg = GetForegroundWindow();
            let fg_tid = GetWindowThreadProcessId(fg, None);
            let cur = GetCurrentThreadId();
            let _ = AttachThreadInput(cur, fg_tid, true);
            let _ = BringWindowToTop(hwnd);
            let _ = SetForegroundWindow(hwnd);
            let _ = AttachThreadInput(cur, fg_tid, false);
            thread::sleep(Duration::from_millis(70));
        }
        if GetForegroundWindow() == hwnd {
            let _ = SendMessageW(hwnd, WM_CANCELMODE, None, None);
            let _ = PostMessageW(Some(hwnd), WM_APP_FOCUS, WPARAM(0), LPARAM(0));
            thread::sleep(Duration::from_millis(90));
            if GetForegroundWindow() == hwnd {
                return true;
            }
        }
    }
    false
}

unsafe fn edit_text() -> String {
    let e = HWND(EDIT_HWND.load(Ordering::Relaxed) as *mut c_void);
    if e.0.is_null() {
        return String::new();
    }
    let len = SendMessageW(e, WM_GETTEXTLENGTH, None, None).0 as usize;
    let mut buf = vec![0u16; len + 2];
    SendMessageW(e, WM_GETTEXT, Some(WPARAM(buf.len())), Some(LPARAM(buf.as_mut_ptr() as isize)));
    let end = buf.iter().position(|&c| c == 0).unwrap_or(len);
    String::from_utf16_lossy(&buf[..end])
}

unsafe fn key_combo2(m1: u16, m2: u16, vk: u16) {
    let send = |v: u16, up: bool| {
        let scan = MapVirtualKeyW(v as u32, MAP_VIRTUAL_KEY_TYPE(0)) as u16;
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(v),
                    wScan: scan,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    };
    send(m1, false);
    send(m2, false);
    send(vk, false);
    send(vk, true);
    send(m2, true);
    send(m1, true);
}

unsafe fn key_combo(mod_vk: u16, vk: u16) {
    let send = |v: u16, up: bool| {
        let scan = MapVirtualKeyW(v as u32, MAP_VIRTUAL_KEY_TYPE(0)) as u16;
        let input = INPUT {
            r#type: INPUT_KEYBOARD,
            Anonymous: INPUT_0 {
                ki: KEYBDINPUT {
                    wVk: VIRTUAL_KEY(v),
                    wScan: scan,
                    dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                    time: 0,
                    dwExtraInfo: 0,
                },
            },
        };
        SendInput(&[input], std::mem::size_of::<INPUT>() as i32);
    };
    send(mod_vk, false);
    send(vk, false);
    send(vk, true);
    send(mod_vk, true);
}

unsafe fn key_press(vk: u16) {
    let scan = MapVirtualKeyW(vk as u32, MAP_VIRTUAL_KEY_TYPE(0)) as u16;
    let b = |up: bool| INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: VIRTUAL_KEY(vk),
                wScan: scan,
                dwFlags: if up { KEYEVENTF_KEYUP } else { Default::default() },
                time: 0,
                dwExtraInfo: 0,
            },
        },
    };
    let arr = [b(false), b(true)];
    SendInput(&arr, std::mem::size_of::<INPUT>() as i32);
}

unsafe fn shot(path: &str) -> std::io::Result<()> {
    let w = GetSystemMetrics(SM_CXSCREEN);
    let h = GetSystemMetrics(SM_CYSCREEN);
    let screen: HDC = CreateDCW(w!("DISPLAY"), PCWSTR::null(), PCWSTR::null(), None);
    let mem = CreateCompatibleDC(Some(screen));
    let bmp = CreateCompatibleBitmap(screen, w, h);
    let old = SelectObject(mem, bmp.into());
    let _ = BitBlt(mem, 0, 0, w, h, Some(screen), 0, 0, SRCCOPY);
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER {
        biSize: std::mem::size_of::<BITMAPINFOHEADER>() as u32,
        biWidth: w,
        biHeight: -h,
        biPlanes: 1,
        biBitCount: 32,
        biCompression: BI_RGB.0,
        ..Default::default()
    };
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    GetDIBits(mem, bmp, 0, h as u32, Some(pixels.as_mut_ptr() as *mut c_void), &mut bi, DIB_RGB_COLORS);
    let _ = SelectObject(mem, old);
    let _ = DeleteObject(bmp.into());
    let _ = DeleteDC(mem);
    let _ = DeleteDC(screen);
    let mut f = File::create(path)?;
    let file_size = 54 + pixels.len() as u32;
    f.write_all(b"BM")?;
    f.write_all(&file_size.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&54u32.to_le_bytes())?;
    f.write_all(&40u32.to_le_bytes())?;
    f.write_all(&(w as i32).to_le_bytes())?;
    f.write_all(&(-h).to_le_bytes())?;
    f.write_all(&1u16.to_le_bytes())?;
    f.write_all(&32u16.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&(pixels.len() as u32).to_le_bytes())?;
    f.write_all(&2835i32.to_le_bytes())?;
    f.write_all(&2835i32.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&0u32.to_le_bytes())?;
    f.write_all(&pixels)?;
    Ok(())
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    unsafe {
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let _ = LoadLibraryW(w!("Msftedit.dll"));
        let hinst: HINSTANCE = GetModuleHandleW(None).unwrap().into();
        let wc = WNDCLASSW {
            lpfnWndProc: Some(wndproc),
            hInstance: hinst,
            lpszClassName: w!("LocalImeTsfHarness"),
            hbrBackground: windows::Win32::Graphics::Gdi::HBRUSH(6 as *mut c_void),
            ..Default::default()
        };
        RegisterClassW(&wc);
        let hwnd = CreateWindowExW(
            WS_EX_TOOLWINDOW,
            w!("LocalImeTsfHarness"),
            w!("本地拼音 TSF 测试宿主"),
            WS_OVERLAPPEDWINDOW | WS_VISIBLE,
            -32000,
            -32000,
            920,
            330,
            None,
            None,
            Some(hinst),
            None,
        )
        .expect("创建宿主窗口失败");
        MAIN_HWND.store(hwnd.0 as isize, Ordering::Relaxed);
        let edit = CreateWindowExW(
            WINDOW_EX_STYLE(0),
            w!("RICHEDIT50W"),
            w!(""),
            WINDOW_STYLE(
                WS_CHILD.0 | WS_VISIBLE.0 | WS_VSCROLL.0 | 0x0080_0000 | (ES_MULTILINE as u32) | (ES_AUTOVSCROLL as u32),
            ),
            0,
            0,
            900,
            300,
            Some(hwnd),
            None,
            Some(hinst),
            None,
        )
        .expect("创建 RichEdit 失败");
        EDIT_HWND.store(edit.0 as isize, Ordering::Relaxed);
        // 测试全程在屏幕外窗口里进行（不弹窗、不占任务栏、不打扰桌面）
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);

        let hwnd_val = hwnd.0 as isize;
        let args2 = args.clone();
        thread::spawn(move || {
            unsafe {
                thread::sleep(Duration::from_millis(800));
                let hwnd = HWND(hwnd_val as *mut c_void);
                if !grab_foreground(hwnd) {
                    println!("[harness] 抢前台失败，退出");
                    let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
                    return;
                }
                if std::env::var_os("LOCAL_IME_NO_HARNESS_ACTIVATE").is_none() {
                    let _ = PostMessageW(Some(hwnd), WM_APP_ACTIVATE, WPARAM(0), LPARAM(0));
                }
                thread::sleep(Duration::from_millis(900));
                for step in &args2 {
                    if let Some(s) = step.strip_prefix("type:") {
                        for ch in s.chars() {
                            let vk = match ch {
                                'a'..='z' => ch.to_ascii_uppercase() as u16,
                                'A'..='Z' => ch as u16,
                                '0'..='9' => ch as u16,
                                ' ' => 0x20,
                                _ => continue,
                            };
                            if GetForegroundWindow() != hwnd && !grab_foreground(hwnd) {
                                println!("[harness] 抢前台失败，停止发键");
                                break;
                            }
                            key_press(vk);
                            thread::sleep(Duration::from_millis(70));
                        }
                    } else if let Some(k) = step.strip_prefix("vk:") {
                        let (mod_vk, vk) = if let Some(d) = k.strip_prefix("cs").and_then(|x| x.parse::<u16>().ok()) {
                            (Some(0x1100u16), 0x30 + d) // Ctrl+Shift+数字
                        } else if let Some(d) = k.strip_prefix("ctrl").and_then(|x| x.parse::<u16>().ok()) {
                            (Some(0x11u16), 0x30 + d)
                        } else {
                            (None, match k {
                                "space" => 0x20,
                                "return" => 0x0D,
                                "esc" => 0x1B,
                                "back" => 0x08,
                                "tab" => 0x09,
                                "," => 0xBC,
                                "." => 0xBE,
                                "=" => 0xBB,
                                "-" => 0xBD,
                                ";" => 0xBA,
                                "/" => 0xBF,
                                "!" => 0xFFFF,
                                "pgup" => 0x21,
                                "pgdn" => 0x22,
                                x if x.len() == 1 => x.chars().next().unwrap() as u16,
                                _ => continue,
                            })
                        };
                        if GetForegroundWindow() != hwnd && !grab_foreground(hwnd) {
                            println!("[harness] 抢前台失败，停止发键");
                            break;
                        }
                        if mod_vk == Some(0x1100) {
                            key_combo2(0x11, 0x10, vk);
                        } else if let Some(m) = mod_vk {
                            key_combo(m, vk);
                        } else if vk == 0xFFFF {
                            key_combo(0x10, 0x31); // Shift+1
                        } else {
                            key_press(vk);
                        }
                        thread::sleep(Duration::from_millis(300));
                    } else if let Some(ms) = step.strip_prefix("sleep:") {
                        thread::sleep(Duration::from_millis(ms.parse().unwrap_or(300)));
                    } else if step == "text:" {
                        let _ = PostMessageW(Some(hwnd), WM_APP_TEXT, WPARAM(0), LPARAM(0));
                        thread::sleep(Duration::from_millis(150));
                    } else if let Some(p) = step.strip_prefix("shot:") {
                        let wide: Vec<u16> = p.encode_utf16().collect();
                        let _ = PostMessageW(Some(hwnd), WM_APP_SHOT, WPARAM(wide.as_ptr() as usize), LPARAM(wide.len() as isize));
                        thread::sleep(Duration::from_millis(500));
                    } else if step == "quit" {
                        break;
                    }
                }
                let _ = PostMessageW(Some(hwnd), WM_CLOSE, WPARAM(0), LPARAM(0));
            }
        });

        let mut msg = MSG::default();
        while GetMessageW(&mut msg, None, 0, 0).as_bool() {
            let _ = TranslateMessage(&msg);
            DispatchMessageW(&msg);
        }
    }
}