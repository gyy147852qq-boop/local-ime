//! 组字显示属性（`ITfDisplayAttributeProvider` + `ITfDisplayAttributeInfo` + `IEnumTfDisplayAttributeInfo`）。
//!
//! 本地输入法的组字串只显示拼音，这里给拼音加一条橙红色点状下划线，让用户一眼看出“正在输入、还没上屏”。

use core::mem::ManuallyDrop;
use std::sync::atomic::{AtomicUsize, Ordering};

use windows::core::{implement, Result, BOOL, BSTR, GUID};
use windows::Win32::Foundation::{COLORREF, E_FAIL, E_NOTIMPL};
use windows::Win32::System::Variant::{
    VariantClear, VariantInit, VARENUM, VARIANT_0, VARIANT_0_0, VARIANT_0_0_0,
};
use windows::Win32::UI::TextServices::{
    IEnumTfDisplayAttributeInfo, IEnumTfDisplayAttributeInfo_Impl, ITfContext,
    ITfDisplayAttributeInfo, ITfDisplayAttributeInfo_Impl, ITfRange, TF_DA_COLOR, TF_DA_COLOR_0,
    TF_DISPLAYATTRIBUTE, TF_ATTR_INPUT, TF_CT_COLORREF, TF_CT_NONE, TF_LS_DOT,
    GUID_PROP_ATTRIBUTE,
};

/// 本输入法组字属性 GUID（自定，写入 TSF 的 GUID_PROP_ATTRIBUTE 属性）。
pub(crate) const ATTR_GUID: GUID = GUID::from_u128(0xC1A2B3D4_E5F6_4A7B_8C9D_0E1F2A3B4C5D);

/// 下划线颜色：橙红，RGB(230, 80, 20)，与候选窗首位高亮一致。
const LINE_COLOR: COLORREF = COLORREF(0x0014_50e6);

#[implement(ITfDisplayAttributeInfo)]
struct DisplayAttrInfo;

fn none_color() -> TF_DA_COLOR {
    TF_DA_COLOR {
        r#type: TF_CT_NONE,
        Anonymous: TF_DA_COLOR_0 { nIndex: 0 },
    }
}

impl ITfDisplayAttributeInfo_Impl for DisplayAttrInfo_Impl {
    fn GetGUID(&self) -> Result<GUID> {
        Ok(ATTR_GUID)
    }

    fn GetDescription(&self) -> Result<BSTR> {
        Ok(BSTR::from("本地输入法组字拼音"))
    }

    fn GetAttributeInfo(&self, pda: *mut TF_DISPLAYATTRIBUTE) -> Result<()> {
        if pda.is_null() {
            return Err(E_FAIL.into());
        }
        unsafe {
            (*pda).crText = none_color();
            (*pda).crBk = none_color();
            (*pda).lsStyle = TF_LS_DOT;
            (*pda).fBoldLine = BOOL::from(true);
            (*pda).crLine = TF_DA_COLOR {
                r#type: TF_CT_COLORREF,
                Anonymous: TF_DA_COLOR_0 { cr: LINE_COLOR },
            };
            (*pda).bAttr = TF_ATTR_INPUT;
        }
        Ok(())
    }

    fn SetAttributeInfo(&self, _pda: *const TF_DISPLAYATTRIBUTE) -> Result<()> {
        Err(E_NOTIMPL.into())
    }

    fn Reset(&self) -> Result<()> {
        Ok(())
    }
}

#[implement(IEnumTfDisplayAttributeInfo)]
struct AttrEnum {
    index: AtomicUsize,
}

impl IEnumTfDisplayAttributeInfo_Impl for AttrEnum_Impl {
    fn Clone(&self) -> Result<IEnumTfDisplayAttributeInfo> {
        Ok(AttrEnum {
            index: AtomicUsize::new(self.index.load(Ordering::Relaxed)),
        }
        .into())
    }

    fn Next(
        &self,
        ulcount: u32,
        rginfo: *mut Option<ITfDisplayAttributeInfo>,
        pcfetched: *mut u32,
    ) -> Result<()> {
        let mut fetched = 0u32;
        if self.index.load(Ordering::Relaxed) == 0 && ulcount > 0 && !rginfo.is_null() {
            let info: ITfDisplayAttributeInfo = DisplayAttrInfo.into();
            unsafe { rginfo.write(Some(info)) };
            fetched = 1;
            self.index.store(1, Ordering::Relaxed);
        }
        if !pcfetched.is_null() {
            unsafe { *pcfetched = fetched };
        }
        Ok(())
    }

    fn Reset(&self) -> Result<()> {
        self.index.store(0, Ordering::Relaxed);
        Ok(())
    }

    fn Skip(&self, ulcount: u32) -> Result<()> {
        let cur = self.index.load(Ordering::Relaxed);
        self.index.store(cur + ulcount as usize, Ordering::Relaxed);
        Ok(())
    }
}

/// `ITfDisplayAttributeProvider::EnumDisplayAttributeInfo` 的实现体。
pub(crate) fn enum_attributes() -> Result<IEnumTfDisplayAttributeInfo> {
    Ok(AttrEnum {
        index: AtomicUsize::new(0),
    }
    .into())
}

/// `ITfDisplayAttributeProvider::GetDisplayAttributeInfo` 的实现体。
pub(crate) fn get_attribute(guid: *const GUID) -> Result<ITfDisplayAttributeInfo> {
    if guid.is_null() || unsafe { *guid } != ATTR_GUID {
        return Err(E_FAIL.into());
    }
    Ok(DisplayAttrInfo.into())
}

fn format_guid(g: &GUID) -> String {
    format!(
        "{{{:08X}-{:04X}-{:04X}-{:02X}{:02X}-{:02X}{:02X}{:02X}{:02X}{:02X}{:02X}}}",
        g.data1,
        g.data2,
        g.data3,
        g.data4[0],
        g.data4[1],
        g.data4[2],
        g.data4[3],
        g.data4[4],
        g.data4[5],
        g.data4[6],
        g.data4[7]
    )
}

/// 给组字范围打上本输入法的显示属性（拼音橙红点状下划线）。
pub(crate) fn apply_display_attribute(ctx: &ITfContext, ec: u32, range: &ITfRange) {
    let guid_str = format_guid(&ATTR_GUID);
    unsafe {
        let Ok(prop) = ctx.GetProperty(&GUID_PROP_ATTRIBUTE) else {
            return;
        };
        let mut var = VariantInit();
        // VT_BSTR = 8
        let body = VARIANT_0_0 {
            vt: VARENUM(8),
            wReserved1: 0,
            wReserved2: 0,
            wReserved3: 0,
            Anonymous: VARIANT_0_0_0 {
                bstrVal: ManuallyDrop::new(BSTR::from(guid_str.as_str())),
            },
        };
        var.Anonymous = VARIANT_0 {
            Anonymous: ManuallyDrop::new(body),
        };
        let _ = prop.SetValue(ec, range, &var);
        let _ = VariantClear(&mut var);
    }
}