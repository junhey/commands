//! 安装后启用：把 cmds 放进 PATH，并写好当前 shell 的启动文件。
//!
//! 参考 rustup / atuin：装完立刻能用，不必再手抄一段「接下来」说明。
//! 幂等——重复跑只会跳过已写入的标记块。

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
        if cfg!(windows) {
            // Windows 安装脚本走 PowerShell；命令行里 SHELL 往往为空。
            return Self::PowerShell;
        }
        let shell = std::env::var("SHELL").unwrap_or_default();
        let name = Path::new(&shell)
            .file_name()
            .and_then(|s| s.to_str())
            .unwrap_or("");
        match name {
            "zsh" => Self::Zsh,
            "bash" => Self::Bash,
            "fish" => Self::Fish,
            "pwsh" | "powershell" => Self::PowerShell,
            _ => {
                // macOS 默认 zsh；其它 Unix 偏 bash。
                if cfg!(target_os = "macos") {
                    Self::Zsh
                } else {
                    Self::Bash
                }
            }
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
}

#[derive(Debug, Default)]
pub struct SetupReport {
    pub env_file: Option<PathBuf>,
    pub rc_file: Option<PathBuf>,
    pub rc_updated: bool,
    pub alias_created: bool,
    pub messages: Vec<String>,
}

/// `~/.cmds`：放 env 脚本，和配置目录分开，避免跟 config.toml 搅在一起。
pub fn cmds_home() -> PathBuf {
    crate::util::home_dir()
        .unwrap_or_else(|| PathBuf::from("."))
        .join(".cmds")
}

/// 写出可 `source` 的 env 脚本，并把 source 行挂进当前 shell 的 rc。
pub fn run(options: &SetupOptions) -> io::Result<SetupReport> {
    let mut report = SetupReport::default();
    let bin_dir = options
        .bin_dir
        .canonicalize()
        .unwrap_or_else(|_| options.bin_dir.clone());
    let bin_display = bin_dir.to_string_lossy().replace('\\', "/");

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

    if !options.modify_path && !options.modify_rc {
        return Ok(report);
    }

    let home = cmds_home();
    fs::create_dir_all(&home)?;
    let env_path = home.join("env");
    write_env_file(&env_path, &bin_display)?;
    report.env_file = Some(env_path.clone());
    report.messages.push(tf!(
        "wrote PATH helper: {}",
        "已写入 PATH 助手：{}",
        env_path.display()
    ));

    if options.modify_rc {
        let shell = ShellKind::detect();
        if let Some((rc, updated)) = ensure_rc_hook(shell, &bin_display, &env_path)? {
            report.rc_file = Some(rc.clone());
            report.rc_updated = updated;
            if updated {
                report.messages.push(tf!(
                    "enabled in {} ({})",
                    "已启用到 {}（{}）",
                    rc.display(),
                    shell.name()
                ));
            } else {
                report.messages.push(tf!(
                    "already enabled in {} ({})",
                    "已在 {} 启用过（{}）",
                    rc.display(),
                    shell.name()
                ));
            }
        } else {
            report.messages.push(
                t!(
                    "could not detect a shell rc file to edit; source ~/.cmds/env manually",
                    "未能识别可编辑的 shell 启动文件，请手动 source ~/.cmds/env"
                )
                .to_string(),
            );
        }
    }

    Ok(report)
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
    if !cmds.exists() || alias.exists() {
        return Ok(false);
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

fn ensure_rc_hook(
    shell: ShellKind,
    bin_dir: &str,
    env_path: &Path,
) -> io::Result<Option<(PathBuf, bool)>> {
    let Some(rc) = rc_path(shell) else {
        return Ok(None);
    };
    if let Some(parent) = rc.parent() {
        fs::create_dir_all(parent)?;
    }
    let existing = fs::read_to_string(&rc).unwrap_or_default();
    if existing.contains(MARKER_BEGIN) {
        return Ok(Some((rc, false)));
    }

    let block = match shell {
        ShellKind::Fish => format!(
            "\n{MARKER_BEGIN}\nif status is-interactive\n    if not contains \"{bin_dir}\" $PATH\n        set -gx PATH \"{bin_dir}\" $PATH\n    end\nend\n{MARKER_END}\n"
        ),
        ShellKind::PowerShell => format!(
            "\n{MARKER_BEGIN}\nif (($env:Path -split ';') -notcontains '{bin_dir}') {{\n    $env:Path = '{bin_dir};' + $env:Path\n}}\n{MARKER_END}\n"
        ),
        _ => {
            let env = shell_quote_path(env_path);
            format!("\n{MARKER_BEGIN}\n[ -f {env} ] && . {env}\n{MARKER_END}\n")
        }
    };

    let mut file = OpenOptions::new().create(true).append(true).open(&rc)?;
    file.write_all(block.as_bytes())?;
    Ok(Some((rc, true)))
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
                if let Some(docs) = std::env::var_os("USERPROFILE") {
                    return Some(
                        PathBuf::from(docs)
                            .join("Documents")
                            .join("PowerShell")
                            .join("Microsoft.PowerShell_profile.ps1"),
                    );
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
    fn writes_env_and_is_idempotent() {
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
        };
        let first = run(&options).expect("setup");
        assert!(first.env_file.is_some());
        assert!(first.rc_file.is_some());
        assert!(first.rc_updated);
        let second = run(&options).expect("setup again");
        assert!(!second.rc_updated);

        let env = fs::read_to_string(first.env_file.as_ref().unwrap()).unwrap();
        assert!(env.contains("PATH="));
        assert!(env.contains(&bin_display_for(&bin)));

        let rc = fs::read_to_string(first.rc_file.as_ref().unwrap()).unwrap();
        assert!(rc.contains(MARKER_BEGIN));

        let _ = fs::remove_dir_all(&dir);
    }

    fn bin_display_for(bin: &Path) -> String {
        bin.canonicalize()
            .unwrap_or_else(|_| bin.to_path_buf())
            .to_string_lossy()
            .replace('\\', "/")
    }
}
