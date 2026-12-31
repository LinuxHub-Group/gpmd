//! External text editor detection and non-blocking file launching.
//!
//! Editor detection is strictly lazy (`OnceLock`): it is NEVER run during `MdViewApp::new`
//! startup, only on first access from Settings → General or when launching in Auto mode.
//!
//! Auto mode deliberately avoids plain `xdg-open <file>` / `open <file>` / `ShellExecute` on `.md`
//! files because `mdview` itself may be registered as the default `.md` handler (which would
//! trigger an infinite self-launch loop).

use std::env;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::OnceLock;

/// An installed external editor discovered lazily on PATH or standard OS locations.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DetectedEditor {
    /// Human-friendly display name (e.g. `"VS Code"`, `"Zed"`).
    pub name: &'static str,
    /// Command string stored in `AppConfig::editor_command` if selected.
    pub command: String,
    /// Short binary / identifier label shown as a hint.
    pub binary: &'static str,
}

/// Resolved command and arguments ready to spawn non-blockingly.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LaunchPlan {
    pub program: String,
    pub args: Vec<String>,
    pub display_name: String,
}

static DETECTED_EDITORS: OnceLock<Vec<DetectedEditor>> = OnceLock::new();

/// Returns lazily-detected installed external editors, cached once per process.
pub fn detected_editors() -> &'static [DetectedEditor] {
    DETECTED_EDITORS
        .get_or_init(detect_installed_editors)
        .as_slice()
}

/// Splits a custom command template respecting single quotes, double quotes, and escapes.
///
/// Backslashes inside double quotes only escape `"` and `\` so Windows paths such as
/// `"C:\Program Files\VS Code\Code.exe"` are preserved intact across all platforms.
pub fn split_command_args(input: &str) -> Result<Vec<String>, String> {
    let mut args = Vec::new();
    let mut current = String::new();
    let mut in_token = false;
    let mut quote: Option<char> = None;
    let mut chars = input.chars().peekable();

    while let Some(ch) = chars.next() {
        match quote {
            Some('\'') => {
                if ch == '\'' {
                    quote = None;
                } else {
                    current.push(ch);
                }
            }
            Some('"') => {
                if ch == '"' {
                    quote = None;
                } else if ch == '\\' {
                    if let Some(&next) = chars.peek() {
                        if next == '"' || next == '\\' {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push(ch);
                        }
                    } else {
                        current.push(ch);
                    }
                } else {
                    current.push(ch);
                }
            }
            Some(_) => unreachable!(),
            None => match ch {
                c if c.is_whitespace() => {
                    if in_token {
                        args.push(std::mem::take(&mut current));
                        in_token = false;
                    }
                }
                '\'' | '"' => {
                    quote = Some(ch);
                    in_token = true;
                }
                '\\' => {
                    in_token = true;
                    if let Some(&next) = chars.peek() {
                        if next.is_whitespace() || next == '"' || next == '\'' || next == '\\' {
                            current.push(chars.next().unwrap());
                        } else {
                            current.push(ch);
                        }
                    } else {
                        current.push(ch);
                    }
                }
                _ => {
                    in_token = true;
                    current.push(ch);
                }
            },
        }
    }

    if quote.is_some() {
        return Err("Unclosed quote in editor command".to_string());
    }

    if in_token {
        args.push(current);
    }

    Ok(args)
}

/// Builds a [`LaunchPlan`] from a user-configured custom command template.
///
/// Replaces `{file}` wherever it appears; if `{file}` is absent, appends `file_path` as the
/// final argument.
pub fn build_custom_launch_plan(
    command_template: &str,
    file_path: &Path,
) -> Result<LaunchPlan, String> {
    let tokens = split_command_args(command_template)?;
    let Some((program, raw_args)) = tokens.split_first() else {
        return Err("Editor command is empty".to_string());
    };
    if program.trim().is_empty() {
        return Err("Editor command executable cannot be empty".to_string());
    }

    let file_str = file_path.to_string_lossy();
    let mut replaced_any = false;
    let mut args = Vec::with_capacity(raw_args.len() + 1);
    for arg in raw_args {
        if arg.contains("{file}") {
            args.push(arg.replace("{file}", &file_str));
            replaced_any = true;
        } else {
            args.push(arg.clone());
        }
    }
    if !replaced_any {
        args.push(file_str.into_owned());
    }

    let display_name = pretty_editor_name(program);
    Ok(LaunchPlan {
        program: program.clone(),
        args,
        display_name,
    })
}

/// Validates a custom command template and checks whether its executable can be resolved.
pub fn validate_editor_command(command_template: &str) -> Result<String, String> {
    let trimmed = command_template.trim();
    if trimmed.is_empty() {
        if let Some(first) = detected_editors().first() {
            return Ok(format!("Auto mode ready ({})", first.name));
        }
        #[cfg(target_os = "macos")]
        return Ok("Auto mode ready (macOS TextEdit / system text editor)".to_string());
        #[cfg(target_os = "windows")]
        return Ok("Auto mode ready (Notepad)".to_string());
        #[cfg(not(any(target_os = "macos", target_os = "windows")))]
        return Err("Auto mode found no installed GUI editor; enter a custom command".to_string());
    }

    let plan = build_custom_launch_plan(trimmed, Path::new("example.md"))?;
    if let Some(resolved) = resolve_executable(&plan.program) {
        Ok(format!(
            "Found {} ({})",
            plan.display_name,
            resolved.display()
        ))
    } else {
        Err(format!("Executable not found: \"{}\"", plan.program))
    }
}

/// Builds a [`LaunchPlan`] for Auto mode (empty `editor_command`), strictly avoiding plain
/// `xdg-open <file>` / `open <file>` / `ShellExecute` to prevent `mdview` self-launch loops.
pub fn build_auto_launch_plan(file_path: &Path) -> Result<LaunchPlan, String> {
    let visual = env::var("VISUAL").ok();
    let editor = env::var("EDITOR").ok();
    build_auto_launch_plan_with(
        file_path,
        visual.as_deref(),
        editor.as_deref(),
        detected_editors(),
        cfg!(target_os = "macos"),
        cfg!(target_os = "windows"),
        |bin| resolve_executable(bin).is_some(),
    )
}

/// Pure, testable core of [`build_auto_launch_plan`].
pub fn build_auto_launch_plan_with<F>(
    file_path: &Path,
    visual_env: Option<&str>,
    editor_env: Option<&str>,
    detected: &[DetectedEditor],
    is_macos: bool,
    is_windows: bool,
    mut binary_exists: F,
) -> Result<LaunchPlan, String>
where
    F: FnMut(&str) -> bool,
{
    // 1. Honor `$VISUAL`, then `$EDITOR`, when set to a safe known GUI editor (never `mdview`,
    //    `xdg-open`, `open`, or bare terminal-only editors without a TTY).
    for candidate in [visual_env, editor_env].into_iter().flatten() {
        let trimmed = candidate.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Ok(plan) = build_custom_launch_plan(trimmed, file_path) {
            if is_safe_gui_env_editor(&plan.program) && binary_exists(&plan.program) {
                return Ok(plan);
            }
        }
    }

    // 2. macOS: `open -t <file>` opens in the default plain-text editor (never the `.md` handler).
    if is_macos {
        return Ok(LaunchPlan {
            program: "open".to_string(),
            args: vec!["-t".to_string(), file_path.to_string_lossy().into_owned()],
            display_name: "System Text Editor".to_string(),
        });
    }

    // 3. First lazily-detected GUI editor.
    if let Some(first) = detected.first() {
        let mut plan = build_custom_launch_plan(&first.command, file_path)?;
        plan.display_name = first.name.to_string();
        return Ok(plan);
    }

    // 4. Windows fallback to `notepad.exe`.
    if is_windows {
        return Ok(LaunchPlan {
            program: "notepad.exe".to_string(),
            args: vec![file_path.to_string_lossy().into_owned()],
            display_name: "Notepad".to_string(),
        });
    }

    // 5. Linux / other Unix with no detected GUI editor: friendly actionable error.
    Err("No external text editor found. Configure one in Settings → General.".to_string())
}

/// Windows process creation flag that suppresses allocating a visible console window for
/// console-subsystem CLI wrappers (such as `zed.exe`, `code.cmd`, `cursor.cmd`) that hand off
/// to a GUI editor window.
#[cfg(target_os = "windows")]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// Returns `true` when launching `program` on Windows should pass `CREATE_NO_WINDOW` so CLI
/// shims (e.g., Zed's `zed.exe` or VS Code's `code.cmd`) never flash a black terminal window.
///
/// Known terminal-only editors (`vim`, `nvim`, `nano`, `hx`, etc.) return `false` so users who
/// explicitly configure a TUI editor still get a console window.
pub fn should_hide_windows_console(program: &str) -> bool {
    let base = executable_stem_lower(program);
    !matches!(
        base.as_str(),
        "vim" | "nvim" | "vi" | "nano" | "hx" | "helix" | "micro" | "kak" | "joe" | "pico"
    )
}

/// Launches `file_path` non-blockingly in the configured (or Auto) external editor.
///
/// Returns `Ok(editor_display_name)` on successful spawn.
pub fn open_in_external_editor(editor_command: &str, file_path: &Path) -> Result<String, String> {
    let trimmed = editor_command.trim();
    let plan = if trimmed.is_empty() {
        build_auto_launch_plan(file_path)?
    } else {
        build_custom_launch_plan(trimmed, file_path)?
    };

    let mut cmd = Command::new(&plan.program);
    cmd.args(&plan.args)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    #[cfg(target_os = "windows")]
    if should_hide_windows_console(&plan.program) {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }

    cmd.spawn()
        .map_err(|err| format!("Failed to launch \"{}\": {}", plan.program, err))?;

    Ok(plan.display_name)
}

/// Launches a non-Markdown file non-blockingly using the OS default application.
///
/// Only call this for unsupported (non-Markdown) files so `mdview` can never self-launch
/// into an infinite loop when registered as the default `.md` handler.
pub fn open_with_system_app(file_path: &Path) -> Result<(), String> {
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(file_path);
        c
    };

    #[cfg(target_os = "windows")]
    let mut cmd = {
        use std::os::windows::process::CommandExt;
        let mut c = Command::new("rundll32.exe");
        c.arg("shell32.dll,ShellExec_RunDLL")
            .arg(file_path)
            .creation_flags(CREATE_NO_WINDOW);
        c
    };

    #[cfg(not(any(target_os = "macos", target_os = "windows")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        c.arg(file_path);
        c
    };

    cmd.stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null());

    cmd.spawn()
        .map(|_| ())
        .map_err(|err| format!("Failed to open with default app: {err}"))
}

/// Returns `true` if `program` is a known GUI editor safe to launch from `$VISUAL`/`$EDITOR`
/// without a terminal and without risking a self-launch loop via `mdview` or `xdg-open`.
pub fn is_safe_gui_env_editor(program: &str) -> bool {
    let base = executable_stem_lower(program);
    matches!(
        base.as_str(),
        "code"
            | "code-insiders"
            | "codium"
            | "vscodium"
            | "cursor"
            | "zed"
            | "zeditor"
            | "subl"
            | "sublime_text"
            | "typora"
            | "kate"
            | "kwrite"
            | "gnome-text-editor"
            | "gedit"
            | "mousepad"
            | "leafpad"
            | "xed"
            | "pluma"
            | "geany"
            | "notepad"
            | "notepad++"
            | "gvim"
            | "neovide"
            | "emacs"
            | "atom"
            | "pulsar"
            | "bbedit"
            | "mate"
            | "fleet"
            | "windsurf"
            | "marktext"
            | "obsidian"
            | "ghostwriter"
            | "apostrophe"
            | "retext"
    )
}

fn executable_stem_lower(program: &str) -> String {
    let name = Path::new(program)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(program);
    let lower = name.to_ascii_lowercase();
    for suffix in [".exe", ".cmd", ".bat", ".sh"] {
        if let Some(stripped) = lower.strip_suffix(suffix) {
            return stripped.to_string();
        }
    }
    lower
}

fn pretty_editor_name(program: &str) -> String {
    match executable_stem_lower(program).as_str() {
        "code" => "VS Code".to_string(),
        "code-insiders" => "VS Code Insiders".to_string(),
        "codium" | "vscodium" => "VSCodium".to_string(),
        "cursor" => "Cursor".to_string(),
        "zed" | "zeditor" => "Zed".to_string(),
        "subl" | "sublime_text" => "Sublime Text".to_string(),
        "typora" => "Typora".to_string(),
        "kate" => "Kate".to_string(),
        "gnome-text-editor" => "GNOME Text Editor".to_string(),
        "gedit" => "Gedit".to_string(),
        "mousepad" => "Mousepad".to_string(),
        "xed" => "Xed".to_string(),
        "leafpad" => "Leafpad".to_string(),
        "notepad" => "Notepad".to_string(),
        "notepad++" => "Notepad++".to_string(),
        _ => Path::new(program)
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or(program)
            .to_string(),
    }
}

fn detect_installed_editors() -> Vec<DetectedEditor> {
    struct Spec {
        name: &'static str,
        bins: &'static [&'static str],
        extra_paths: &'static [&'static str],
    }

    const SPECS: &[Spec] = &[
        Spec {
            name: "VS Code",
            bins: &["code"],
            extra_paths: &["/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code"],
        },
        Spec {
            name: "Cursor",
            bins: &["cursor"],
            extra_paths: &["/Applications/Cursor.app/Contents/Resources/app/bin/cursor"],
        },
        Spec {
            name: "Zed",
            bins: &["zed", "zeditor"],
            extra_paths: &["/Applications/Zed.app/Contents/MacOS/cli"],
        },
        Spec {
            name: "Sublime Text",
            bins: &["subl"],
            extra_paths: &["/Applications/Sublime Text.app/Contents/SharedSupport/bin/subl"],
        },
        Spec {
            name: "Typora",
            bins: &["typora"],
            extra_paths: &["/Applications/Typora.app/Contents/MacOS/Typora"],
        },
        Spec {
            name: "Kate",
            bins: &["kate"],
            extra_paths: &[],
        },
        Spec {
            name: "GNOME Text Editor",
            bins: &["gnome-text-editor"],
            extra_paths: &[],
        },
        Spec {
            name: "Gedit",
            bins: &["gedit"],
            extra_paths: &[],
        },
        Spec {
            name: "Mousepad",
            bins: &["mousepad"],
            extra_paths: &[],
        },
        Spec {
            name: "Xed",
            bins: &["xed"],
            extra_paths: &[],
        },
        Spec {
            name: "Leafpad",
            bins: &["leafpad"],
            extra_paths: &[],
        },
    ];

    let path_dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|raw| env::split_paths(&raw).collect())
        .unwrap_or_default();

    let mut found = Vec::new();
    for spec in SPECS {
        let mut matched: Option<(String, &'static str)> = None;
        for &bin in spec.bins {
            if find_in_path_dirs(bin, &path_dirs).is_some() {
                matched = Some((bin.to_string(), bin));
                break;
            }
        }
        if matched.is_none() {
            for &extra in spec.extra_paths {
                let p = Path::new(extra);
                if is_executable_file(p) {
                    let cmd = if extra.contains(' ') {
                        format!("\"{extra}\"")
                    } else {
                        extra.to_string()
                    };
                    matched = Some((cmd, spec.bins[0]));
                    break;
                }
            }
        }
        #[cfg(target_os = "windows")]
        if matched.is_none() && spec.bins[0] == "code" {
            if let Ok(local) = env::var("LOCALAPPDATA") {
                let p = PathBuf::from(local).join(r"Programs\Microsoft VS Code\bin\code.cmd");
                if is_executable_file(&p) {
                    matched = Some((format!("\"{}\"", p.display()), "code"));
                }
            }
        }

        if let Some((command, binary)) = matched {
            found.push(DetectedEditor {
                name: spec.name,
                command,
                binary,
            });
        }
    }

    #[cfg(target_os = "macos")]
    {
        if Path::new("/System/Applications/TextEdit.app").exists()
            || Path::new("/Applications/TextEdit.app").exists()
        {
            found.push(DetectedEditor {
                name: "TextEdit",
                command: "open -a TextEdit".to_string(),
                binary: "TextEdit",
            });
        }
    }

    #[cfg(target_os = "windows")]
    {
        if find_in_path_dirs("notepad.exe", &path_dirs).is_some()
            || Path::new(r"C:\Windows\System32\notepad.exe").is_file()
        {
            found.push(DetectedEditor {
                name: "Notepad",
                command: "notepad.exe".to_string(),
                binary: "notepad.exe",
            });
        }
    }

    found
}

fn resolve_executable(program: &str) -> Option<PathBuf> {
    let p = Path::new(program);
    if p.components().count() > 1 || p.is_absolute() {
        return is_executable_file(p).then(|| p.to_path_buf());
    }
    let path_dirs: Vec<PathBuf> = env::var_os("PATH")
        .map(|raw| env::split_paths(&raw).collect())
        .unwrap_or_default();
    find_in_path_dirs(program, &path_dirs)
}

fn find_in_path_dirs(bin: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    for dir in dirs {
        let candidate = dir.join(bin);
        if is_executable_file(&candidate) {
            return Some(candidate);
        }
        #[cfg(target_os = "windows")]
        {
            let lower = bin.to_ascii_lowercase();
            if !lower.ends_with(".exe") && !lower.ends_with(".cmd") && !lower.ends_with(".bat") {
                for ext in [".exe", ".cmd", ".bat"] {
                    let with_ext = dir.join(format!("{bin}{ext}"));
                    if is_executable_file(&with_ext) {
                        return Some(with_ext);
                    }
                }
            }
        }
    }
    None
}

fn is_executable_file(path: &Path) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    if !meta.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        meta.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn split_command_args_handles_quotes_spaces_and_windows_paths() {
        assert_eq!(
            split_command_args("code --reuse-window {file}").unwrap(),
            vec!["code", "--reuse-window", "{file}"]
        );
        assert_eq!(
            split_command_args(r#""/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code" -n '{file}'"#)
                .unwrap(),
            vec![
                "/Applications/Visual Studio Code.app/Contents/Resources/app/bin/code",
                "-n",
                "{file}"
            ]
        );
        assert_eq!(
            split_command_args(r#""C:\Program Files\Sublime Text\subl.exe" --new-window"#)
                .unwrap(),
            vec![r"C:\Program Files\Sublime Text\subl.exe", "--new-window"]
        );
        assert!(split_command_args(r#"code "unclosed"#).is_err());
    }

    #[test]
    fn custom_launch_plan_substitutes_placeholder_or_appends_file() {
        let file = Path::new("/tmp/my notes/README.md");

        let with_placeholder =
            build_custom_launch_plan("code --goto {file}:1", file).expect("valid plan");
        assert_eq!(with_placeholder.program, "code");
        assert_eq!(
            with_placeholder.args,
            vec!["--goto", "/tmp/my notes/README.md:1"]
        );
        assert_eq!(with_placeholder.display_name, "VS Code");

        let appended = build_custom_launch_plan("zed -n", file).expect("valid plan");
        assert_eq!(appended.program, "zed");
        assert_eq!(appended.args, vec!["-n", "/tmp/my notes/README.md"]);
        assert_eq!(appended.display_name, "Zed");

        assert!(build_custom_launch_plan("   ", file).is_err());
    }

    #[test]
    fn auto_launch_plan_never_self_launches_and_follows_os_fallbacks() {
        let file = Path::new("/docs/guide.md");
        let detected = vec![DetectedEditor {
            name: "Kate",
            command: "kate".to_string(),
            binary: "kate",
        }];

        // Rejects `mdview`, `xdg-open`, and terminal-only `vim` in `$VISUAL`/`$EDITOR`.
        assert!(!is_safe_gui_env_editor("mdview"));
        assert!(!is_safe_gui_env_editor("xdg-open"));
        assert!(!is_safe_gui_env_editor("open"));
        assert!(!is_safe_gui_env_editor("vim"));
        assert!(!is_safe_gui_env_editor("nano"));
        assert!(is_safe_gui_env_editor("code"));
        assert!(is_safe_gui_env_editor("/usr/bin/zed"));

        // Linux with unsafe $VISUAL/$EDITOR falls back to detected GUI editor.
        let linux_plan = build_auto_launch_plan_with(
            file,
            Some("mdview"),
            Some("vim"),
            &detected,
            false,
            false,
            |_| true,
        )
        .expect("should pick detected Kate");
        assert_eq!(linux_plan.program, "kate");
        assert_eq!(linux_plan.args, vec!["/docs/guide.md"]);

        // Linux with valid GUI $VISUAL picks it.
        let visual_plan = build_auto_launch_plan_with(
            file,
            Some("code --reuse-window"),
            None,
            &detected,
            false,
            false,
            |bin| bin == "code",
        )
        .expect("should pick $VISUAL code");
        assert_eq!(visual_plan.program, "code");
        assert_eq!(visual_plan.args, vec!["--reuse-window", "/docs/guide.md"]);

        // macOS uses `open -t <file>`, never plain `open <file>`.
        let mac_plan =
            build_auto_launch_plan_with(file, None, None, &[], true, false, |_| false)
                .expect("macOS should use open -t");
        assert_eq!(mac_plan.program, "open");
        assert_eq!(mac_plan.args, vec!["-t", "/docs/guide.md"]);

        // Windows falls back to notepad.exe when nothing else is detected.
        let win_plan =
            build_auto_launch_plan_with(file, None, None, &[], false, true, |_| false)
                .expect("Windows should fall back to notepad.exe");
        assert_eq!(win_plan.program, "notepad.exe");
        assert_eq!(win_plan.args, vec!["/docs/guide.md"]);

        // Linux with no editors returns a friendly actionable error.
        let err = build_auto_launch_plan_with(file, None, None, &[], false, false, |_| false)
            .expect_err("Linux with no editors should return helpful error");
        assert!(err.contains("Settings"));

        // Windows console hiding suppresses terminal flash for GUI CLI shims (Zed, VS Code)
        // while keeping console windows for explicit terminal editors.
        assert!(should_hide_windows_console("zed"));
        assert!(should_hide_windows_console(
            r"C:\Users\me\AppData\Local\Programs\Zed\bin\zed.exe"
        ));
        assert!(should_hide_windows_console("code.cmd"));
        assert!(should_hide_windows_console("notepad.exe"));
        assert!(!should_hide_windows_console("vim"));
        assert!(!should_hide_windows_console("nvim.exe"));
        assert!(!should_hide_windows_console("nano"));
    }
}
