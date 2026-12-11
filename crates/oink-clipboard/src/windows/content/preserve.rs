//! Windows 侧的现状读取：把本机剪贴板上有什么喂给 [`crate::preserve`]。
//!
//! 决策在 `crate::preserve`（平台无关、可测）；这里只做 Win32 枚举。

use windows::Win32::Foundation::HWND;

/// 发布前的最后一道闸：本机这份拷贝比 offer 更富，就不要覆盖。
///
/// 读不到现状（剪贴板被别的进程占用）时返回 `None`，让发布继续 ——
/// 拿不到现状时宁可同步，也不要永久卡住这条链路。
///
/// `hwnd` 是本进程剪贴板窗口。必须传它而不是 `NULL`：老版本这里用
/// `OpenClipboard(None)` 且只试一次，抢不到就静默放行，于是这道闸时灵时不灵
/// —— 用户看到的就是「有时候还是变成图片」。
pub(crate) fn keep_local(hwnd: HWND, planned: &crate::preserve::Planned) -> Option<crate::ClipboardError> {
    let Some(now) = read(hwnd) else {
        // 只读这一侧失败才走到这里。重试过仍抢不到，说明有别的进程一直占着剪贴板；
        // 此时放行同步，但留一条 warn 让「闸门没生效」在日志里可见。
        tracing::warn!("读不到当前剪贴板，保留判断跳过，本次按普通同步处理");
        return None;
    };
    let kept = crate::preserve::keep(&now, planned);
    tracing::debug!(
        ours = now.ours,
        files = now.files,
        planned_files = planned.files,
        names = ?now.names,
        kept = kept.is_some(),
        "剪贴板保留判断"
    );
    kept.map(|reason| {
        let text = reason.describe();
        tracing::warn!("{text}");
        crate::ClipboardError::Preserved(text)
    })
}

/// 读一份现状快照。只读，不改任何东西。
///
/// 打开失败按 `OPEN_RETRY_MS` 重试：发布动作本身就在抢同一把剪贴板锁，
/// 这里让一步比直接放弃更接近用户期望。
pub(super) fn read(hwnd: HWND) -> Option<crate::preserve::Current> {
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EnumClipboardFormats, GetClipboardData, GetClipboardFormatNameW, OpenClipboard,
    };

    /// 读一个 HGLOBAL 格式的全部字节（剪贴板须已打开）。
    fn bytes(cf: u32) -> Option<Vec<u8>> {
        use windows::Win32::Foundation::HGLOBAL;
        use windows::Win32::System::Memory::{GlobalLock, GlobalSize, GlobalUnlock};
        // SAFETY: 剪贴板已打开；句柄在关闭前有效，锁定期间只读 GlobalSize 字节。
        unsafe {
            let h = GetClipboardData(cf).ok()?;
            let hg = HGLOBAL(h.0);
            let size = GlobalSize(hg);
            if size == 0 || size > crate::formats::ITEM_MAX {
                return None;
            }
            let p = GlobalLock(hg) as *const u8;
            if p.is_null() {
                return None;
            }
            let data = std::slice::from_raw_parts(p, size).to_vec();
            let _ = GlobalUnlock(hg);
            Some(data)
        }
    }

    let mut opened = false;
    for delay in std::iter::once(0).chain(super::super::OPEN_RETRY_MS) {
        if delay > 0 {
            std::thread::sleep(std::time::Duration::from_millis(delay));
        }
        // SAFETY: 在剪贴板 worker 的 STA 线程上调用；与结尾的 CloseClipboard 配对。
        if unsafe { OpenClipboard(Some(hwnd)) }.is_ok() {
            opened = true;
            break;
        }
    }
    if !opened {
        return None;
    }
    let mut now = crate::preserve::Current::default();
    let mut cf = 0;
    loop {
        // SAFETY: 剪贴板已打开，cf 是上一轮枚举出的格式（首轮为 0）。
        cf = unsafe { EnumClipboardFormats(cf) };
        if cf == 0 {
            break;
        }
        match cf {
            // CF_HDROP：数一下路径，用来比较文件多寡。
            15 => {
                now.files = bytes(cf)
                    .map(|b| super::super::files::parse_hdrop(&b, super::super::ansi_to_string).len())
                    .unwrap_or(0);
            }
            0xc000..=0xffff => {
                let mut text = [0u16; 256];
                // SAFETY: text 是可写的 UTF-16 缓冲区，cf 是枚举出的已注册格式。
                let n = unsafe { GetClipboardFormatNameW(cf, &mut text) };
                if n > 0 {
                    let name = String::from_utf16_lossy(&text[..n as usize]);
                    if name.eq_ignore_ascii_case(crate::dedupe::MARKER_WINDOWS) {
                        now.ours = true;
                    }
                    now.names.push(name);
                }
            }
            _ => {}
        }
    }
    // SAFETY: 与上面的 OpenClipboard 配对。
    unsafe {
        let _ = CloseClipboard();
    }
    Some(now)
}
