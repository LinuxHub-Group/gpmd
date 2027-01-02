//! Lightweight, zero-dependency UI internationalization for `mdview`.
//!
//! Uses compile-time static translation tables (`Strings`) for English, Simplified Chinese,
//! Traditional Chinese, Japanese, and Korean with zero runtime allocation for static labels
//! and automatic OS locale detection (`Auto`).

use std::env;
use std::sync::OnceLock;

use crate::keybindings::KeyAction;

/// Supported concrete UI locales.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Locale {
    #[default]
    En,
    ZhCn,
    ZhTw,
    Ja,
    Ko,
}

/// User-facing language setting stored in `config.toml`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum LanguagePreference {
    /// Follow the operating system UI language, falling back to English.
    #[default]
    Auto,
    /// Pin a specific UI language.
    Fixed(Locale),
}

impl Locale {
    /// All concrete locales in display order.
    pub const ALL: [Locale; 5] = [Self::En, Self::ZhCn, Self::ZhTw, Self::Ja, Self::Ko];

    /// Canonical BCP-47 tag serialized in `config.toml`.
    #[inline]
    pub const fn code(self) -> &'static str {
        match self {
            Self::En => "en",
            Self::ZhCn => "zh-CN",
            Self::ZhTw => "zh-TW",
            Self::Ja => "ja",
            Self::Ko => "ko",
        }
    }

    /// Native display name shown in the language picker so users can always recognize
    /// their own language regardless of the active locale.
    #[inline]
    pub const fn native_name(self) -> &'static str {
        match self {
            Self::En => "English",
            Self::ZhCn => "简体中文",
            Self::ZhTw => "繁體中文",
            Self::Ja => "日本語",
            Self::Ko => "한국어",
        }
    }

    /// Parses a BCP-47 or POSIX locale tag (e.g. `"zh_CN.UTF-8"`, `"zh-Hant-TW"`, `"ja-JP"`,
    /// `"ko_KR"`, `"en-US"`) into a supported [`Locale`].
    pub fn parse_tag(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            return None;
        }
        // Strip POSIX encoding/modifier suffixes (e.g. `.UTF-8`, `@euro`).
        let base = trimmed
            .split(['.', '@'])
            .next()
            .unwrap_or(trimmed)
            .trim();
        if base.is_empty() {
            return None;
        }
        let lower = base.to_ascii_lowercase().replace('_', "-");
        if lower == "c" || lower == "posix" {
            return Some(Self::En);
        }
        let mut parts = lower.split('-');
        let lang = parts.next()?;
        match lang {
            "en" => Some(Self::En),
            "ja" | "jp" => Some(Self::Ja),
            "ko" | "kr" => Some(Self::Ko),
            "zh" => {
                let mut traditional = false;
                for sub in parts {
                    match sub {
                        "tw" | "hk" | "mo" | "hant" => {
                            traditional = true;
                            break;
                        }
                        "cn" | "sg" | "hans" => {
                            traditional = false;
                            break;
                        }
                        _ => {}
                    }
                }
                Some(if traditional { Self::ZhTw } else { Self::ZhCn })
            }
            _ => None,
        }
    }

    /// Detects the process's operating system locale once and caches the result.
    pub fn system() -> Self {
        static DETECTED: OnceLock<Locale> = OnceLock::new();
        *DETECTED.get_or_init(detect_system_locale)
    }

    /// Returns the static UI string table for this locale.
    #[inline]
    pub const fn strings(self) -> &'static Strings {
        match self {
            Self::En => &EN,
            Self::ZhCn => &ZH_CN,
            Self::ZhTw => &ZH_TW,
            Self::Ja => &JA,
            Self::Ko => &KO,
        }
    }

    /// Localized label for a customizable [`KeyAction`].
    #[inline]
    pub const fn action_label(self, action: KeyAction) -> &'static str {
        let t = self.strings();
        match action {
            KeyAction::OpenFile => t.action_open_file,
            KeyAction::EditFile => t.action_edit_file,
            KeyAction::ReloadFile => t.action_reload_file,
            KeyAction::Find => t.action_find,
            KeyAction::ToggleOutline => t.action_toggle_sidebar,
            KeyAction::ToggleCodeWrap => t.action_toggle_code_wrap,
            KeyAction::ToggleTheme => t.action_toggle_theme,
            KeyAction::ToggleSettings => t.action_open_settings,
            KeyAction::ZoomIn => t.action_zoom_in,
            KeyAction::ZoomOut => t.action_zoom_out,
            KeyAction::ResetZoom => t.action_reset_zoom,
            KeyAction::ScrollToTop => t.action_scroll_to_top,
            KeyAction::ScrollToBottom => t.action_scroll_to_bottom,
            KeyAction::Quit => t.action_quit,
        }
    }

    /// Formats document metrics shown on the left side of the status bar.
    pub fn fmt_doc_stats(
        self,
        size: &str,
        lines: usize,
        words: usize,
        blocks: usize,
    ) -> String {
        match self {
            Self::En => format!("{size} · {lines} lines · {words} words · {blocks} blocks"),
            Self::ZhCn => format!("{size} · {lines} 行 · {words} 词 · {blocks} 块"),
            Self::ZhTw => format!("{size} · {lines} 行 · {words} 詞 · {blocks} 區塊"),
            Self::Ja => format!("{size} · {lines} 行 · {words} 語 · {blocks} ブロック"),
            Self::Ko => format!("{size} · {lines}줄 · {words}단어 · {blocks}블록"),
        }
    }

    pub fn fmt_unsupported_file_ext(self, ext: &str) -> String {
        match self {
            Self::En => format!("Unsupported file (.{ext})"),
            Self::ZhCn => format!("不支持的文件 (.{ext})"),
            Self::ZhTw => format!("不支援的檔案 (.{ext})"),
            Self::Ja => format!("非対応ファイル (.{ext})"),
            Self::Ko => format!("지원하지 않는 파일 (.{ext})"),
        }
    }

    pub fn fmt_unsupported_ext_msg(self, ext: &str) -> String {
        match self {
            Self::En => format!("{ext} files aren't supported — mdview only renders Markdown."),
            Self::ZhCn => format!("不支持 {ext} 文件 — mdview 仅渲染 Markdown 文档。"),
            Self::ZhTw => format!("不支援 {ext} 檔案 — mdview 僅渲染 Markdown 文件。"),
            Self::Ja => {
                format!("{ext} ファイルには対応していません — mdview は Markdown のみ表示します。")
            }
            Self::Ko => {
                format!("{ext} 파일은 지원되지 않습니다 — mdview는 Markdown만 렌더링합니다.")
            }
        }
    }

    pub fn fmt_loading_file(self, name: &str) -> String {
        match self {
            Self::En => format!("Loading {name}…"),
            Self::ZhCn => format!("正在加载 {name}…"),
            Self::ZhTw => format!("正在載入 {name}…"),
            Self::Ja => format!("{name} を読み込み中…"),
            Self::Ko => format!("{name} 불러오는 중…"),
        }
    }

    pub fn fmt_could_not_open(self, path: &str, err: &str) -> String {
        match self {
            Self::En => format!("Could not open {path}: {err}"),
            Self::ZhCn => format!("无法打开 {path}：{err}"),
            Self::ZhTw => format!("無法開啟 {path}：{err}"),
            Self::Ja => format!("{path} を開けませんでした：{err}"),
            Self::Ko => format!("{path} 파일을 열 수 없습니다: {err}"),
        }
    }

    pub fn fmt_could_not_reload(self, path: &str, err: &str) -> String {
        match self {
            Self::En => format!("Could not reload {path}: {err}"),
            Self::ZhCn => format!("无法重新加载 {path}：{err}"),
            Self::ZhTw => format!("無法重新載入 {path}：{err}"),
            Self::Ja => format!("{path} を再読み込みできませんでした：{err}"),
            Self::Ko => format!("{path} 파일을 새로 고칠 수 없습니다: {err}"),
        }
    }

    pub fn fmt_could_not_read_folder(self, err: &str) -> String {
        match self {
            Self::En => format!("Could not read folder: {err}"),
            Self::ZhCn => format!("无法读取文件夹：{err}"),
            Self::ZhTw => format!("無法讀取資料夾：{err}"),
            Self::Ja => format!("フォルダーを読み取れません：{err}"),
            Self::Ko => format!("폴더를 읽을 수 없습니다: {err}"),
        }
    }

    pub fn fmt_could_not_save_settings(self, err: &str) -> String {
        match self {
            Self::En => format!("Could not save settings: {err}"),
            Self::ZhCn => format!("无法保存设置：{err}"),
            Self::ZhTw => format!("無法儲存設定：{err}"),
            Self::Ja => format!("設定を保存できませんでした：{err}"),
            Self::Ko => format!("설정을 저장할 수 없습니다: {err}"),
        }
    }

    pub fn fmt_live_reload_unavailable(self, err: &str) -> String {
        match self {
            Self::En => format!("Live reload unavailable: {err}"),
            Self::ZhCn => format!("实时重载不可用：{err}"),
            Self::ZhTw => format!("即時重載無法使用：{err}"),
            Self::Ja => format!("ライブリロードを使用できません：{err}"),
            Self::Ko => format!("실시간 새로고침을 사용할 수 없습니다: {err}"),
        }
    }

    pub fn fmt_live_reload_stopped(self, err: &str) -> String {
        match self {
            Self::En => format!("Live reload stopped: {err}. Reload manually to retry."),
            Self::ZhCn => format!("实时重载已停止：{err}。请手动重新加载以重试。"),
            Self::ZhTw => format!("即時重載已停止：{err}。請手動重新載入以重試。"),
            Self::Ja => format!("ライブリロードが停止しました：{err}。手動で再読み込みしてください。"),
            Self::Ko => format!("실시간 새로고침이 중지되었습니다: {err}. 수동으로 다시 불러오세요."),
        }
    }

    pub fn fmt_opened_externally(self, label: &str) -> String {
        match self {
            Self::En => format!("Opened {label} externally"),
            Self::ZhCn => format!("已用外部应用打开 {label}"),
            Self::ZhTw => format!("已用外部應用程式開啟 {label}"),
            Self::Ja => format!("{label} を外部アプリで開きました"),
            Self::Ko => format!("외부 앱에서 {label} 열림"),
        }
    }

    pub fn fmt_opened_in(self, editor: &str) -> String {
        match self {
            Self::En => format!("Opened in {editor}"),
            Self::ZhCn => format!("已在 {editor} 中打开"),
            Self::ZhTw => format!("已在 {editor} 中開啟"),
            Self::Ja => format!("{editor} で開きました"),
            Self::Ko => format!("{editor}에서 열림"),
        }
    }

    pub fn fmt_external_editor_set(self, cmd: &str) -> String {
        match self {
            Self::En => format!("External editor set to {cmd}"),
            Self::ZhCn => format!("外部编辑器已设为 {cmd}"),
            Self::ZhTw => format!("外部編輯器已設為 {cmd}"),
            Self::Ja => format!("外部エディターを {cmd} に設定しました"),
            Self::Ko => format!("외부 편집기를 {cmd}(으)로 설정함"),
        }
    }

    pub fn fmt_jumped_to_heading(self, anchor: &str) -> String {
        match self {
            Self::En => format!("Jumped to #{anchor}"),
            Self::ZhCn => format!("已跳转到 #{anchor}"),
            Self::ZhTw => format!("已跳轉至 #{anchor}"),
            Self::Ja => format!("#{anchor} に移動しました"),
            Self::Ko => format!("#{anchor}(으)로 이동함"),
        }
    }

    pub fn fmt_heading_not_found(self, anchor: &str) -> String {
        match self {
            Self::En => format!("Heading #{anchor} not found"),
            Self::ZhCn => format!("未找到标题 #{anchor}"),
            Self::ZhTw => format!("找不到標題 #{anchor}"),
            Self::Ja => format!("見出し #{anchor} が見つかりません"),
            Self::Ko => format!("제목 #{anchor}을(를) 찾을 수 없습니다"),
        }
    }

    pub fn fmt_reset_shortcut(self, action_label: &str) -> String {
        match self {
            Self::En => format!("Reset shortcut for {action_label}"),
            Self::ZhCn => format!("已重置「{action_label}」的快捷键"),
            Self::ZhTw => format!("已重設「{action_label}」的快捷鍵"),
            Self::Ja => format!("「{action_label}」のショートカットをリセットしました"),
            Self::Ko => format!("'{action_label}' 단축키를 초기화함"),
        }
    }

    pub fn fmt_shortcut_conflict(self, a: &str, b: &str, key: &str) -> String {
        match self {
            Self::En => format!("Conflict: \"{a}\" and \"{b}\" share {key}"),
            Self::ZhCn => format!("快捷键冲突：「{a}」与「{b}」共用了 {key}"),
            Self::ZhTw => format!("快捷鍵衝突：「{a}」與「{b}」共用了 {key}"),
            Self::Ja => format!("競合：「{a}」と「{b}」が {key} を共有しています"),
            Self::Ko => format!("충돌: '{a}' 및 '{b}'이(가) {key}을(를) 공유합니다"),
        }
    }

    pub fn fmt_sidebar_width_reset(self, width_px: i32) -> String {
        match self {
            Self::En => format!("Sidebar width reset to {width_px}px"),
            Self::ZhCn => format!("侧栏宽度已重置为 {width_px}px"),
            Self::ZhTw => format!("側欄寬度已重設為 {width_px}px"),
            Self::Ja => format!("サイドバー幅を {width_px}px にリセットしました"),
            Self::Ko => format!("사이드바 너비를 {width_px}px로 초기화함"),
        }
    }

    pub fn fmt_reading_width(self, width_px: i32) -> String {
        match self {
            Self::En => format!("Reading width: {width_px}px"),
            Self::ZhCn => format!("阅读宽度：{width_px}px"),
            Self::ZhTw => format!("閱讀寬度：{width_px}px"),
            Self::Ja => format!("本文幅：{width_px}px"),
            Self::Ko => format!("읽기 너비: {width_px}px"),
        }
    }

    pub fn fmt_system_default_font(self, font: &str) -> String {
        match self {
            Self::En => format!("System Default ({font})"),
            Self::ZhCn => format!("系统默认（{font}）"),
            Self::ZhTw => format!("系統預設（{font}）"),
            Self::Ja => format!("システム既定（{font}）"),
            Self::Ko => format!("시스템 기본값 ({font})"),
        }
    }

    pub fn fmt_auto_font(self, font: &str) -> String {
        match self {
            Self::En => format!("Auto · {font}"),
            Self::ZhCn => format!("自动 · {font}"),
            Self::ZhTw => format!("自動 · {font}"),
            Self::Ja => format!("自動 · {font}"),
            Self::Ko => format!("자동 · {font}"),
        }
    }

    pub fn fmt_update_available_badge(self, tag: &str) -> String {
        match self {
            Self::En => format!("Update {tag}"),
            Self::ZhCn => format!("新版本 {tag}"),
            Self::ZhTw => format!("新版本 {tag}"),
            Self::Ja => format!("更新 {tag}"),
            Self::Ko => format!("업데이트 {tag}"),
        }
    }

    pub fn fmt_update_available_status(self, tag: &str) -> String {
        match self {
            Self::En => format!("New version {tag} is available."),
            Self::ZhCn => format!("发现新版本 {tag}。"),
            Self::ZhTw => format!("發現新版本 {tag}。"),
            Self::Ja => format!("新しいバージョン {tag} が利用可能です。"),
            Self::Ko => format!("새 버전 {tag}을(를) 사용할 수 있습니다."),
        }
    }

    pub fn fmt_update_failed(self, err: &str) -> String {
        match self {
            Self::En => format!("Update check failed: {err}"),
            Self::ZhCn => format!("检查更新失败：{err}"),
            Self::ZhTw => format!("檢查更新失敗：{err}"),
            Self::Ja => format!("更新の確認に失敗しました：{err}"),
            Self::Ko => format!("업데이트 확인 실패: {err}"),
        }
    }
}

impl LanguagePreference {
    /// All selectable language options in display order (`Auto` first).
    pub const ALL: [LanguagePreference; 6] = [
        Self::Auto,
        Self::Fixed(Locale::En),
        Self::Fixed(Locale::ZhCn),
        Self::Fixed(Locale::ZhTw),
        Self::Fixed(Locale::Ja),
        Self::Fixed(Locale::Ko),
    ];

    /// Serialized `config.toml` value.
    #[inline]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::Fixed(locale) => locale.code(),
        }
    }

    /// Parses a `language` value from `config.toml`.
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        if trimmed.eq_ignore_ascii_case("auto") || trimmed.eq_ignore_ascii_case("system") {
            return Some(Self::Auto);
        }
        Locale::parse_tag(trimmed).map(Self::Fixed)
    }

    /// Resolves `Auto` against the OS locale, or returns the explicitly chosen [`Locale`].
    #[inline]
    pub fn resolve(self) -> Locale {
        match self {
            Self::Auto => Locale::system(),
            Self::Fixed(locale) => locale,
        }
    }

    /// Resolves against an explicit system locale (useful for deterministic unit tests).
    #[inline]
    pub const fn resolve_with(self, system: Locale) -> Locale {
        match self {
            Self::Auto => system,
            Self::Fixed(locale) => locale,
        }
    }
}

fn detect_system_locale() -> Locale {
    // Honor POSIX locale env vars first on all platforms (standard on Linux and handy for testing).
    for key in ["LC_ALL", "LC_MESSAGES", "LANG"] {
        if let Ok(val) = env::var(key) {
            let trimmed = val.trim();
            if trimmed.is_empty() {
                continue;
            }
            if let Some(locale) = Locale::parse_tag(trimmed) {
                return locale;
            }
        }
    }

    #[cfg(target_os = "windows")]
    if let Some(locale) = detect_windows_locale() {
        return locale;
    }

    #[cfg(target_os = "macos")]
    if let Some(locale) = detect_macos_locale() {
        return locale;
    }

    Locale::En
}

#[cfg(target_os = "windows")]
fn detect_windows_locale() -> Option<Locale> {
    #[link(name = "kernel32")]
    extern "system" {
        fn GetUserDefaultUILanguage() -> u16;
    }
    // SAFETY: `GetUserDefaultUILanguage` takes no arguments and returns a LANGID u16.
    let lang_id = unsafe { GetUserDefaultUILanguage() };
    let primary = lang_id & 0x03ff;
    let sublang = lang_id >> 10;
    match primary {
        0x04 => Some(match sublang {
            0x02 | 0x04 => Locale::ZhCn, // PRC / Singapore
            _ => Locale::ZhTw,           // Taiwan / Hong Kong / Macao
        }),
        0x11 => Some(Locale::Ja),
        0x12 => Some(Locale::Ko),
        0x09 => Some(Locale::En),
        _ => None,
    }
}

#[cfg(target_os = "macos")]
fn detect_macos_locale() -> Option<Locale> {
    use std::ffi::{c_char, c_void, CStr};

    #[link(name = "CoreFoundation", kind = "framework")]
    extern "C" {
        fn CFLocaleCopyPreferredLanguages() -> *const c_void;
        fn CFArrayGetCount(array: *const c_void) -> isize;
        fn CFArrayGetValueAtIndex(array: *const c_void, idx: isize) -> *const c_void;
        fn CFStringGetCString(
            the_string: *const c_void,
            buffer: *mut c_char,
            buffer_size: isize,
            encoding: u32,
        ) -> u8;
        fn CFRelease(cf: *const c_void);
    }

    const UTF8: u32 = 0x0800_0100;
    // SAFETY: CoreFoundation array returned by `CFLocaleCopyPreferredLanguages` follows the
    // Create Rule and is released before returning.
    unsafe {
        let langs = CFLocaleCopyPreferredLanguages();
        if langs.is_null() {
            return None;
        }
        let count = CFArrayGetCount(langs);
        let mut found = None;
        let mut buf = [0 as c_char; 64];
        for i in 0..count {
            let item = CFArrayGetValueAtIndex(langs, i);
            if !item.is_null()
                && CFStringGetCString(item, buf.as_mut_ptr(), buf.len() as isize, UTF8) != 0
            {
                if let Ok(tag) = CStr::from_ptr(buf.as_ptr()).to_str() {
                    if let Some(locale) = Locale::parse_tag(tag) {
                        found = Some(locale);
                        break;
                    }
                }
            }
        }
        CFRelease(langs);
        found
    }
}

/// Complete compile-time-checked UI string table for shell chrome.
pub struct Strings {
    // Top-level menus
    pub menu_file: &'static str,
    pub menu_view: &'static str,
    pub menu_options: &'static str,
    pub menu_help: &'static str,

    // Menu & context menu items
    pub open_file: &'static str,
    pub open_folder: &'static str,
    pub edit_external: &'static str,
    pub reload: &'static str,
    pub quit: &'static str,
    pub find_in_doc: &'static str,
    pub sidebar: &'static str,
    pub wrap_code_lines: &'static str,
    pub zoom_in: &'static str,
    pub zoom_out: &'static str,
    pub reset_zoom: &'static str,
    pub scroll_to_top: &'static str,
    pub switch_to_light: &'static str,
    pub switch_to_dark: &'static str,
    pub show_all_files_menu: &'static str,
    pub settings_ellipsis: &'static str,
    pub welcome_guide: &'static str,
    pub keyboard_shortcuts: &'static str,
    pub github_repository: &'static str,
    pub report_an_issue: &'static str,
    pub about_mdview: &'static str,
    pub copy: &'static str,

    // File dialogs & window / chrome states
    pub prompt_open_markdown: &'static str,
    pub prompt_open_folder: &'static str,
    pub document_fallback: &'static str,
    pub untitled: &'static str,
    pub welcome_title: &'static str,
    pub showcase_subtitle: &'static str,
    pub loading_ellipsis: &'static str,
    pub dismiss: &'static str,
    pub empty_markdown_doc: &'static str,
    pub unsupported_file: &'static str,
    pub unsupported_generic_msg: &'static str,
    pub open_with_default_app: &'static str,
    pub rendering_equation: &'static str,
    pub rendering_diagram: &'static str,

    // Sidebar / Files
    pub no_folder_opened: &'static str,
    pub loading_folder: &'static str,
    pub folder_empty: &'static str,
    pub folder_no_markdown: &'static str,

    // Find bar
    pub find_label: &'static str,
    pub find_searching: &'static str,
    pub find_no_matches: &'static str,
    pub find_prev: &'static str,
    pub find_next: &'static str,

    // Status bar & font popover
    pub theme_github_dark: &'static str,
    pub theme_github_light: &'static str,
    pub theme_system_dark: &'static str,
    pub theme_system_light: &'static str,
    pub wrap_short: &'static str,
    pub scroll_short: &'static str,
    pub reset: &'static str,
    pub fonts_ellipsis: &'static str,

    // Transient notices
    pub notice_not_regular_file: &'static str,
    pub notice_open_failed: &'static str,
    pub notice_lossy_utf8_open: &'static str,
    pub notice_lossy_utf8_reload: &'static str,
    pub notice_copied_selection: &'static str,
    pub notice_copied_code: &'static str,
    pub notice_copied_source: &'static str,
    pub notice_math_enabled: &'static str,
    pub notice_math_raw: &'static str,
    pub notice_mermaid_enabled: &'static str,
    pub notice_mermaid_raw: &'static str,
    pub notice_show_all_files: &'static str,
    pub notice_show_md_only: &'static str,
    pub notice_code_wrap_on: &'static str,
    pub notice_code_wrap_off: &'static str,
    pub notice_open_local_to_edit: &'static str,
    pub notice_editor_auto: &'static str,
    pub notice_reset_all_shortcuts: &'static str,

    // Settings modal chrome
    pub settings_title: &'static str,
    pub settings_saved_auto: &'static str,
    pub tab_appearance: &'static str,
    pub tab_typography: &'static str,
    pub tab_general: &'static str,
    pub tab_shortcuts: &'static str,

    // Settings — Appearance
    pub appearance_subtitle: &'static str,
    pub section_theme: &'static str,
    pub color_theme_title: &'static str,
    pub color_theme_desc: &'static str,
    pub theme_card_dark: &'static str,
    pub theme_card_light: &'static str,
    pub theme_card_system: &'static str,
    pub theme_card_auto_sub: &'static str,
    pub section_layout: &'static str,
    pub reading_width_title: &'static str,
    pub reading_width_desc: &'static str,
    pub width_compact: &'static str,
    pub width_standard: &'static str,
    pub width_wide: &'static str,
    pub width_full: &'static str,

    // Settings — Typography
    pub typography_subtitle: &'static str,
    pub section_scale: &'static str,
    pub section_font_families: &'static str,
    pub display_font_title: &'static str,
    pub display_font_desc: &'static str,
    pub mono_font_title: &'static str,
    pub mono_font_desc: &'static str,
    pub preview_heading: &'static str,
    pub preview_live: &'static str,
    pub preview_body_prefix: &'static str,
    pub preview_body_suffix: &'static str,
    pub base_font_size_title: &'static str,
    pub base_font_size_desc: &'static str,
    pub quick_presets: &'static str,
    pub change_ellipsis: &'static str,
    pub system_default: &'static str,
    pub font_sample_prose: &'static str,
    pub back_with_arrow: &'static str,
    pub font_tab_display: &'static str,
    pub font_tab_code: &'static str,
    pub search_fonts_placeholder: &'static str,
    pub monospace_only: &'static str,
    pub all_fonts: &'static str,

    // Settings — General
    pub general_subtitle: &'static str,
    pub section_language: &'static str,
    pub interface_language_title: &'static str,
    pub interface_language_desc: &'static str,
    pub language_auto: &'static str,
    pub section_external_editor: &'static str,
    pub section_file_browser: &'static str,
    pub show_all_files_title: &'static str,
    pub show_all_files_desc: &'static str,
    pub markdown_only: &'static str,
    pub show_all: &'static str,
    pub section_rendering: &'static str,
    pub code_wrap_title: &'static str,
    pub code_wrap_desc: &'static str,
    pub horizontal_scroll: &'static str,
    pub soft_wrap: &'static str,
    pub latex_math_title: &'static str,
    pub latex_math_desc: &'static str,
    pub mermaid_title: &'static str,
    pub mermaid_desc: &'static str,
    pub rendered: &'static str,
    pub raw_source: &'static str,
    pub image_loading: &'static str,
    pub section_network_updates: &'static str,
    pub remote_images_title: &'static str,
    pub remote_images_desc: &'static str,
    pub auto_check_updates_title: &'static str,
    pub auto_check_updates_desc: &'static str,
    pub toggle_on: &'static str,
    pub toggle_off: &'static str,
    pub menu_check_for_updates: &'static str,
    pub check_now: &'static str,
    pub checking_updates: &'static str,
    pub update_up_to_date: &'static str,
    pub download_update: &'static str,
    pub editor_auto: &'static str,
    pub editor_system_text: &'static str,
    pub external_editor_title: &'static str,
    pub external_editor_desc: &'static str,
    pub editor_custom: &'static str,
    pub custom_command: &'static str,
    pub custom_command_apply_hint: &'static str,
    pub custom_command_placeholder: &'static str,
    pub apply: &'static str,
    pub test_btn: &'static str,
    pub custom_command_help: &'static str,

    // Settings — Shortcuts
    pub shortcuts_subtitle: &'static str,
    pub reset_all: &'static str,
    pub col_action: &'static str,
    pub col_shortcut: &'static str,
    pub press_shortcut: &'static str,

    // KeyAction labels
    pub action_open_file: &'static str,
    pub action_edit_file: &'static str,
    pub action_reload_file: &'static str,
    pub action_find: &'static str,
    pub action_toggle_sidebar: &'static str,
    pub action_toggle_code_wrap: &'static str,
    pub action_toggle_theme: &'static str,
    pub action_open_settings: &'static str,
    pub action_zoom_in: &'static str,
    pub action_zoom_out: &'static str,
    pub action_reset_zoom: &'static str,
    pub action_scroll_to_top: &'static str,
    pub action_scroll_to_bottom: &'static str,
    pub action_quit: &'static str,

    // About & Shortcuts modals
    pub about_subtitle: &'static str,
    pub about_tagline: &'static str,
    pub about_license: &'static str,
    pub about_built_with: &'static str,
    pub about_repository: &'static str,
    pub close: &'static str,
    pub shortcuts_modal_subtitle: &'static str,
    pub shortcuts_group_file: &'static str,
    pub shortcuts_group_view: &'static str,
    pub shortcuts_group_selection: &'static str,
    pub shortcut_page_down_up: &'static str,
    pub shortcut_scroll_down_up: &'static str,
    pub shortcut_find_next_prev: &'static str,
    pub shortcut_copy_selection: &'static str,
    pub shortcut_close_overlay: &'static str,
    pub shortcuts_footer_tip: &'static str,
}

const EN: Strings = Strings {
    menu_file: "File",
    menu_view: "View",
    menu_options: "Options",
    menu_help: "Help",

    open_file: "Open File…",
    open_folder: "Open Folder…",
    edit_external: "Edit in External Editor",
    reload: "Reload",
    quit: "Quit",
    find_in_doc: "Find in Document…",
    sidebar: "Sidebar",
    wrap_code_lines: "Wrap Code Lines",
    zoom_in: "Zoom In",
    zoom_out: "Zoom Out",
    reset_zoom: "Reset Zoom",
    scroll_to_top: "Scroll to Top",
    switch_to_light: "Switch to Light Theme",
    switch_to_dark: "Switch to Dark Theme",
    show_all_files_menu: "Show All Files in Sidebar",
    settings_ellipsis: "Settings…",
    welcome_guide: "Welcome Guide",
    keyboard_shortcuts: "Keyboard Shortcuts",
    github_repository: "GitHub Repository",
    report_an_issue: "Report an Issue",
    about_mdview: "About mdview",
    copy: "Copy",

    prompt_open_markdown: "Open Markdown File",
    prompt_open_folder: "Open Folder",
    document_fallback: "Document",
    untitled: "Untitled",
    welcome_title: "Welcome",
    showcase_subtitle: "Showcase",
    loading_ellipsis: "Loading…",
    dismiss: "Dismiss",
    empty_markdown_doc: "Empty Markdown document",
    unsupported_file: "Unsupported file",
    unsupported_generic_msg: "This file type isn't supported — mdview only renders Markdown.",
    open_with_default_app: "Open with Default App",
    rendering_equation: "Rendering equation…",
    rendering_diagram: "Rendering diagram…",

    no_folder_opened: "No folder opened",
    loading_folder: "Loading folder…",
    folder_empty: "This folder is empty.",
    folder_no_markdown: "No Markdown files or subfolders.",

    find_label: "Find",
    find_searching: "Searching…",
    find_no_matches: "No matches",
    find_prev: "Prev",
    find_next: "Next",

    theme_github_dark: "GitHub Dark",
    theme_github_light: "GitHub Light",
    theme_system_dark: "System Dark",
    theme_system_light: "System Light",
    wrap_short: "Wrap",
    scroll_short: "Scroll",
    reset: "Reset",
    fonts_ellipsis: "Fonts…",

    notice_not_regular_file: "Not a regular file",
    notice_open_failed: "Open failed",
    notice_lossy_utf8_open: "Opened with non-UTF-8 characters replaced",
    notice_lossy_utf8_reload: "Reloaded with non-UTF-8 characters replaced",
    notice_copied_selection: "Copied selection",
    notice_copied_code: "Copied code block to clipboard",
    notice_copied_source: "Copied source to clipboard",
    notice_math_enabled: "LaTeX math rendering enabled",
    notice_math_raw: "LaTeX math showing raw source",
    notice_mermaid_enabled: "Mermaid diagram rendering enabled",
    notice_mermaid_raw: "Mermaid diagrams showing raw source",
    notice_show_all_files: "Showing all files in sidebar",
    notice_show_md_only: "Showing Markdown files only",
    notice_code_wrap_on: "Code line wrapping enabled",
    notice_code_wrap_off: "Code line wrapping disabled",
    notice_open_local_to_edit: "Open a local Markdown file to edit externally",
    notice_editor_auto: "External editor set to Auto",
    notice_reset_all_shortcuts: "Reset all keyboard shortcuts to defaults",

    settings_title: "Settings",
    settings_saved_auto: "Saved automatically",
    tab_appearance: "Appearance",
    tab_typography: "Typography",
    tab_general: "General",
    tab_shortcuts: "Shortcuts",

    appearance_subtitle: "Choose a GitHub palette and comfortable reading column width.",
    section_theme: "THEME",
    color_theme_title: "Color Theme",
    color_theme_desc: "Choose a fixed palette or follow your system appearance.",
    theme_card_dark: "Dark",
    theme_card_light: "Light",
    theme_card_system: "System",
    theme_card_auto_sub: "Automatic",
    section_layout: "LAYOUT",
    reading_width_title: "Reading Column Width",
    reading_width_desc: "Maximum content width for centered Markdown prose and tables.",
    width_compact: "Compact",
    width_standard: "Standard",
    width_wide: "Wide",
    width_full: "Full",

    typography_subtitle: "Tune prose scale and choose installed Display and Monospace fonts.",
    section_scale: "SCALE",
    section_font_families: "FONT FAMILIES",
    display_font_title: "Display Font",
    display_font_desc: "Prose paragraphs, lists, tables, and headings",
    mono_font_title: "Code Monospace Font",
    mono_font_desc: "Fenced code blocks and inline code spans",
    preview_heading: "Heading Preview",
    preview_live: "LIVE",
    preview_body_prefix: "Body text with",
    preview_body_suffix: "& 中文排版效果",
    base_font_size_title: "Base Font Size",
    base_font_size_desc: "Scales document prose, headings, and code proportionally.",
    quick_presets: "Quick presets",
    change_ellipsis: "Change…",
    system_default: "System Default",
    font_sample_prose: "The quick brown fox jumps over the lazy dog · 中文排版效果",
    back_with_arrow: "← Back",
    font_tab_display: "Display",
    font_tab_code: "Code",
    search_fonts_placeholder: "Search installed fonts…",
    monospace_only: "Monospace only",
    all_fonts: "All fonts",

    general_subtitle: "Configure language, external editor, rendering options, and file browser.",
    section_language: "LANGUAGE",
    interface_language_title: "Interface Language",
    interface_language_desc: "Follow your system language or pin a UI language immediately.",
    language_auto: "Auto",
    section_external_editor: "EXTERNAL EDITOR",
    section_file_browser: "FILE BROWSER",
    show_all_files_title: "Show All Files",
    show_all_files_desc: "Display non-Markdown and hidden files in the Files sidebar.",
    markdown_only: "Markdown Only",
    show_all: "Show All",
    section_rendering: "RENDERING",
    code_wrap_title: "Code Block Line Wrapping",
    code_wrap_desc: "Wrap long code lines instead of showing a horizontal scrollbar.",
    horizontal_scroll: "Horizontal Scroll",
    soft_wrap: "Soft Wrap",
    latex_math_title: "LaTeX Math",
    latex_math_desc: "Typeset inline $...$ and display $$...$$ equations with RaTeX.",
    mermaid_title: "Mermaid Diagrams",
    mermaid_desc: "Render ```mermaid fenced blocks as vector-rasterized diagrams.",
    rendered: "Rendered",
    raw_source: "Raw Source",
    image_loading: "Loading image…",
    section_network_updates: "NETWORK & UPDATES",
    remote_images_title: "Online Images",
    remote_images_desc: "Fetch and display embedded http:// and https:// images in Markdown.",
    auto_check_updates_title: "Automatically Check for Updates",
    auto_check_updates_desc: "Check GitHub Releases once on startup for newer versions of mdview.",
    toggle_on: "On",
    toggle_off: "Off",
    menu_check_for_updates: "Check for Updates…",
    check_now: "Check Now",
    checking_updates: "Checking…",
    update_up_to_date: "You are up to date.",
    download_update: "Download",
    editor_auto: "Auto",
    editor_system_text: "System text editor",
    external_editor_title: "External Editor",
    external_editor_desc: "Application launched by the titlebar Edit button or Edit shortcut.",
    editor_custom: "Custom",
    custom_command: "Custom Command",
    custom_command_apply_hint: "Press Enter or click Apply to save",
    custom_command_placeholder: "e.g. code --reuse-window {file}",
    apply: "Apply",
    test_btn: "Test",
    custom_command_help:
        "Use {file} to place the document path, or omit it to append automatically. Leave empty for Auto mode.",

    shortcuts_subtitle: "Click a shortcut to rebind. Press Esc to cancel or Backspace to reset.",
    reset_all: "Reset All",
    col_action: "ACTION",
    col_shortcut: "SHORTCUT",
    press_shortcut: "Press shortcut…",

    action_open_file: "Open Markdown file",
    action_edit_file: "Edit in external editor",
    action_reload_file: "Reload current file",
    action_find: "Find in document",
    action_toggle_sidebar: "Toggle sidebar",
    action_toggle_code_wrap: "Toggle code line wrap",
    action_toggle_theme: "Toggle Light / Dark theme",
    action_open_settings: "Open Settings",
    action_zoom_in: "Zoom in",
    action_zoom_out: "Zoom out",
    action_reset_zoom: "Reset zoom",
    action_scroll_to_top: "Scroll to top",
    action_scroll_to_bottom: "Scroll to bottom",
    action_quit: "Quit mdview",

    about_subtitle: "Version, license, and project links",
    about_tagline: "Read-only Markdown viewer with folders, Find and live reload.",
    about_license: "License",
    about_built_with: "Built with",
    about_repository: "Repository",
    close: "Close",
    shortcuts_modal_subtitle: "All keyboard bindings active across mdview",
    shortcuts_group_file: "FILE & APP",
    shortcuts_group_view: "VIEW & NAVIGATION",
    shortcuts_group_selection: "SELECTION & OVERLAYS",
    shortcut_page_down_up: "Page down / up",
    shortcut_scroll_down_up: "Scroll down / up",
    shortcut_find_next_prev: "Next / previous match in Find",
    shortcut_copy_selection: "Copy selected text",
    shortcut_close_overlay: "Close menu, modal, or selection",
    shortcuts_footer_tip: "Right-click in the document for quick actions.",
};

const ZH_CN: Strings = Strings {
    menu_file: "文件",
    menu_view: "视图",
    menu_options: "选项",
    menu_help: "帮助",

    open_file: "打开文件…",
    open_folder: "打开文件夹…",
    edit_external: "在外部编辑器中打开",
    reload: "重新加载",
    quit: "退出",
    find_in_doc: "文内查找…",
    sidebar: "侧栏",
    wrap_code_lines: "代码自动换行",
    zoom_in: "放大",
    zoom_out: "缩小",
    reset_zoom: "重置缩放",
    scroll_to_top: "回到顶部",
    switch_to_light: "切换至浅色主题",
    switch_to_dark: "切换至深色主题",
    show_all_files_menu: "侧栏显示所有文件",
    settings_ellipsis: "设置…",
    welcome_guide: "欢迎指南",
    keyboard_shortcuts: "快捷键",
    github_repository: "GitHub 仓库",
    report_an_issue: "反馈问题",
    about_mdview: "关于 mdview",
    copy: "复制",

    prompt_open_markdown: "打开 Markdown 文件",
    prompt_open_folder: "打开文件夹",
    document_fallback: "文档",
    untitled: "无标题",
    welcome_title: "欢迎",
    showcase_subtitle: "示例",
    loading_ellipsis: "加载中…",
    dismiss: "关闭",
    empty_markdown_doc: "空 Markdown 文档",
    unsupported_file: "不支持的文件",
    unsupported_generic_msg: "不支持此文件类型 — mdview 仅渲染 Markdown 文档。",
    open_with_default_app: "用默认应用打开",
    rendering_equation: "正在渲染公式…",
    rendering_diagram: "正在渲染图表…",

    no_folder_opened: "未打开文件夹",
    loading_folder: "正在加载文件夹…",
    folder_empty: "此文件夹为空。",
    folder_no_markdown: "没有 Markdown 文件或子文件夹。",

    find_label: "查找",
    find_searching: "搜索中…",
    find_no_matches: "无匹配项",
    find_prev: "上一个",
    find_next: "下一个",

    theme_github_dark: "GitHub 深色",
    theme_github_light: "GitHub 浅色",
    theme_system_dark: "跟随系统 · 深色",
    theme_system_light: "跟随系统 · 浅色",
    wrap_short: "换行",
    scroll_short: "滚动",
    reset: "重置",
    fonts_ellipsis: "字体…",

    notice_not_regular_file: "不是普通文件",
    notice_open_failed: "打开失败",
    notice_lossy_utf8_open: "已打开（已替换非 UTF-8 字符）",
    notice_lossy_utf8_reload: "已重新加载（已替换非 UTF-8 字符）",
    notice_copied_selection: "已复制选中文本",
    notice_copied_code: "已复制代码块到剪贴板",
    notice_copied_source: "已复制源码到剪贴板",
    notice_math_enabled: "已开启 LaTeX 公式渲染",
    notice_math_raw: "LaTeX 公式切换为源码显示",
    notice_mermaid_enabled: "已开启 Mermaid 图表渲染",
    notice_mermaid_raw: "Mermaid 图表切换为源码显示",
    notice_show_all_files: "侧栏已显示所有文件",
    notice_show_md_only: "侧栏仅显示 Markdown 文件",
    notice_code_wrap_on: "已开启代码自动换行",
    notice_code_wrap_off: "已关闭代码自动换行",
    notice_open_local_to_edit: "请先打开本地 Markdown 文件再外部编辑",
    notice_editor_auto: "外部编辑器已设为自动",
    notice_reset_all_shortcuts: "已将所有快捷键重置为默认",

    settings_title: "设置",
    settings_saved_auto: "自动保存",
    tab_appearance: "外观",
    tab_typography: "排版",
    tab_general: "常规",
    tab_shortcuts: "快捷键",

    appearance_subtitle: "选择 GitHub 配色方案与舒适的阅读列宽。",
    section_theme: "主题",
    color_theme_title: "颜色主题",
    color_theme_desc: "选择固定配色方案，或跟随系统外观自动切换。",
    theme_card_dark: "深色",
    theme_card_light: "浅色",
    theme_card_system: "跟随系统",
    theme_card_auto_sub: "自动适配",
    section_layout: "布局",
    reading_width_title: "阅读列宽",
    reading_width_desc: "居中 Markdown 正文与表格的最大内容宽度。",
    width_compact: "紧凑",
    width_standard: "标准",
    width_wide: "宽栏",
    width_full: "全宽",

    typography_subtitle: "调整正文字号，并选择系统已安装的正文与等宽字体。",
    section_scale: "缩放",
    section_font_families: "字体族",
    display_font_title: "正文字体",
    display_font_desc: "正文段落、列表、表格与标题",
    mono_font_title: "代码等宽字体",
    mono_font_desc: "围栏代码块与行内代码",
    preview_heading: "标题预览",
    preview_live: "实时",
    preview_body_prefix: "正文包含",
    preview_body_suffix: "与中文排版效果",
    base_font_size_title: "基础字号",
    base_font_size_desc: "按比例缩放正文、标题和代码字号。",
    quick_presets: "快捷预设",
    change_ellipsis: "更改…",
    system_default: "系统默认",
    font_sample_prose: "The quick brown fox jumps over the lazy dog · 中文排版效果",
    back_with_arrow: "← 返回",
    font_tab_display: "正文",
    font_tab_code: "代码",
    search_fonts_placeholder: "搜索已安装字体…",
    monospace_only: "仅等宽字体",
    all_fonts: "全部字体",

    general_subtitle: "配置界面语言、外部编辑器、渲染选项与文件浏览器。",
    section_language: "语言",
    interface_language_title: "界面语言",
    interface_language_desc: "跟随系统语言，或立即固定为指定界面语言。",
    language_auto: "跟随系统",
    section_external_editor: "外部编辑器",
    section_file_browser: "文件浏览器",
    show_all_files_title: "显示所有文件",
    show_all_files_desc: "在文件侧栏中显示非 Markdown 及隐藏文件。",
    markdown_only: "仅 Markdown",
    show_all: "全部文件",
    section_rendering: "渲染",
    code_wrap_title: "代码块自动换行",
    code_wrap_desc: "自动折行过长的代码行，而非显示水平滚动条。",
    horizontal_scroll: "横向滚动",
    soft_wrap: "自动换行",
    latex_math_title: "LaTeX 数学公式",
    latex_math_desc: "使用 RaTeX 排版行内 $...$ 与块级 $$...$$ 公式。",
    mermaid_title: "Mermaid 图表",
    mermaid_desc: "将 ```mermaid 代码块渲染为矢量光栅化图表。",
    rendered: "渲染视图",
    raw_source: "原始源码",
    image_loading: "正在加载图片…",
    section_network_updates: "网络与更新",
    remote_images_title: "加载在线图片",
    remote_images_desc: "加载并显示 Markdown 中内嵌的 http:// 与 https:// 网络图片。",
    auto_check_updates_title: "自动检查更新",
    auto_check_updates_desc: "启动时自动检查 GitHub Releases 是否有新版本。",
    toggle_on: "开启",
    toggle_off: "关闭",
    menu_check_for_updates: "检查更新…",
    check_now: "立即检查",
    checking_updates: "正在检查…",
    update_up_to_date: "已是最新版本。",
    download_update: "前往下载",
    editor_auto: "自动",
    editor_system_text: "系统默认文本编辑器",
    external_editor_title: "外部编辑器",
    external_editor_desc: "点击标题栏编辑按钮或按下编辑快捷键时启动的应用。",
    editor_custom: "自定义",
    custom_command: "自定义命令",
    custom_command_apply_hint: "按 Enter 或点击“应用”保存",
    custom_command_placeholder: "例如 code --reuse-window {file}",
    apply: "应用",
    test_btn: "测试",
    custom_command_help:
        "使用 {file} 指定文档路径，省略时自动追加到末尾；留空则使用自动模式。",

    shortcuts_subtitle: "点击快捷键即可重新绑定，按 Esc 取消，按 Backspace 恢复默认。",
    reset_all: "全部重置",
    col_action: "操作",
    col_shortcut: "快捷键",
    press_shortcut: "请按下快捷键…",

    action_open_file: "打开 Markdown 文件",
    action_edit_file: "在外部编辑器中打开",
    action_reload_file: "重新加载当前文件",
    action_find: "文内查找",
    action_toggle_sidebar: "切换侧栏",
    action_toggle_code_wrap: "切换代码自动换行",
    action_toggle_theme: "切换浅色 / 深色主题",
    action_open_settings: "打开设置",
    action_zoom_in: "放大",
    action_zoom_out: "缩小",
    action_reset_zoom: "重置缩放",
    action_scroll_to_top: "滚动到顶部",
    action_scroll_to_bottom: "滚动到底部",
    action_quit: "退出 mdview",

    about_subtitle: "版本、许可证与项目链接",
    about_tagline: "支持文件夹浏览、文内查找与实时重载的只读 Markdown 阅读器。",
    about_license: "许可证",
    about_built_with: "构建技术",
    about_repository: "代码仓库",
    close: "关闭",
    shortcuts_modal_subtitle: "mdview 中当前生效的全部快捷键",
    shortcuts_group_file: "文件与应用",
    shortcuts_group_view: "视图与导航",
    shortcuts_group_selection: "选择与浮层",
    shortcut_page_down_up: "向下 / 向上翻页",
    shortcut_scroll_down_up: "向下 / 向上滚动",
    shortcut_find_next_prev: "查找下一个 / 上一个匹配项",
    shortcut_copy_selection: "复制选中文本",
    shortcut_close_overlay: "关闭菜单、弹窗或清除选区",
    shortcuts_footer_tip: "在文档中右键可打开快捷操作菜单。",
};

const ZH_TW: Strings = Strings {
    menu_file: "檔案",
    menu_view: "檢視",
    menu_options: "選項",
    menu_help: "說明",

    open_file: "開啟檔案…",
    open_folder: "開啟資料夾…",
    edit_external: "以外部編輯器開啟",
    reload: "重新載入",
    quit: "結束",
    find_in_doc: "文件內尋找…",
    sidebar: "側欄",
    wrap_code_lines: "程式碼自動換行",
    zoom_in: "放大",
    zoom_out: "縮小",
    reset_zoom: "重設縮放",
    scroll_to_top: "捲動至頂部",
    switch_to_light: "切換為淺色主題",
    switch_to_dark: "切換為深色主題",
    show_all_files_menu: "側欄顯示所有檔案",
    settings_ellipsis: "設定…",
    welcome_guide: "歡迎指南",
    keyboard_shortcuts: "快捷鍵",
    github_repository: "GitHub 儲存庫",
    report_an_issue: "回報問題",
    about_mdview: "關於 mdview",
    copy: "複製",

    prompt_open_markdown: "開啟 Markdown 檔案",
    prompt_open_folder: "開啟資料夾",
    document_fallback: "文件",
    untitled: "未命名",
    welcome_title: "歡迎",
    showcase_subtitle: "範例",
    loading_ellipsis: "載入中…",
    dismiss: "關閉",
    empty_markdown_doc: "空白 Markdown 文件",
    unsupported_file: "不支援的檔案",
    unsupported_generic_msg: "不支援此檔案類型 — mdview 僅渲染 Markdown 文件。",
    open_with_default_app: "以預設應用程式開啟",
    rendering_equation: "正在渲染公式…",
    rendering_diagram: "正在渲染圖表…",

    no_folder_opened: "尚未開啟資料夾",
    loading_folder: "正在載入資料夾…",
    folder_empty: "此資料夾為空。",
    folder_no_markdown: "沒有 Markdown 檔案或子資料夾。",

    find_label: "尋找",
    find_searching: "搜尋中…",
    find_no_matches: "無相符結果",
    find_prev: "上一個",
    find_next: "下一個",

    theme_github_dark: "GitHub 深色",
    theme_github_light: "GitHub 淺色",
    theme_system_dark: "跟隨系統 · 深色",
    theme_system_light: "跟隨系統 · 淺色",
    wrap_short: "換行",
    scroll_short: "捲動",
    reset: "重設",
    fonts_ellipsis: "字體…",

    notice_not_regular_file: "不是一般檔案",
    notice_open_failed: "開啟失敗",
    notice_lossy_utf8_open: "已開啟（已替換非 UTF-8 字元）",
    notice_lossy_utf8_reload: "已重新載入（已替換非 UTF-8 字元）",
    notice_copied_selection: "已複製選取文字",
    notice_copied_code: "已複製程式碼區塊至剪貼簿",
    notice_copied_source: "已複製原始碼至剪貼簿",
    notice_math_enabled: "已開啟 LaTeX 公式渲染",
    notice_math_raw: "LaTeX 公式切換為原始碼顯示",
    notice_mermaid_enabled: "已開啟 Mermaid 圖表渲染",
    notice_mermaid_raw: "Mermaid 圖表切換為原始碼顯示",
    notice_show_all_files: "側欄已顯示所有檔案",
    notice_show_md_only: "側欄僅顯示 Markdown 檔案",
    notice_code_wrap_on: "已開啟程式碼自動換行",
    notice_code_wrap_off: "已關閉程式碼自動換行",
    notice_open_local_to_edit: "請先開啟本機 Markdown 檔案再外部編輯",
    notice_editor_auto: "外部編輯器已設為自動",
    notice_reset_all_shortcuts: "已將所有快捷鍵重設為預設值",

    settings_title: "設定",
    settings_saved_auto: "自動儲存",
    tab_appearance: "外觀",
    tab_typography: "排版",
    tab_general: "一般",
    tab_shortcuts: "快捷鍵",

    appearance_subtitle: "選擇 GitHub 配色方案與舒適的閱讀欄寬。",
    section_theme: "主題",
    color_theme_title: "色彩主題",
    color_theme_desc: "選擇固定配色方案，或跟隨系統外觀自動切換。",
    theme_card_dark: "深色",
    theme_card_light: "淺色",
    theme_card_system: "跟隨系統",
    theme_card_auto_sub: "自動切換",
    section_layout: "版面配置",
    reading_width_title: "閱讀欄寬",
    reading_width_desc: "置中 Markdown 內文與表格的最大內容寬度。",
    width_compact: "精簡",
    width_standard: "標準",
    width_wide: "寬欄",
    width_full: "全寬",

    typography_subtitle: "調整內文字級，並選擇系統已安裝的內文與等寬字體。",
    section_scale: "縮放",
    section_font_families: "字體家族",
    display_font_title: "內文字體",
    display_font_desc: "內文段落、清單、表格與標題",
    mono_font_title: "程式碼等寬字體",
    mono_font_desc: "圍欄程式碼區塊與行內程式碼",
    preview_heading: "標題預覽",
    preview_live: "即時",
    preview_body_prefix: "內文包含",
    preview_body_suffix: "與繁體中文排版效果",
    base_font_size_title: "基礎字級",
    base_font_size_desc: "依比例縮放內文、標題與程式碼大小。",
    quick_presets: "快速預設",
    change_ellipsis: "變更…",
    system_default: "系統預設",
    font_sample_prose: "The quick brown fox jumps over the lazy dog · 繁體中文排版效果",
    back_with_arrow: "← 返回",
    font_tab_display: "內文",
    font_tab_code: "程式碼",
    search_fonts_placeholder: "搜尋已安裝字體…",
    monospace_only: "僅等寬字體",
    all_fonts: "全部字體",

    general_subtitle: "設定介面語言、外部編輯器、渲染選項與檔案瀏覽器。",
    section_language: "語言",
    interface_language_title: "介面語言",
    interface_language_desc: "跟隨系統語言，或立即指定介面語言。",
    language_auto: "跟隨系統",
    section_external_editor: "外部編輯器",
    section_file_browser: "檔案瀏覽器",
    show_all_files_title: "顯示所有檔案",
    show_all_files_desc: "在檔案側欄中顯示非 Markdown 與隱藏檔案。",
    markdown_only: "僅 Markdown",
    show_all: "全部檔案",
    section_rendering: "渲染",
    code_wrap_title: "程式碼區塊自動換行",
    code_wrap_desc: "自動折行過長程式碼，而非顯示水平捲軸。",
    horizontal_scroll: "水平捲動",
    soft_wrap: "自動換行",
    latex_math_title: "LaTeX 數學公式",
    latex_math_desc: "使用 RaTeX 排版行內 $...$ 與區塊 $$...$$ 公式。",
    mermaid_title: "Mermaid 圖表",
    mermaid_desc: "將 ```mermaid 區塊渲染為向量光柵化圖表。",
    rendered: "渲染檢視",
    raw_source: "原始碼",
    image_loading: "正在載入圖片…",
    section_network_updates: "網路與更新",
    remote_images_title: "載入線上圖片",
    remote_images_desc: "載入並顯示 Markdown 中內嵌的 http:// 與 https:// 網路圖片。",
    auto_check_updates_title: "自動檢查更新",
    auto_check_updates_desc: "啟動時自動檢查 GitHub Releases 是否有新版本。",
    toggle_on: "開啟",
    toggle_off: "關閉",
    menu_check_for_updates: "檢查更新…",
    check_now: "立即檢查",
    checking_updates: "正在檢查…",
    update_up_to_date: "已是最新版本。",
    download_update: "前往下載",
    editor_auto: "自動",
    editor_system_text: "系統預設文字編輯器",
    external_editor_title: "外部編輯器",
    external_editor_desc: "點擊標題列編輯按鈕或按下編輯快捷鍵時啟動的應用程式。",
    editor_custom: "自訂",
    custom_command: "自訂命令",
    custom_command_apply_hint: "按 Enter 或點擊「套用」儲存",
    custom_command_placeholder: "例如 code --reuse-window {file}",
    apply: "套用",
    test_btn: "測試",
    custom_command_help:
        "使用 {file} 指定文件路徑，省略時自動附加於結尾；留空則使用自動模式。",

    shortcuts_subtitle: "點擊快捷鍵即可重新綁定，按 Esc 取消，按 Backspace 恢復預設。",
    reset_all: "全部重設",
    col_action: "動作",
    col_shortcut: "快捷鍵",
    press_shortcut: "請按下快捷鍵…",

    action_open_file: "開啟 Markdown 檔案",
    action_edit_file: "以外部編輯器開啟",
    action_reload_file: "重新載入目前檔案",
    action_find: "文件內尋找",
    action_toggle_sidebar: "切換側欄",
    action_toggle_code_wrap: "切換程式碼自動換行",
    action_toggle_theme: "切換淺色 / 深色主題",
    action_open_settings: "開啟設定",
    action_zoom_in: "放大",
    action_zoom_out: "縮小",
    action_reset_zoom: "重設縮放",
    action_scroll_to_top: "捲動至頂部",
    action_scroll_to_bottom: "捲動至底部",
    action_quit: "結束 mdview",

    about_subtitle: "版本、授權條款與專案連結",
    about_tagline: "支援資料夾瀏覽、文件內尋找與即時重載的唯讀 Markdown 閱讀器。",
    about_license: "授權條款",
    about_built_with: "建置技術",
    about_repository: "程式碼儲存庫",
    close: "關閉",
    shortcuts_modal_subtitle: "mdview 中目前生效的所有快捷鍵",
    shortcuts_group_file: "檔案與應用程式",
    shortcuts_group_view: "檢視與導覽",
    shortcuts_group_selection: "選取與浮層",
    shortcut_page_down_up: "向下 / 向上翻頁",
    shortcut_scroll_down_up: "向下 / 向上捲動",
    shortcut_find_next_prev: "尋找下一個 / 上一個相符項",
    shortcut_copy_selection: "複製選取文字",
    shortcut_close_overlay: "關閉選單、視窗或清除選取",
    shortcuts_footer_tip: "在文件中按右鍵可開啟快捷操作選單。",
};

const JA: Strings = Strings {
    menu_file: "ファイル",
    menu_view: "表示",
    menu_options: "オプション",
    menu_help: "ヘルプ",

    open_file: "ファイルを開く…",
    open_folder: "フォルダーを開く…",
    edit_external: "外部エディターで編集",
    reload: "再読み込み",
    quit: "終了",
    find_in_doc: "ドキュメント内を検索…",
    sidebar: "サイドバー",
    wrap_code_lines: "コード行を折り返す",
    zoom_in: "拡大",
    zoom_out: "縮小",
    reset_zoom: "ズームをリセット",
    scroll_to_top: "先頭へスクロール",
    switch_to_light: "ライトテーマに切替",
    switch_to_dark: "ダークテーマに切替",
    show_all_files_menu: "サイドバーに全ファイルを表示",
    settings_ellipsis: "設定…",
    welcome_guide: "ウェルカムガイド",
    keyboard_shortcuts: "キーボードショートカット",
    github_repository: "GitHub リポジトリ",
    report_an_issue: "問題を報告",
    about_mdview: "mdview について",
    copy: "コピー",

    prompt_open_markdown: "Markdown ファイルを開く",
    prompt_open_folder: "フォルダーを開く",
    document_fallback: "ドキュメント",
    untitled: "無題",
    welcome_title: "ようこそ",
    showcase_subtitle: "サンプル",
    loading_ellipsis: "読み込み中…",
    dismiss: "閉じる",
    empty_markdown_doc: "空の Markdown ドキュメント",
    unsupported_file: "非対応ファイル",
    unsupported_generic_msg: "このファイル形式には対応していません — mdview は Markdown のみ表示します。",
    open_with_default_app: "既定のアプリで開く",
    rendering_equation: "数式を描画中…",
    rendering_diagram: "図を描画中…",

    no_folder_opened: "フォルダーが開かれていません",
    loading_folder: "フォルダーを読み込み中…",
    folder_empty: "このフォルダーは空です。",
    folder_no_markdown: "Markdown ファイルやサブフォルダーがありません。",

    find_label: "検索",
    find_searching: "検索中…",
    find_no_matches: "一致なし",
    find_prev: "前へ",
    find_next: "次へ",

    theme_github_dark: "GitHub ダーク",
    theme_github_light: "GitHub ライト",
    theme_system_dark: "システム · ダーク",
    theme_system_light: "システム · ライト",
    wrap_short: "折り返し",
    scroll_short: "スクロール",
    reset: "リセット",
    fonts_ellipsis: "フォント…",

    notice_not_regular_file: "通常のファイルではありません",
    notice_open_failed: "開けませんでした",
    notice_lossy_utf8_open: "非 UTF-8 文字を置換して開きました",
    notice_lossy_utf8_reload: "非 UTF-8 文字を置換して再読み込みしました",
    notice_copied_selection: "選択範囲をコピーしました",
    notice_copied_code: "コードブロックをコピーしました",
    notice_copied_source: "ソースをコピーしました",
    notice_math_enabled: "LaTeX 数式レンダリングを有効にしました",
    notice_math_raw: "LaTeX 数式をソース表示にしました",
    notice_mermaid_enabled: "Mermaid 図レンダリングを有効にしました",
    notice_mermaid_raw: "Mermaid 図をソース表示にしました",
    notice_show_all_files: "サイドバーにすべてのファイルを表示中",
    notice_show_md_only: "Markdown ファイルのみ表示中",
    notice_code_wrap_on: "コード行の折り返しを有効にしました",
    notice_code_wrap_off: "コード行の折り返しを無効にしました",
    notice_open_local_to_edit: "外部編集するにはローカルの Markdown ファイルを開いてください",
    notice_editor_auto: "外部エディターを自動に設定しました",
    notice_reset_all_shortcuts: "すべてのショートカットを既定値に戻しました",

    settings_title: "設定",
    settings_saved_auto: "自動保存",
    tab_appearance: "外観",
    tab_typography: "タイポグラフィ",
    tab_general: "一般",
    tab_shortcuts: "ショートカット",

    appearance_subtitle: "GitHub カラーテーマと読みやすい本文幅を選択します。",
    section_theme: "テーマ",
    color_theme_title: "カラーテーマ",
    color_theme_desc: "固定テーマを選ぶか、システムの外観に追従します。",
    theme_card_dark: "ダーク",
    theme_card_light: "ライト",
    theme_card_system: "システム",
    theme_card_auto_sub: "自動追従",
    section_layout: "レイアウト",
    reading_width_title: "本文カラム幅",
    reading_width_desc: "中央寄せ Markdown 本文と表の最大幅を設定します。",
    width_compact: "コンパクト",
    width_standard: "標準",
    width_wide: "ワイド",
    width_full: "フル",

    typography_subtitle: "文字サイズとインストール済みの本文・等幅フォントを設定します。",
    section_scale: "サイズ",
    section_font_families: "フォントファミリー",
    display_font_title: "本文フォント",
    display_font_desc: "段落・リスト・表・見出しに使用するフォント",
    mono_font_title: "コード等幅フォント",
    mono_font_desc: "コードブロックとインラインコードに使用するフォント",
    preview_heading: "見出しプレビュー",
    preview_live: "プレビュー",
    preview_body_prefix: "本文と",
    preview_body_suffix: "・日本語組版プレビュー",
    base_font_size_title: "基本フォントサイズ",
    base_font_size_desc: "本文・見出し・コードのサイズを比例して調整します。",
    quick_presets: "プリセット",
    change_ellipsis: "変更…",
    system_default: "システム既定",
    font_sample_prose: "The quick brown fox jumps over the lazy dog · 日本語組版プレビュー",
    back_with_arrow: "← 戻る",
    font_tab_display: "本文",
    font_tab_code: "コード",
    search_fonts_placeholder: "フォントを検索…",
    monospace_only: "等幅のみ",
    all_fonts: "すべて",

    general_subtitle: "言語、外部エディター、描画オプション、ファイルブラウザーを設定します。",
    section_language: "言語",
    interface_language_title: "表示言語",
    interface_language_desc: "システム言語に追従するか、UI の表示言語をすぐに切り替えます。",
    language_auto: "自動",
    section_external_editor: "外部エディター",
    section_file_browser: "ファイルブラウザー",
    show_all_files_title: "すべてのファイルを表示",
    show_all_files_desc: "ファイル一覧に Markdown 以外や隠しファイルも表示します。",
    markdown_only: "Markdown のみ",
    show_all: "すべて表示",
    section_rendering: "レンダリング",
    code_wrap_title: "コードブロックの折り返し",
    code_wrap_desc: "横スクロールバーの代わりに長いコード行を折り返します。",
    horizontal_scroll: "横スクロール",
    soft_wrap: "折り返し",
    latex_math_title: "LaTeX 数式",
    latex_math_desc: "インライン $...$ とブロック $$...$$ の数式を RaTeX で組版します。",
    mermaid_title: "Mermaid 図",
    mermaid_desc: "```mermaid ブロックを図としてレンダリングします。",
    rendered: "描画表示",
    raw_source: "ソース表示",
    image_loading: "画像を読み込み中…",
    section_network_updates: "ネットワークと更新",
    remote_images_title: "オンライン画像",
    remote_images_desc: "Markdown に埋め込まれた http://・https:// 画像を取得して表示します。",
    auto_check_updates_title: "自動的にアップデートを確認",
    auto_check_updates_desc: "起動時に GitHub Releases で新しいバージョンを自動確認します。",
    toggle_on: "オン",
    toggle_off: "オフ",
    menu_check_for_updates: "アップデートを確認…",
    check_now: "今すぐ確認",
    checking_updates: "確認中…",
    update_up_to_date: "最新バージョンです。",
    download_update: "ダウンロード",
    editor_auto: "自動",
    editor_system_text: "既定のテキストエディター",
    external_editor_title: "外部エディター",
    external_editor_desc: "編集ボタンやショートカットで起動するアプリを選択します。",
    editor_custom: "カスタム",
    custom_command: "カスタムコマンド",
    custom_command_apply_hint: "Enter または「適用」で保存",
    custom_command_placeholder: "例: code --reuse-window {file}",
    apply: "適用",
    test_btn: "テスト",
    custom_command_help:
        "{file} でファイルパスを指定します（省略時は末尾に自動追加）。空欄で自動モードになります。",

    shortcuts_subtitle: "クリックして再割り当て。Esc でキャンセル、Backspace で既定に戻します。",
    reset_all: "すべてリセット",
    col_action: "操作",
    col_shortcut: "ショートカット",
    press_shortcut: "キーを入力…",

    action_open_file: "Markdown ファイルを開く",
    action_edit_file: "外部エディターで編集",
    action_reload_file: "現在のファイルを再読み込み",
    action_find: "ドキュメント内を検索",
    action_toggle_sidebar: "サイドバーを切替",
    action_toggle_code_wrap: "コード折り返しを切替",
    action_toggle_theme: "ライト / ダークテーマを切替",
    action_open_settings: "設定を開く",
    action_zoom_in: "拡大",
    action_zoom_out: "縮小",
    action_reset_zoom: "ズームをリセット",
    action_scroll_to_top: "先頭へスクロール",
    action_scroll_to_bottom: "末尾へスクロール",
    action_quit: "mdview を終了",

    about_subtitle: "バージョン・ライセンス・プロジェクトリンク",
    about_tagline: "フォルダー閲覧・検索・ライブリロード対応の読み取り専用 Markdown ビューアー。",
    about_license: "ライセンス",
    about_built_with: "開発技術",
    about_repository: "リポジトリ",
    close: "閉じる",
    shortcuts_modal_subtitle: "mdview で有効なすべてのキーボードショートカット",
    shortcuts_group_file: "ファイルとアプリ",
    shortcuts_group_view: "表示とナビゲーション",
    shortcuts_group_selection: "選択とオーバーレイ",
    shortcut_page_down_up: "ページ下 / 上へ",
    shortcut_scroll_down_up: "下 / 上へスクロール",
    shortcut_find_next_prev: "検索の次 / 前の一致へ",
    shortcut_copy_selection: "選択テキストをコピー",
    shortcut_close_overlay: "メニュー・ダイアログ・選択を閉じる",
    shortcuts_footer_tip: "ドキュメント上で右クリックするとクイックメニューが開きます。",
};

const KO: Strings = Strings {
    menu_file: "파일",
    menu_view: "보기",
    menu_options: "옵션",
    menu_help: "도움말",

    open_file: "파일 열기…",
    open_folder: "폴더 열기…",
    edit_external: "외부 편집기에서 열기",
    reload: "새로 고침",
    quit: "종료",
    find_in_doc: "문서에서 찾기…",
    sidebar: "사이드바",
    wrap_code_lines: "코드 줄 바꿈",
    zoom_in: "확대",
    zoom_out: "축소",
    reset_zoom: "확대/축소 초기화",
    scroll_to_top: "맨 위로 스크롤",
    switch_to_light: "라이트 테마로 전환",
    switch_to_dark: "다크 테마로 전환",
    show_all_files_menu: "사이드바에 모든 파일 표시",
    settings_ellipsis: "설정…",
    welcome_guide: "환영 가이드",
    keyboard_shortcuts: "키보드 단축키",
    github_repository: "GitHub 저장소",
    report_an_issue: "문제 신고",
    about_mdview: "mdview 정보",
    copy: "복사",

    prompt_open_markdown: "Markdown 파일 열기",
    prompt_open_folder: "폴더 열기",
    document_fallback: "문서",
    untitled: "제목 없음",
    welcome_title: "환영합니다",
    showcase_subtitle: "쇼케이스",
    loading_ellipsis: "불러오는 중…",
    dismiss: "닫기",
    empty_markdown_doc: "빈 Markdown 문서",
    unsupported_file: "지원하지 않는 파일",
    unsupported_generic_msg: "지원되지 않는 파일 형식입니다 — mdview는 Markdown만 렌더링합니다.",
    open_with_default_app: "기본 앱으로 열기",
    rendering_equation: "수식 렌더링 중…",
    rendering_diagram: "다이어그램 렌더링 중…",

    no_folder_opened: "열린 폴더 없음",
    loading_folder: "폴더 불러오는 중…",
    folder_empty: "이 폴더는 비어 있습니다.",
    folder_no_markdown: "Markdown 파일이나 하위 폴더가 없습니다.",

    find_label: "찾기",
    find_searching: "검색 중…",
    find_no_matches: "일치 항목 없음",
    find_prev: "이전",
    find_next: "다음",

    theme_github_dark: "GitHub 다크",
    theme_github_light: "GitHub 라이트",
    theme_system_dark: "시스템 다크",
    theme_system_light: "시스템 라이트",
    wrap_short: "줄 바꿈",
    scroll_short: "스크롤",
    reset: "초기화",
    fonts_ellipsis: "글꼴…",

    notice_not_regular_file: "일반 파일이 아닙니다",
    notice_open_failed: "열기 실패",
    notice_lossy_utf8_open: "비 UTF-8 문자를 대체하여 열었습니다",
    notice_lossy_utf8_reload: "비 UTF-8 문자를 대체하여 다시 불러왔습니다",
    notice_copied_selection: "선택 영역을 복사함",
    notice_copied_code: "코드 블록을 클립보드에 복사함",
    notice_copied_source: "소스를 클립보드에 복사함",
    notice_math_enabled: "LaTeX 수식 렌더링 활성화됨",
    notice_math_raw: "LaTeX 수식을 원본 소스로 표시",
    notice_mermaid_enabled: "Mermaid 다이어그램 렌더링 활성화됨",
    notice_mermaid_raw: "Mermaid 다이어그램을 원본 소스로 표시",
    notice_show_all_files: "사이드바에 모든 파일 표시 중",
    notice_show_md_only: "Markdown 파일만 표시 중",
    notice_code_wrap_on: "코드 줄 바꿈 활성화됨",
    notice_code_wrap_off: "코드 줄 바꿈 비활성화됨",
    notice_open_local_to_edit: "외부 편집하려면 로컬 Markdown 파일을 여세요",
    notice_editor_auto: "외부 편집기를 자동으로 설정함",
    notice_reset_all_shortcuts: "모든 키보드 단축키를 기본값으로 초기화함",

    settings_title: "설정",
    settings_saved_auto: "자동 저장됨",
    tab_appearance: "외관",
    tab_typography: "타이포그래피",
    tab_general: "일반",
    tab_shortcuts: "단축키",

    appearance_subtitle: "GitHub 색상 테마와 편안한 읽기 열 너비를 선택합니다.",
    section_theme: "테마",
    color_theme_title: "색상 테마",
    color_theme_desc: "고정 테마를 선택하거나 시스템 외관을 따릅니다.",
    theme_card_dark: "다크",
    theme_card_light: "라이트",
    theme_card_system: "시스템",
    theme_card_auto_sub: "자동",
    section_layout: "레이아웃",
    reading_width_title: "읽기 열 너비",
    reading_width_desc: "가운데 정렬된 Markdown 본문과 표의 최대 너비입니다.",
    width_compact: "좁게",
    width_standard: "표준",
    width_wide: "넓게",
    width_full: "전체",

    typography_subtitle: "글꼴 크기를 조절하고 본문 및 고정폭 글꼴을 선택합니다.",
    section_scale: "크기",
    section_font_families: "글꼴 모음",
    display_font_title: "본문 글꼴",
    display_font_desc: "본문 단락, 목록, 표 및 제목",
    mono_font_title: "코드 고정폭 글꼴",
    mono_font_desc: "코드 블록 및 인라인 코드",
    preview_heading: "제목 미리보기",
    preview_live: "실시간",
    preview_body_prefix: "본문 텍스트와",
    preview_body_suffix: "및 한글 타이포그래피",
    base_font_size_title: "기본 글꼴 크기",
    base_font_size_desc: "본문, 제목 및 코드 크기를 비례하여 조절합니다.",
    quick_presets: "빠른 프리셋",
    change_ellipsis: "변경…",
    system_default: "시스템 기본값",
    font_sample_prose: "The quick brown fox jumps over the lazy dog · 한글 타이포그래피 미리보기",
    back_with_arrow: "← 뒤로",
    font_tab_display: "본문",
    font_tab_code: "코드",
    search_fonts_placeholder: "설치된 글꼴 검색…",
    monospace_only: "고정폭만",
    all_fonts: "모든 글꼴",

    general_subtitle: "인터페이스 언어, 외부 편집기, 렌더링 옵션 및 파일 브라우저를 설정합니다.",
    section_language: "언어",
    interface_language_title: "인터페이스 언어",
    interface_language_desc: "시스템 언어를 따르거나 UI 언어를 즉시 고정합니다.",
    language_auto: "자동",
    section_external_editor: "외부 편집기",
    section_file_browser: "파일 브라우저",
    show_all_files_title: "모든 파일 표시",
    show_all_files_desc: "파일 사이드바에 비 Markdown 및 숨김 파일도 표시합니다.",
    markdown_only: "Markdown만",
    show_all: "모두 표시",
    section_rendering: "렌더링",
    code_wrap_title: "코드 블록 줄 바꿈",
    code_wrap_desc: "가로 스크롤바 대신 긴 코드 줄을 자동으로 줄 바꿈합니다.",
    horizontal_scroll: "가로 스크롤",
    soft_wrap: "자동 줄 바꿈",
    latex_math_title: "LaTeX 수식",
    latex_math_desc: "RaTeX로 인라인 $...$ 및 블록 $$...$$ 수식을 조판합니다.",
    mermaid_title: "Mermaid 다이어그램",
    mermaid_desc: "```mermaid 코드 블록을 다이어그램으로 렌더링합니다.",
    rendered: "렌더링 보기",
    raw_source: "원본 소스",
    image_loading: "이미지 불러오는 중…",
    section_network_updates: "네트워크 및 업데이트",
    remote_images_title: "온라인 이미지",
    remote_images_desc: "Markdown에 포함된 http:// 및 https:// 온라인 이미지를 불러와 표시합니다.",
    auto_check_updates_title: "자동으로 업데이트 확인",
    auto_check_updates_desc: "시작 시 GitHub Releases에서 새 버전을 자동으로 확인합니다.",
    toggle_on: "켜기",
    toggle_off: "끄기",
    menu_check_for_updates: "업데이트 확인…",
    check_now: "지금 확인",
    checking_updates: "확인 중…",
    update_up_to_date: "최신 버전입니다.",
    download_update: "다운로드",
    editor_auto: "자동",
    editor_system_text: "시스템 기본 텍스트 편집기",
    external_editor_title: "외부 편집기",
    external_editor_desc: "제목 표시줄 편집 버튼이나 단축키로 실행할 앱입니다.",
    editor_custom: "사용자 지정",
    custom_command: "사용자 지정 명령",
    custom_command_apply_hint: "Enter를 누르거나 적용을 클릭해 저장",
    custom_command_placeholder: "예: code --reuse-window {file}",
    apply: "적용",
    test_btn: "테스트",
    custom_command_help:
        "{file}로 문서 경로 위치를 지정하거나 생략 시 끝에 자동 추가합니다. 비워 두면 자동 모드가 됩니다.",

    shortcuts_subtitle: "단축키를 클릭해 변경하세요. Esc 취소, Backspace 기본값 복원.",
    reset_all: "모두 초기화",
    col_action: "동작",
    col_shortcut: "단축키",
    press_shortcut: "단축키 입력…",

    action_open_file: "Markdown 파일 열기",
    action_edit_file: "외부 편집기에서 열기",
    action_reload_file: "현재 파일 새로 고침",
    action_find: "문서에서 찾기",
    action_toggle_sidebar: "사이드바 전환",
    action_toggle_code_wrap: "코드 줄 바꿈 전환",
    action_toggle_theme: "라이트 / 다크 테마 전환",
    action_open_settings: "설정 열기",
    action_zoom_in: "확대",
    action_zoom_out: "축소",
    action_reset_zoom: "확대/축소 초기화",
    action_scroll_to_top: "맨 위로 스크롤",
    action_scroll_to_bottom: "맨 아래로 스크롤",
    action_quit: "mdview 종료",

    about_subtitle: "버전, 라이선스 및 프로젝트 링크",
    about_tagline: "폴더 탐색, 찾기 및 실시간 새로고침을 지원하는 읽기 전용 Markdown 뷰어.",
    about_license: "라이선스",
    about_built_with: "개발 기술",
    about_repository: "저장소",
    close: "닫기",
    shortcuts_modal_subtitle: "mdview에서 활성화된 모든 키보드 단축키",
    shortcuts_group_file: "파일 및 앱",
    shortcuts_group_view: "보기 및 탐색",
    shortcuts_group_selection: "선택 및 오버레이",
    shortcut_page_down_up: "페이지 아래 / 위로",
    shortcut_scroll_down_up: "아래 / 위로 스크롤",
    shortcut_find_next_prev: "찾기 다음 / 이전 일치 항목",
    shortcut_copy_selection: "선택한 텍스트 복사",
    shortcut_close_overlay: "메뉴, 대화 상자 또는 선택 닫기",
    shortcuts_footer_tip: "문서에서 마우스 오른쪽 버튼을 클릭하면 빠른 작업 메뉴가 열립니다.",
};

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_locale_tags_covers_posix_and_bcp47_variants() {
        assert_eq!(Locale::parse_tag("en"), Some(Locale::En));
        assert_eq!(Locale::parse_tag("en_US.UTF-8"), Some(Locale::En));
        assert_eq!(Locale::parse_tag("C"), Some(Locale::En));
        assert_eq!(Locale::parse_tag("POSIX"), Some(Locale::En));

        assert_eq!(Locale::parse_tag("zh"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse_tag("zh-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse_tag("zh_CN.UTF-8"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse_tag("zh-Hans-CN"), Some(Locale::ZhCn));
        assert_eq!(Locale::parse_tag("zh_SG"), Some(Locale::ZhCn));

        assert_eq!(Locale::parse_tag("zh-TW"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse_tag("zh_TW.UTF-8"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse_tag("zh-HK"), Some(Locale::ZhTw));
        assert_eq!(Locale::parse_tag("zh-Hant-TW"), Some(Locale::ZhTw));

        assert_eq!(Locale::parse_tag("ja"), Some(Locale::Ja));
        assert_eq!(Locale::parse_tag("ja_JP.UTF-8"), Some(Locale::Ja));
        assert_eq!(Locale::parse_tag("ja-JP"), Some(Locale::Ja));

        assert_eq!(Locale::parse_tag("ko"), Some(Locale::Ko));
        assert_eq!(Locale::parse_tag("ko_KR.UTF-8"), Some(Locale::Ko));
        assert_eq!(Locale::parse_tag("ko-KR"), Some(Locale::Ko));

        assert_eq!(Locale::parse_tag(""), None);
        assert_eq!(Locale::parse_tag("fr_FR.UTF-8"), None);
    }

    #[test]
    fn language_preference_roundtrip_and_resolution() {
        for pref in LanguagePreference::ALL {
            assert_eq!(LanguagePreference::parse(pref.as_str()), Some(pref));
        }
        assert_eq!(
            LanguagePreference::parse("system"),
            Some(LanguagePreference::Auto)
        );
        assert_eq!(
            LanguagePreference::Auto.resolve_with(Locale::Ja),
            Locale::Ja
        );
        assert_eq!(
            LanguagePreference::Fixed(Locale::ZhCn).resolve_with(Locale::En),
            Locale::ZhCn
        );
    }

    #[test]
    fn all_locales_provide_non_empty_core_strings_and_action_labels() {
        for locale in Locale::ALL {
            let t = locale.strings();
            assert!(!t.menu_file.is_empty());
            assert!(!t.settings_title.is_empty());
            assert!(!t.about_mdview.is_empty());
            assert!(!t.close.is_empty());
            for &action in KeyAction::ALL {
                assert!(!locale.action_label(action).is_empty());
            }
            assert!(!locale.fmt_doc_stats("1.2 KB", 10, 20, 3).is_empty());
        }
    }
}
