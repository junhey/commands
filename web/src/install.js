/**
 * 安装命令生成。
 *
 * 站点可能被部署在域名根目录，也可能在 GitHub Pages 的子路径（/commands/），
 * 所以安装地址一律由运行时的 origin + base 推导，绝不硬编码一个不存在的域名。
 */

import { BRAND } from "./commands.js";
import { t } from "./i18n.js";

/** 把 origin 与 base 拼成可直接访问的资源地址。 */
export function assetUrl(file, origin, base = "/") {
  const cleanBase = base.endsWith("/") ? base : `${base}/`;
  const cleanOrigin = origin.replace(/\/+$/, "");
  return `${cleanOrigin}${cleanBase}${file}`;
}

/**
 * 返回各平台的安装方式。
 *
 * - `shell`：一键脚本，脚本本身托管在本站，可以先点开审阅再执行
 * - `cargo`：源码安装，不依赖本站与 Release 资产
 * - `release`：直接下载对应平台的预编译包
 */
export function installMethods(origin, base = "/") {
  const shUrl = assetUrl("install.sh", origin, base);
  const ps1Url = assetUrl("install.ps1", origin, base);
  const releases = `${BRAND.repoUrl}/releases/latest`;

  return {
    macOS: [
      {
        id: "script",
        label: t("One-liner", "一键安装"),
        command: `curl -fsSL ${shUrl} | sh`,
        inspect: shUrl,
        note: t(
          "Installs for your user only (no sudo). Enables PATH + prompt integration automatically and creates a `commands` alias so you can run it right away. Prefers a prebuilt binary and falls back to cargo when needed.",
          "用户级安装，不需要 sudo。会自动写入 PATH、挂上提示符集成，并创建 `commands` 别名，装完即可直接用。优先下载预编译二进制，没有对应平台时回退 cargo。",
        ),
      },
      {
        id: "cargo",
        label: t("From source", "从源码"),
        command: `cargo install --locked ${BRAND.bin}`,
        note: t(
          "Installs from crates.io; needs Rust 1.85+. Depends on neither this site nor the release assets.",
          "从 crates.io 安装，需要 Rust 1.85+。不依赖本站，也不依赖 Release 资产。",
        ),
      },
    ],
    Linux: [
      {
        id: "script",
        label: t("One-liner", "一键安装"),
        command: `curl -fsSL ${shUrl} | sh`,
        inspect: shUrl,
        note: t(
          "Supports x86_64 / aarch64 / armv7 / riscv64. Enables PATH + prompt integration automatically and creates a `commands` alias. Installs to /usr/local/bin when writable, otherwise ~/.local/bin.",
          "支持 x86_64 / aarch64 / armv7 / riscv64。会自动写入 PATH、挂上提示符集成，并创建 `commands` 别名。安装目录默认 /usr/local/bin，不可写时改用 ~/.local/bin。",
        ),
      },
      {
        id: "cargo",
        label: t("From source", "从源码"),
        command: `cargo install --locked ${BRAND.bin}`,
        note: t(
          "Installs from crates.io; needs Rust 1.85+.",
          "从 crates.io 安装，需要 Rust 1.85+。",
        ),
      },
    ],
    Windows: [
      {
        id: "script",
        label: t("One-liner", "一键安装"),
        command: `irm ${ps1Url} | iex`,
        inspect: ps1Url,
        note: t(
          "Installs to %LOCALAPPDATA%\\Programs\\cmds and adds that directory to your user PATH. No administrator rights needed.",
          "安装到 %LOCALAPPDATA%\\Programs\\cmds，并把该目录加入当前用户 PATH。不需要管理员权限。",
        ),
      },
      {
        id: "cargo",
        label: t("From source", "从源码"),
        command: `cargo install --locked ${BRAND.bin}`,
        note: t(
          "Installs from crates.io; needs Rust 1.85+ and the MSVC toolchain.",
          "从 crates.io 安装，需要 Rust 1.85+ 与 MSVC 工具链。",
        ),
      },
    ],
    releases,
  };
}

/** 安装后的三步上手提示。文案用 getter，语言切换后要跟着变。 */
export const nextSteps = [
  {
    get title() {
      return t("Start it", "直接启动");
    },
    get body() {
      return t(
        `After install, open a new terminal (or on Unix: source ~/.cmds/env). PATH and the cmds prompt are already hooked up; run ${BRAND.bin} or commands anytime.`,
        `安装后新开一个终端（Unix 也可 source ~/.cmds/env）。PATH 与提示符已自动挂好；随时可运行 ${BRAND.bin} 或 commands。`,
      );
    },
    command: BRAND.bin,
  },
  {
    get title() {
      return t("Write a config", "生成配置");
    },
    get body() {
      return t(
        `${BRAND.bin} config init writes ~/.config/${BRAND.bin}/config.toml; the Config page can generate it visually too.`,
        `${BRAND.bin} config init 会写出 ~/.config/${BRAND.bin}/config.toml，也可以在 Config 页可视化生成。`,
      );
    },
    command: `${BRAND.bin} config init`,
  },
  {
    get title() {
      return t("Prompt without PATH changes", "只要提示符、不动 PATH");
    },
    get body() {
      return t(
        "If you skipped auto-enable, hook the prompt into your current shell yourself.",
        "如果安装时跳过了自动启用，可以手动把提示符接到现有 shell。",
      );
    },
    command: `eval "$(${BRAND.bin} init bash)"`,
  },
];
