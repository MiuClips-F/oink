//! 判断一份「外来 offer」是否应该覆盖本机剪贴板。
//!
//! 线上 offer 只带得动可传输的表示：文本、HTML、RTF、PNG、文件命名空间、隐私标记
//! （[`crate::negotiation::PORTABLE_FORMATS`]）。而有些应用只能从自己的私有格式里
//! 原生粘贴：
//!
//! - Excel 粘贴单元格只认 BIFF（`Biff12` / `Biff8` / `Biff5`），丢了就退化成插图；
//! - PowerPoint 粘贴幻灯片只认它自己的 slides package，丢了就变成一张 PNG；
//! - 一次复制 N 个文件只从同一份 `CF_HDROP` 里粘贴 N 个，剩 1 个就是丢了 N-1 个。
//!
//! 本机刚复制、还没粘的时候，这些格式都还在剪贴板上。此时把 offer 发布上去
//! （`OleSetClipboard` 是整体替换，没有合并语义）就会销毁用户手上那份拷贝。
//! 这正是 oinkvm/oink#163（PowerPoint 幻灯片变 PNG）、#172（3 个文件变 1 个）
//! 以及 Excel 复制单元格变图片的同一个机制。
//!
//! 这里只挡两种情形，都很窄，避免把正常的剪贴板同步一起挡掉：
//! 1. 本机剪贴板上有承运格式（[`carrier`]），而 offer 无法合成它；
//! 2. offer 自己也带文件，但本机文件更多。
//!
//! 反过来，不带文件的 offer 视为另一次复制，照常同步 —— 本机恰好有文件不是截断。
//!
//! 由 Oink 自己写上去的剪贴板（带 `Oink Clip` 标记）不受限制 —— 那是正常的同步往返。

/// 私有格式里「只有本应用能从它原生粘贴」的那一类。
///
/// 名单是穷举的，不做前缀猜测：宁可漏挡，也不要挡住一次本该发生的同步。
pub fn carrier(name: &str) -> bool {
    const EXACT: &[&str] = &[
        // 电子表格
        "Biff",
        "Biff3",
        "Biff4",
        "Biff5",
        "Biff8",
        "Biff12",
        "XML Spreadsheet",
        // 演示文稿
        "ActiveClipBoard",
        "PowerPoint 12.0 Internal Slides",
        "PowerPoint 12.0 Internal Theme",
        "PowerPoint 12.0 Internal Color Scheme",
        "PowerPoint 14.0 Slides Package",
        // OLE 内嵌对象：Word/Excel 粘贴的是「对象」而不是渲染结果
        "Embedded Object",
        "Embed Source",
        "Object Descriptor",
        "Link Source",
        "Link Source Descriptor",
        "Ole Private Data",
    ];
    EXACT.iter().any(|known| name.eq_ignore_ascii_case(known))
}

/// 发布前看到的现状。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Current {
    /// 剪贴板由 Oink 自己写入（存在 `Oink Clip` 标记）。
    pub ours: bool,
    /// 已注册格式的名字（原生格式，不含 `CF_*` 预定义）。
    pub names: Vec<String>,
    /// 当前 `CF_HDROP` 里的路径数。
    pub files: usize,
}

/// 本次要写上去的东西。
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Planned {
    /// 将要写入的路径数；0 表示这次不带文件列表。
    pub files: usize,
}

/// 拒绝发布的原因。`None` 表示可以正常覆盖。
#[derive(Debug, PartialEq, Eq)]
pub enum Keep {
    /// 本机剪贴板上有 offer 合成不了的承运格式。
    Carrier(String),
    /// 本机文件列表比 offer 更长。
    MoreFiles { current: usize, planned: usize },
}

impl Keep {
    pub fn describe(&self) -> String {
        match self {
            Self::Carrier(name) => {
                format!("本机剪贴板持有 {name}，外来 offer 无法合成，保留原件不覆盖")
            }
            Self::MoreFiles { current, planned } => {
                format!("本机剪贴板有 {current} 个文件，offer 只有 {planned} 个，保留原件不覆盖")
            }
        }
    }
}

/// 决定是否保留本机剪贴板。
pub fn keep(current: &Current, planned: &Planned) -> Option<Keep> {
    if current.ours {
        return None;
    }
    if let Some(name) = current.names.iter().find(|name| carrier(name)) {
        return Some(Keep::Carrier(name.clone()));
    }
    // 只在「offer 自己也带文件」时比多寡：不含文件的 offer 是另一次复制，
    // 不是同一份文件列表被截断，照常同步。
    if planned.files > 0 && current.files > planned.files {
        return Some(Keep::MoreFiles {
            current: current.files,
            planned: planned.files,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn current(names: &[&str], files: usize) -> Current {
        Current {
            ours: false,
            names: names.iter().map(|n| (*n).to_string()).collect(),
            files,
        }
    }

    #[test]
    fn excel_cells_survive_an_incoming_picture() {
        // Excel 复制单元格：BIFF 在场，offer 只有 PNG/文本。
        let now = current(&["Biff12", "Biff8", "XML Spreadsheet", "HTML Format"], 0);
        assert_eq!(keep(&now, &Planned::default()), Some(Keep::Carrier("Biff12".into())));
    }

    #[test]
    fn powerpoint_slide_survives_a_rendered_png() {
        let now = current(&["PowerPoint 14.0 Slides Package", "PNG"], 0);
        assert!(matches!(keep(&now, &Planned::default()), Some(Keep::Carrier(_))));
    }

    #[test]
    fn a_three_file_copy_is_not_replaced_by_one_cached_file() {
        let now = current(&["Shell IDList Array"], 3);
        assert_eq!(
            keep(&now, &Planned { files: 1 }),
            Some(Keep::MoreFiles { current: 3, planned: 1 })
        );
    }

    #[test]
    fn plain_text_is_still_replaced() {
        assert_eq!(keep(&current(&[], 0), &Planned::default()), None);
        assert_eq!(keep(&current(&["HTML Format"], 0), &Planned::default()), None);
    }

    #[test]
    fn our_own_clipboard_is_always_replaceable() {
        // 往返标记在，说明这块剪贴板是 Oink 写的，同步链路正常放行。
        let mut now = current(&["Biff12"], 2);
        now.ours = true;
        assert_eq!(keep(&now, &Planned::default()), None);
    }

    #[test]
    fn a_longer_offer_may_replace_a_short_one() {
        assert_eq!(keep(&current(&[], 1), &Planned { files: 4 }), None);
    }

    #[test]
    fn a_fileless_offer_is_a_different_copy_not_a_truncation() {
        // 对端复制了文本：本机恰好有 3 个文件也不该把这次文本同步挡掉。
        assert_eq!(keep(&current(&["Shell IDList Array"], 3), &Planned::default()), None);
    }

    #[test]
    fn empty_local_clipboard_never_blocks() {
        assert_eq!(keep(&Current::default(), &Planned::default()), None);
    }

    #[test]
    fn carrier_names_are_case_insensitive() {
        assert!(carrier("BIFF12"));
        assert!(carrier("biff8"));
        assert!(!carrier("Biff 12"));
        assert!(!carrier(""));
    }
}
