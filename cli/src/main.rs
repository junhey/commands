//! cmds —— Commands：轻量高效的交互式终端。

// i18n 必须第一个声明：`#[macro_use]` 导出的 t! / tf! 只对**之后**声明的模块可见，
// 放在中间的话前面的模块会报 "cannot find macro"。
#[macro_use]
mod i18n;

mod builtins;
mod config;
mod editor;
mod exec;
mod glob;
mod history;
mod integration;
mod json;
mod parser;
mod prompt;
mod setup;
mod shell;
mod style;
mod util;

use config::Config;
use shell::Shell;
use std::io::{IsTerminal, Write};

const VERSION: &str = env!("CARGO_PKG_VERSION");

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(dispatch(&args));
}

fn dispatch(args: &[String]) -> i32 {
    match args.first().map(String::as_str) {
        None | Some("-i") => interactive(),
        Some("-c") => {
            if args.len() < 2 {
                eprintln!(
                    "{}",
                    t!("cmds: -c needs a command", "cmds: -c 需要一个命令")
                );
                return 2;
            }
            command_mode(&args[1..].join(" "))
        }
        Some("prompt") => prompt_mode(&args[1..]),
        Some("init") => init_mode(&args[1..]),
        Some("setup") => setup_mode(&args[1..]),
        Some("config") => config_mode(&args[1..]),
        Some("--version" | "-V") => {
            println!("cmds {VERSION}");
            0
        }
        Some("--help" | "-h") => {
            print_usage();
            0
        }
        Some(path) if !path.starts_with('-') => script_mode(path, &args[1..]),
        Some(other) => {
            eprintln!(
                "{}",
                tf!(
                    "cmds: unrecognized argument `{other}`",
                    "cmds: 无法识别的参数 `{other}`"
                )
            );
            print_usage();
            2
        }
    }
}

fn enable_color_for_stdout() {
    let forced = std::env::var_os("CLICOLOR_FORCE").is_some();
    let disabled = std::env::var_os("NO_COLOR").is_some();
    style::set_color_enabled(!disabled && (forced || std::io::stdout().is_terminal()));
}

fn load_config() -> Config {
    let (config, warnings) = Config::load();
    for warning in &warnings {
        eprintln!("cmds: {warning}");
    }
    config
}

fn interactive() -> i32 {
    enable_color_for_stdout();
    let mut shell = Shell::new(load_config(), true);
    if !std::io::stdin().is_terminal() {
        // 脚本通过管道喂进来：按脚本执行
        return shell::run_stdin(&mut shell);
    }
    shell::run_interactive(&mut shell)
}

fn command_mode(line: &str) -> i32 {
    enable_color_for_stdout();
    let mut shell = Shell::new(load_config(), false);
    shell::run_command(&mut shell, line)
}

fn script_mode(path: &str, args: &[String]) -> i32 {
    enable_color_for_stdout();
    let mut shell = Shell::new(load_config(), false);
    util::env_set(&mut shell.env, "0", path.to_string());
    for (index, arg) in args.iter().enumerate() {
        util::env_set(&mut shell.env, &(index + 1).to_string(), arg.clone());
    }
    match std::fs::read_to_string(path) {
        Ok(text) => {
            let status = exec::run_script(&mut shell, &text);
            shell.exit_request.unwrap_or(status)
        }
        Err(error) => {
            eprintln!("cmds: {path}: {error}");
            127
        }
    }
}

fn prompt_mode(args: &[String]) -> i32 {
    let mut status = 0i32;
    let mut duration_ms = 0u128;
    let mut jobs = 0usize;
    let mut target = String::from("plain");
    let mut index = 0usize;

    while index < args.len() {
        let key = args[index].as_str();
        let value = args.get(index + 1).map(String::as_str);
        match key {
            "--status" | "-s" => {
                status = value.and_then(|v| v.parse().ok()).unwrap_or(0);
                index += 2;
            }
            "--duration" | "-d" => {
                // fish 的 CMD_DURATION 是毫秒，bash 侧可传秒
                duration_ms = value
                    .and_then(|v| v.parse::<f64>().ok())
                    .map(|v| v as u128)
                    .unwrap_or(0);
                index += 2;
            }
            "--jobs" | "-j" => {
                jobs = value.and_then(|v| v.parse().ok()).unwrap_or(0);
                index += 2;
            }
            "--shell" => {
                target = value.unwrap_or("plain").to_string();
                index += 2;
            }
            other => {
                eprintln!(
                    "{}",
                    tf!(
                        "cmds prompt: unrecognized argument `{other}`",
                        "cmds prompt: 无法识别的参数 `{other}`"
                    )
                );
                return 2;
            }
        }
    }

    // 提示符通常通过命令替换取用，默认保留颜色
    style::set_color_enabled(std::env::var_os("NO_COLOR").is_none());
    let config = load_config();
    let env = util::snapshot_env();
    let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
    let rendered = prompt::render(&prompt::Context {
        config: &config,
        cwd: &cwd,
        status,
        duration_ms,
        jobs,
        env: &env,
    });
    let text = match target.as_str() {
        "bash" | "zsh" => prompt::wrap_for_readline(&rendered.full()),
        _ => rendered.full(),
    };
    print!("{text}");
    let _ = std::io::stdout().flush();
    0
}

fn init_mode(args: &[String]) -> i32 {
    let Some(target) = args.first() else {
        eprintln!(
            "{}",
            tf!(
                "cmds init: needs a shell ({})",
                "cmds init: 需要指定 shell（{}）",
                integration::SUPPORTED.join(" / ")
            )
        );
        return 2;
    };
    match integration::script(target) {
        Some(script) => {
            print!("{script}");
            0
        }
        None => {
            eprintln!(
                "{}",
                tf!(
                    "cmds init: `{target}` is not supported yet; available: {}",
                    "cmds init: 暂不支持 `{target}`，可用：{}",
                    integration::SUPPORTED.join(" / ")
                )
            );
            2
        }
    }
}

fn setup_mode(args: &[String]) -> i32 {
    let mut modify_path = true;
    let mut modify_rc = true;
    let mut create_alias = true;
    let mut install_prompt = true;
    let mut bin_dir: Option<std::path::PathBuf> = None;
    let mut index = 0usize;
    while index < args.len() {
        match args[index].as_str() {
            "--no-modify-path" => {
                modify_path = false;
                index += 1;
            }
            "--no-modify-rc" => {
                modify_rc = false;
                index += 1;
            }
            "--no-alias" => {
                create_alias = false;
                index += 1;
            }
            "--no-prompt" => {
                install_prompt = false;
                index += 1;
            }
            "--bin-dir" => {
                let Some(value) = args.get(index + 1) else {
                    eprintln!(
                        "{}",
                        t!(
                            "cmds setup: --bin-dir needs a directory",
                            "cmds setup: --bin-dir 需要目录"
                        )
                    );
                    return 2;
                };
                bin_dir = Some(std::path::PathBuf::from(value));
                index += 2;
            }
            "-h" | "--help" => {
                println!(
                    "{}",
                    t!(
                        "cmds setup — enable cmds in this shell\n\nOptions:\n  --bin-dir <dir>     install directory (default: directory of this binary)\n  --no-modify-path    do not write ~/.cmds/env\n  --no-modify-rc      do not edit shell startup files\n  --no-alias          do not create the `commands` alias\n  --no-prompt         do not install prompt integration (cmds init)\n",
                        "cmds setup — 在当前 shell 启用 cmds\n\n选项：\n  --bin-dir <目录>    安装目录（默认：本二进制所在目录）\n  --no-modify-path    不写 ~/.cmds/env\n  --no-modify-rc      不改 shell 启动文件\n  --no-alias          不创建 `commands` 别名\n  --no-prompt         不挂提示符集成（cmds init）\n"
                    )
                );
                return 0;
            }
            other => {
                eprintln!(
                    "{}",
                    tf!(
                        "cmds setup: unrecognized argument `{other}`",
                        "cmds setup: 无法识别的参数 `{other}`"
                    )
                );
                return 2;
            }
        }
    }

    let bin_dir = bin_dir.unwrap_or_else(|| {
        std::env::current_exe()
            .ok()
            .and_then(|path| path.parent().map(|p| p.to_path_buf()))
            .unwrap_or_else(|| std::path::PathBuf::from("."))
    });

    let bin_display = bin_dir.to_string_lossy().replace('/', "\\");
    let options = setup::SetupOptions {
        bin_dir,
        modify_path,
        modify_rc,
        create_commands_alias: create_alias,
        install_prompt,
    };
    match setup::run(&options) {
        Ok(report) => {
            for message in &report.messages {
                println!("✓ {message}");
            }
            println!();
            if cfg!(windows) {
                println!(
                    "{}",
                    t!(
                        "Open a new terminal for PATH / prompt to take effect in PowerShell.",
                        "请新开一个终端，PowerShell 里的 PATH / 提示符才会生效。"
                    )
                );
                println!(
                    "{}",
                    tf!(
                        "This window:  $env:Path = '{};' + $env:Path",
                        "当前窗口：  $env:Path = '{};' + $env:Path",
                        bin_display
                    )
                );
            } else if let Some(env) = &report.env_file {
                println!(
                    "{}",
                    tf!(
                        "This terminal:  source {}",
                        "当前终端：  source {}",
                        env.display()
                    )
                );
            }
            if report.prompt_enabled {
                println!(
                    "{}",
                    t!(
                        "New terminals get the cmds prompt automatically. You can also run `cmds` or `commands` as a full shell.",
                        "新开的终端会自动带上 cmds 提示符。也可以直接运行 `cmds` 或 `commands` 作为完整 shell。"
                    )
                );
            } else {
                println!(
                    "{}",
                    t!(
                        "Then run `cmds` or `commands`. New terminals pick PATH up automatically.",
                        "然后运行 `cmds` 或 `commands`。新开的终端会自动带上 PATH。"
                    )
                );
            }
            0
        }
        Err(error) => {
            eprintln!(
                "{}",
                tf!("cmds setup failed: {error}", "cmds setup 失败：{error}")
            );
            1
        }
    }
}

fn config_mode(args: &[String]) -> i32 {
    enable_color_for_stdout();
    let mut shell = Shell::new(load_config(), false);
    let builtin = builtins::lookup("config").expect("config 内建存在");
    let mut stdout = std::io::stdout();
    let mut stderr = std::io::stderr();
    let mut io = builtins::BuiltinIo {
        stdout: &mut stdout,
        stderr: &mut stderr,
    };
    builtin(&mut shell, args, &mut io)
}

fn print_usage() {
    println!(
        "{}",
        tf!(
            r#"cmds {} — a small, fast interactive shell

Usage:
  cmds                          start the interactive shell
  cmds -c "<command>"           run one command and exit
  cmds <script> [args...]       run a script ($1, $2 available inside)
  cmds prompt [options]         print the prompt, for use by other shells
      --status <N>    exit code of the previous command
      --duration <MS> how long the previous command took
      --jobs <N>      number of background jobs
      --shell <bash|zsh|fish|plain>
  cmds init <bash|zsh|fish|powershell>
                                print the integration snippet, e.g. eval "$(cmds init bash)"
  cmds setup [options]          enable PATH + prompt in your shell rc
                                  (see: cmds setup --help)
  cmds config [path|init|reload|show]
                                show or create the config file
  cmds --version                print the version
  cmds --help                   print this help

Type `help` inside the shell for every keybinding.
Docs: https://junhey.github.io/commands/#guide"#,
            r#"cmds {} — 轻量高效的交互式终端

用法：
  cmds                          启动交互式 shell
  cmds -c "<命令>"               执行一条命令后退出
  cmds <脚本> [参数...]          执行脚本（脚本内可用 $1、$2）
  cmds prompt [选项]            输出提示符，供其它 shell 使用
      --status <N>    上一条命令退出码
      --duration <MS> 上一条命令耗时（毫秒）
      --jobs <N>      后台任务数量
      --shell <bash|zsh|fish|plain>
  cmds init <bash|zsh|fish|powershell>
                                输出集成脚本，例如：eval "$(cmds init bash)"
  cmds setup [选项]             写入 PATH + 提示符到 shell 启动文件
                                  （详见：cmds setup --help）
  cmds config [path|init|reload|show]
                                查看/生成配置文件
  cmds --version                查看版本
  cmds --help                   查看本帮助

交互式下输入 `help` 可查看全部快捷键。
文档：https://junhey.github.io/commands/#guide"#,
            VERSION
        )
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn version_and_help_succeed() {
        assert_eq!(dispatch(&["--version".to_string()]), 0);
        assert_eq!(dispatch(&["--help".to_string()]), 0);
    }

    #[test]
    fn rejects_unknown_flags() {
        assert_eq!(dispatch(&["--nope".to_string()]), 2);
        assert_eq!(dispatch(&["-c".to_string()]), 2);
    }

    #[test]
    fn runs_command_mode() {
        assert_eq!(dispatch(&["-c".to_string(), "true".to_string()]), 0);
        assert_eq!(dispatch(&["-c".to_string(), "false".to_string()]), 1);
    }

    #[test]
    fn prints_prompt_without_panicking() {
        assert_eq!(
            dispatch(&[
                "prompt".to_string(),
                "--status".to_string(),
                "1".to_string()
            ]),
            0
        );
    }

    #[test]
    fn init_requires_known_shell() {
        assert_eq!(dispatch(&["init".to_string(), "bash".to_string()]), 0);
        assert_eq!(dispatch(&["init".to_string(), "tcsh".to_string()]), 2);
        assert_eq!(dispatch(&["init".to_string()]), 2);
    }
}
