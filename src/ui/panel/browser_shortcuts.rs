use pi_freefall::pi::Mode;

pub(super) fn guidance(mode: Mode, prompt: &str) -> Option<String> {
    let action = match mode {
        Mode::Guide => "押してください",
        Mode::DryRun => "押す操作です（未実行）",
        Mode::Drive => return None,
    };
    let keys = match prompt.trim().to_ascii_lowercase().as_str() {
        "次のタブ" | "next tab" => "Ctrl+Tab",
        "前のタブ" | "previous tab" => "Ctrl+Shift+Tab",
        "拡大" | "zoom in" => "Ctrl++",
        "縮小" | "zoom out" => "Ctrl+-",
        "ページ内検索" | "find" | "open the find bar" => "Ctrl+F",
        "新しいタブ" | "new tab" => "Ctrl+T",
        _ => return None,
    };
    Some(format!("対象のブラウザを選んで、{keys} を{action}。"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn browser_guidance_requires_a_complete_supported_command() {
        for (ja, en, keys) in [
            ("次のタブ", "next tab", "Ctrl+Tab"),
            ("前のタブ", "previous tab", "Ctrl+Shift+Tab"),
            ("拡大", "zoom in", "Ctrl++"),
            ("縮小", "zoom out", "Ctrl+-"),
            ("ページ内検索", "find", "Ctrl+F"),
            ("新しいタブ", "new tab", "Ctrl+T"),
        ] {
            let reply = guidance(Mode::Guide, ja).unwrap();
            assert!(reply.contains(keys));
            assert_eq!(guidance(Mode::Guide, en), Some(reply));
            assert_eq!(guidance(Mode::Drive, ja), None);
        }
        for prompt in [
            "find something",
            "次のタブを閉じる",
            "next tab\nfind",
            "press ctrl+w",
            "go back",
            "reload",
            "undo",
        ] {
            assert_eq!(guidance(Mode::Guide, prompt), None);
        }
    }
}
