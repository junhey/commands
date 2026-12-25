//! 安装后启用：把 cmds 放进 PATH，挂提示符集成，并写好当前 shell 的启动文件。
//!
//! 参考 rustup / atuin / starship：装完立刻能用，不必再手抄一段「接下来」说明。
//! 幂等——重复跑只会跳过已写入的标记块；旧版只写了 PATH 的块会就地升级。

use std::fs::{self, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const MARKER_BEGIN: &str = "# >>> cmds initialize >>>";
const MARKER_END: &str = "# <<< cmds initialize <<<";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellKind {
    Bash,
    Zsh,
    Fish,
    PowerShell,
}

impl ShellKind {
    pub fn detect() -> Self {
        // Windows 上也先看 SHELL（Git Bash / MSYS），没有再默认 PowerShell。
        let shell = std::env::var("SHELL")
            .or_else(|_| std::env::var("CMDS_SHELL"))
            .unwrap_or_default();
        let name = Path::new(&shell)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("")
            .to_ascii_lowercase();
        let name = name.strip_suffix(".exe").unwrap_or(&name);
        match name {
            "zsh" => Self::Zsh,
            "bash" | "sh" => Self::Bash,
            "fish" => Self::Fish,
            "pwsh" | "powershell" => Self::PowerShell,
            _ if cfg!(windows) => Self::PowerShell,
            _ if cfg!(target_os = "macos") => Self::Zsh,
            _ => Self::Bash,
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Bash => "bash",
            Self::Zsh => "zsh",
            Self::Fish => "fish",
            Self::PowerShell => "powershell",
        }
    }
}

#[derive(Debug, Clone)]
pub struct SetupOptions {
    pub bin_dir: PathBuf,
    pub modify_path: bool,
    pub modify_rc: bool,
    pub create_commands_alias: bool,
    /// 默认 true：把 `cmds init <shell>` 挂进启动文件，现有 shell 直接拿到提示符。
    pub install_prompt: bool,
}

#[derive(Debug, Default)]
pub struct SetupReport {
    pub env_file: Option<PathBuf>,
    pub rc_file: Option<PathBuf>,
    pub rc_updated: bool,
    pub prompt_enabled: bool,
    pub alias_created: bool,
    pub messages: Vec<String>,
}

/// `~/.cmds`：放 env 脚本，和配置目录分开，避免跟 config.toml 搅在一起。
pub fn cmds_home() -> PathBuf {
    crate::util::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cmds")
}

/// 写出可 `source` 的 env 脚本，并把 PATH + 提示符集成挂进当前 shell 的 rc。
pub fn run(options: &SetupOptions) -> io::Result<SetupReport> {
    let mut report = SetupReport::default();
    let bin_dir = options
        .bin_dir
        .canonicalize()
        .unwrap_or_else(|_| options.bin_dir.clone());
    let bin_display = bin_dir.to_string_lossy().replace('\\', "/");
    let cmds_bin = cmds_binary_path(&bin_dir);

    if options.create_commands_alias {
        match ensure_commands_alias(&bin_dir) {
            Ok(true) => {
                report.alias_created = true;
                report.messages.push(
                    t!(
                        "linked `commands` → `cmds` in the install directory",
                        "已在安装目录创建 `commands` → `cmds` 别名"
                    )
                    .to_string(),
                );
            }
            Ok(false) => {}
            Err(error) => {
                report.messages.push(tf!(
                    "could not create the `commands` alias: {error}",
                    "创建 `commands` 别名失败：{error}"
                ));
            }
        }
    }

    let home = cmds_home();
    let env_path = home.join("env");

    if options.modify_path {
        fs::create_dir_all(&home)?;
        write_env_file(&env_path, &bin_display)?;
        report.env_file = Some(env_path.clone());
        report.messages.push(tf!(
            "wrote PATH helper: {}",
            "已写入 PATH 助手：{}",
            env_path.display()
        ));
    }

    if options.modify_rc {
        // rc 钩子会 source env；若只改 rc 不写 env，仍确保有一份可用的 env。
        if !env_path.exists() {
            fs::create_dir_all(&home)?;
            write_env_file(&env_path, &bin_display)?;
            report.env_file = Some(env_path.clone());
        } else if report.env_file.is_none() {
            report.env_file = Some(env_path.clone());
        }
        let shell = ShellKind::detect();
        match ensure_rc_hook(
            shell,
            &bin_display,
            &env_path,
            &cmds_bin,
            options.install_prompt,
        )? {
            Some((rc, outcome)) => {
                report.rc_file = Some(rc.clone());
                report.rc_updated = outcome.wrote;
                report.prompt_enabled = outcome.prompt;
                match outcome.kind {
                    HookKind::Created if outcome.prompt => report.messages.push(tf!(
                        "enabled PATH + prompt in {} ({})",
                        "已启用 PATH + 提示符到 {}（{}）",
                        rc.display(),
                        shell.name()
                    )),
                    HookKind::Created => report.messages.push(tf!(
                        "enabled PATH in {} ({})",
                        "已启用 PATH 到 {}（{}）",
                        rc.display(),
                        shell.name()
                    )),
                    HookKind::Upgraded => report.messages.push(tf!(
                        "upgraded existing hook with prompt in {} ({})",
                        "已把 {} 里的旧钩子升级为含提示符（{}）",
                        rc.display(),
                        shell.name()
                    )),
                    HookKind::Unchanged => report.messages.push(tf!(
                        "already enabled in {} ({})",
                        "已在 {} 启用过（{}）",
                        rc.display(),
                        shell.name()
                    )),
                }
            }
            None => {
                report.messages.push(
                    t!(
                        "could not detect a shell rc file to edit; source ~/.cmds/env manually",
                        "未能识别可编辑的 shell 启动文件，请手动 source ~/.cmds/env"
                    )
                    .to_string(),
                );
            }
        }
    }

    Ok(report)
}

fn cmds_binary_path(bin_dir: &Path) -> String {
    let name = if cfg!(windows) { "cmds.exe" } else { "cmds" };
    bin_dir
        .join(name)
        .to_string_lossy()
        .replace('\\', "/")
}

fn write_env_file(path: &Path, bin_dir: &str) -> io::Result<()> {
    let contents = format!(
        r#"# cmds PATH helper — sourced by your shell rc after `cmds setup` / the installer.
case ":${{PATH}}:" in
*":{bin_dir}:"*) ;;
*) export PATH="{bin_dir}:$PATH" ;;
esac
"#
    );
    fs::write(path, contents)
}

fn ensure_commands_alias(bin_dir: &Path) -> io::Result<bool> {
    let cmds = bin_dir.join(if cfg!(windows) { "cmds.exe" } else { "cmds" });
    let alias = bin_dir.join(if cfg!(windows) {
        "commands.exe"
    } else {
        "commands"
    });
    if !cmds.exists() {
        return Ok(false);
    }
    // 已有别名但比 cmds 旧（Windows 是复制）：覆盖升级。
    if alias.exists() {
        let stale = match (fs::metadata(&cmds), fs::metadata(&alias)) {
            (Ok(src), Ok(dst)) => {
                let src_time = src.modified().ok();
                let dst_time = dst.modified().ok();
                match (src_time, dst_time) {
                    (Some(a), Some(b)) => a > b,
                    _ => src.len() != dst.len(),
                }
            }
            _ => false,
        };
        if !stale {
            return Ok(false);
        }
        let _ = fs::remove_file(&alias);
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::symlink;
        symlink(&cmds, &alias)?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        // 复制一份即可：Windows 上硬链接/符号链接常要额外权限。
        fs::copy(&cmds, &alias)?;
        Ok(true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (cmds, alias);
        Ok(false)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum HookKind {
    Created,
    Upgraded,
    Unchanged,
}

#[derive(Debug, Clone, Copy)]
struct HookOutcome {
    wrote: bool,
    prompt: bool,
    kind: HookKind,
}

fn ensure_rc_hook(
    shell: ShellKind,
    bin_dir: &str,
    env_path: &Path,
    cmds_bin: &str,
    install_prompt: bool,
) -> io::Result<Option<(PathBuf, HookOutcome)>> {
    let Some(rc) = rc_path(shell) else {
        return Ok(None);
    };
    if let Some(parent) = rc.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::read_to_string(&rc).unwrap_or_default();
    let block = build_rc_block(shell, bin_dir, env_path, cmds_bin, install_prompt);
    let marked = marked_section(&existing);
    let has_marker = marked.is_some();
    let marked_text = marked.unwrap_or("");
    let has_prompt = block_has_prompt(marked_text);
    // bash/zsh 的 PATH 在 ~/.cmds/env 里刷新；Fish/PS 把 bin_dir 写死在 rc 里。
    let path_stale = match shell {
        ShellKind::Fish | ShellKind::PowerShell => has_marker && !marked_text.contains(bin_dir),
        _ => has_marker && install_prompt && has_prompt && !marked_text.contains(cmds_bin),
    };
    let needs_prompt_upgrade = install_prompt && !has_prompt;
    let needs_rewrite = has_marker && (needs_prompt_upgrade || path_stale);

    if has_marker && !needs_rewrite {
        return Ok(Some((
            rc,
            HookOutcome {
                wrote: false,
                prompt: has_prompt,
                kind: HookKind::Unchanged,
            },
        )));
    }

    if needs_rewrite {
        // 旧版只写 PATH、或 bin_dir 变了：就地替换标记块。
        let updated = replace_marked_block(&existing, &block);
        fs::write(&rc, updated)?;
        return Ok(Some((
            rc,
            HookOutcome {
                wrote: true,
                prompt: install_prompt || has_prompt,
                kind: HookKind::Upgraded,
            },
        )));
    }

    let mut file = OpenOptions::new().create(true).append(true).open(&rc)?;
    file.write_all(block.as_bytes())?;
    Ok(Some((
        rc,
        HookOutcome {
            wrote: true,
            prompt: install_prompt,
            kind: HookKind::Created,
        },
    )))
}

fn marked_section(text: &str) -> Option<&str> {
    let start = text.find(MARKER_BEGIN)?;
    let after = start + MARKER_BEGIN.len();
    let end = text[after..]
        .find(MARKER_END)
        .map(|offset| after + offset + MARKER_END.len())?;
    Some(&text[start..end])
}

fn block_has_prompt(text: &str) -> bool {
    text.contains("__cmds_prompt")
        || text.contains("prompt --shell")
        || text.contains("function global:prompt")
}

fn replace_marked_block(existing: &str, new_block: &str) -> String {
    let Some(start) = existing.find(MARKER_BEGIN) else {
        return format!("{existing}{new_block}");
    };
    let after_begin = start + MARKER_BEGIN.len();
    let end = existing[after_begin..]
        .find(MARKER_END)
        .map(|offset| after_begin + offset + MARKER_END.len())
        .unwrap_or(existing.len());
    let mut out = String::with_capacity(existing.len() + new_block.len());
    out.push_str(&existing[..start]);
    out.push_str(new_block.trim_start_matches('\n'));
    if !new_block.ends_with('\n') {
        out.push('\n');
    }
    out.push_str(&existing[end..]);
    out
}

fn build_rc_block(
    shell: ShellKind,
    bin_dir: &str,
    env_path: &Path,
    cmds_bin: &str,
    install_prompt: bool,
) -> String {
    let path_part = match shell {
        ShellKind::Fish => format!(
            "if not contains \"{bin_dir}\" $PATH\n        set -gx PATH \"{bin_dir}\" $PATH\n    end"
        ),
        ShellKind::PowerShell => format!(
            "if (($env:Path -split ';') -notcontains '{bin_dir}') {{\n    $env:Path = '{bin_dir};' + $env:Path\n}}"
        ),
        _ => {
            let env = shell_quote_path(env_path);
            format!("[ -f {env} ] && . {env}")
        }
    };

    let prompt_part = if install_prompt {
        crate::integration::script_for(shell.name(), cmds_bin).unwrap_or_default()
    } else {
        String::new()
    };

    match shell {
        ShellKind::Fish => {
            let mut body = format!("    {path_part}\n");
            if !prompt_part.is_empty() {
                for line in prompt_part.lines() {
                    if line.is_empty() {
                        body.push('\n');
                    } else {
                        body.push_str("    ");
                        body.push_str(line);
                        body.push('\n');
                    }
                }
            }
            format!("\n{MARKER_BEGIN}\nif status is-interactive\n{body}end\n{MARKER_END}\n")
        }
        ShellKind::PowerShell => {
            let mut body = format!("{path_part}\n");
            if !prompt_part.is_empty() {
                body.push_str(&prompt_part);
                if !prompt_part.ends_with('\n') {
                    body.push('\n');
                }
            }
            format!("\n{MARKER_BEGIN}\n{body}{MARKER_END}\n")
        }
        _ => {
            let mut body = format!("{path_part}\n");
            if !prompt_part.is_empty() {
                body.push_str(&prompt_part);
                if !prompt_part.ends_with('\n') {
                    body.push('\n');
                }
            }
            format!("\n{MARKER_BEGIN}\n{body}{MARKER_END}\n")
        }
    }
}

fn shell_quote_path(path: &Path) -> String {
    let raw = path.to_string_lossy();
    if raw
        .chars()
        .any(|c| c.is_whitespace() || matches!(c, '\'' | '"' | '$' | '`'))
    {
        format!("\"{}\"", raw.replace('"', "\\\""))
    } else {
        raw.into_owned()
    }
}

fn rc_path(shell: ShellKind) -> Option<PathBuf> {
    let home = crate::util::home_dir()?;
    match shell {
        ShellKind::Bash => {
            for name in [".bashrc", ".bash_profile", ".profile"] {
                let path = home.join(name);
                if path.exists() {
                    return Some(path);
                }
            }
            Some(home.join(".bashrc"))
        }
        ShellKind::Zsh => {
            let zdot = std::env::var_os("ZDOTDIR")
                .map(PathBuf::from)
                .unwrap_or(home);
            Some(zdot.join(".zshrc"))
        }
        ShellKind::Fish => Some(home.join(".config/fish/config.fish")),
        ShellKind::PowerShell => {
            #[cfg(windows)]
            {
                if let Some(profile) = std::env::var_os("USERPROFILE") {
                    let docs = PathBuf::from(profile).join("Documents");
                    // pwsh 7+ 用 PowerShell/；Windows PowerShell 5.1 用 WindowsPowerShell/。
                    // 已有哪个写哪个；都没有则按当前进程猜，再退到 pwsh 路径。
                    let pwsh = docs
                        .join("PowerShell")
                        .join("Microsoft.PowerShell_profile.ps1");
                    let winps = docs
                        .join("WindowsPowerShell")
                        .join("Microsoft.PowerShell_profile.ps1");
                    if pwsh.exists() {
                        return Some(pwsh);
                    }
                    if winps.exists() {
                        return Some(winps);
                    }
                    let exe = std::env::args()
                        .next()
                        .unwrap_or_default()
                        .to_ascii_lowercase();
                    if exe.contains("powershell") && !exe.contains("pwsh") {
                        return Some(winps);
                    }
                    return Some(pwsh);
                }
            }
            Some(home.join(".config/powershell/Microsoft.PowerShell_profile.ps1"))
        }
    }
}

/// 规范化粘贴文本：统一换行，去掉单一尾随换行（和多数终端一致）。
pub fn normalize_paste(text: &str) -> String {
    let mut out = text.replace("\r\n", "\n").replace('\r', "\n");
    if out.ends_with('\n') {
        out.pop();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paste_keeps_internal_newlines() {
        assert_eq!(normalize_paste("a\nb\nc"), "a\nb\nc");
        assert_eq!(normalize_paste("a\r\nb\r\nc\r\n"), "a\nb\nc");
        assert_eq!(normalize_paste("a\rb\rc"), "a\nb\nc");
    }

    #[test]
    fn paste_strips_one_trailing_newline() {
        assert_eq!(normalize_paste("hello\n"), "hello");
        assert_eq!(normalize_paste("hello\r\n"), "hello");
    }

    #[test]
    fn writes_env_path_and_prompt_idempotently() {
        let dir = std::env::temp_dir().join(format!("cmds-setup-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        let cmds = bin.join(if cfg!(windows) { "cmds.exe" } else { "cmds" });
        fs::write(&cmds, b"x").unwrap();

        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        // SAFETY: 测试进程内改环境变量；本 crate 测试默认单线程。
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("USERPROFILE", &home);
            std::env::remove_var("ZDOTDIR");
            std::env::set_var("SHELL", "/bin/zsh");
        }

        let options = SetupOptions {
            bin_dir: bin.clone(),
            modify_path: true,
            modify_rc: true,
            create_commands_alias: true,
            install_prompt: true,
        };
        let first = run(&options).expect("setup");
        assert!(first.env_file.is_some());
        assert!(first.rc_file.is_some());
        assert!(first.rc_updated);
        assert!(first.prompt_enabled);
        let second = run(&options).expect("setup again");
        assert!(!second.rc_updated);

        let env = fs::read_to_string(first.env_file.as_ref().unwrap()).unwrap();
        assert!(env.contains("PATH="));
        assert!(env.contains(&bin_display_for(&bin)));

        let rc = fs::read_to_string(first.rc_file.as_ref().unwrap()).unwrap();
        assert!(rc.contains(MARKER_BEGIN));
        assert!(rc.contains("__cmds_prompt") || rc.contains("prompt --shell"));

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn no_modify_path_skips_env_file() {
        let dir = std::env::temp_dir().join(format!("cmds-setup-nopath-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("cmds"), b"x").unwrap();
        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("USERPROFILE", &home);
            std::env::remove_var("ZDOTDIR");
            std::env::set_var("SHELL", "/bin/zsh");
        }

        let report = run(&SetupOptions {
            bin_dir: bin,
            modify_path: false,
            modify_rc: false,
            create_commands_alias: false,
            install_prompt: false,
        })
        .expect("setup");
        assert!(report.env_file.is_none());
        assert!(!home.join(".cmds/env").exists());
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn upgrades_path_only_hook_with_prompt() {
        let dir = std::env::temp_dir().join(format!("cmds-setup-up-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        let bin = dir.join("bin");
        fs::create_dir_all(&bin).unwrap();
        fs::write(bin.join("cmds"), b"x").unwrap();

        let home = dir.join("home");
        fs::create_dir_all(&home).unwrap();
        let zshrc = home.join(".zshrc");
        fs::write(
            &zshrc,
            format!(
                "export FOO=1\n{MARKER_BEGIN}\n[ -f /tmp/env ] && . /tmp/env\n{MARKER_END}\n"
            ),
        )
        .unwrap();

        unsafe {
            std::env::set_var("HOME", &home);
            std::env::set_var("USERPROFILE", &home);
            std::env::remove_var("ZDOTDIR");
            std::env::set_var("SHELL", "/bin/zsh");
        }

        let report = run(&SetupOptions {
            bin_dir: bin,
            modify_path: true,
            modify_rc: true,
            create_commands_alias: false,
            install_prompt: true,
        })
        .expect("upgrade");
        assert!(report.rc_updated);
        assert!(report.prompt_enabled);

        let rc = fs::read_to_string(&zshrc).unwrap();
        assert!(rc.contains("export FOO=1"));
        assert!(rc.contains("__cmds_prompt"));
        assert_eq!(rc.matches(MARKER_BEGIN).count(), 1);

        let _ = fs::remove_dir_all(&dir);
    }

    fn bin_display_for(bin: &Path) -> String {
        bin.canonicalize()
            .unwrap_or_else(|_| bin.to_path_buf())
            .to_string_lossy()
            .replace('\\', "/")
    }
}
