<#
.SYNOPSIS
    Commands (cmds) installer for Windows.

.DESCRIPTION
    Detects the platform, prefers a prebuilt package from GitHub Releases and
    verifies it against the matching .sha256; falls back to building from source
    with cargo when no prebuilt package matches. Installs for the current user,
    no administrator rights needed.

    Messages are English by default and switch to Chinese on a Chinese system.
    Set CMDS_LANG=zh or CMDS_LANG=en to force one.

.PARAMETER BinDir
    Install directory. Defaults to %LOCALAPPDATA%\Programs\cmds

.PARAMETER Version
    Version to install, e.g. v0.2.0. Defaults to latest.

.PARAMETER Force
    Overwrite an existing installation without warning.

.PARAMETER Build
    Skip the download and build from source with cargo.

.PARAMETER SkipVerify
    Skip the SHA-256 check (not recommended).

.PARAMETER NoModifyPath
    Install only; do not enable PATH / shell profile hooks.

.EXAMPLE
    irm https://junhey.github.io/commands/install.ps1 | iex

.EXAMPLE
    .\install.ps1 -BinDir "$env:LOCALAPPDATA\Programs\cmds" -Version v0.2.0
#>
[CmdletBinding()]
param(
    [string]$BinDir = "$env:LOCALAPPDATA\Programs\cmds",
    [string]$Version = 'latest',
    [switch]$Force,
    [switch]$Build,
    [switch]$SkipVerify,
    [switch]$NoModifyPath
)

$ErrorActionPreference = 'Stop'
$Repo = 'junhey/commands'

# ── Language ────────────────────────────────────────────────────────────
# English unless the system (or CMDS_LANG) asks for Chinese.
if ($env:CMDS_LANG) {
    $script:UseZh = $env:CMDS_LANG -like 'zh*'
} else {
    $script:UseZh = ((Get-UICulture).Name -like 'zh*') -or ((Get-Culture).Name -like 'zh*')
}

function Msg {
    param([string]$En, [string]$Zh)
    if ($script:UseZh) { $Zh } else { $En }
}

function Write-Info { param($Message) Write-Host "▸ $Message" -ForegroundColor DarkGray }
function Write-Ok { param($Message) Write-Host "✓ $Message" -ForegroundColor Green }
function Write-Warn2 { param($Message) Write-Host "! $Message" -ForegroundColor Yellow }
function Write-Err { param($Message) Write-Host "✗ $Message" -ForegroundColor Red }

function Get-Target {
    $arch = switch ($env:PROCESSOR_ARCHITECTURE) {
        'AMD64' { 'x86_64' }
        'ARM64' { 'aarch64' }
        'x86' { 'i686' }
        default { 'x86_64' }
    }
    "$arch-pc-windows-msvc"
}

# Verify the downloaded archive. Every release asset ships a matching .sha256.
# A missing checksum file only warns; a mismatch aborts the install.
function Test-Checksum {
    param([string]$ArchivePath, [string]$ChecksumUrl, [string]$TempDir)

    if ($SkipVerify) {
        Write-Warn2 (Msg 'skipping verification as requested' '已按要求跳过校验')
        return $true
    }

    $checksumFile = Join-Path $TempDir 'checksum.txt'
    try {
        Invoke-WebRequest -Uri $ChecksumUrl -OutFile $checksumFile -UseBasicParsing
    } catch {
        Write-Warn2 (Msg 'no checksum file available, skipping verification' '没有取到校验文件，跳过校验')
        return $true
    }

    # Format is "digest  filename"; sha256sum on Windows writes "digest *filename".
    # Either way the first field is what we want.
    $expected = ((Get-Content $checksumFile -Raw).Trim() -split '\s+')[0]
    if (-not $expected) {
        Write-Warn2 (Msg 'checksum file looks malformed, skipping verification' '校验文件内容异常，跳过校验')
        return $true
    }

    $actual = (Get-FileHash -Path $ArchivePath -Algorithm SHA256).Hash
    if ($expected -ine $actual) {
        Write-Err (Msg 'SHA-256 mismatch, install aborted' 'SHA-256 校验失败，已放弃安装')
        Write-Err ("  " + (Msg 'expected: ' '期望：') + $expected)
        Write-Err ("  " + (Msg 'actual:   ' '实际：') + $actual)
        return $false
    }
    Write-Ok (Msg 'SHA-256 verified' 'SHA-256 校验通过')
    return $true
}

function Install-FromRelease {
    param([string]$Target, [string]$Destination)

    $archive = "cmds-$Target.zip"
    $baseUrl = if ($Version -eq 'latest') {
        "https://github.com/$Repo/releases/latest/download"
    } else {
        "https://github.com/$Repo/releases/download/$Version"
    }
    $url = "$baseUrl/$archive"

    $temp = Join-Path $env:TEMP "cmds-install-$([System.Guid]::NewGuid().ToString('N'))"
    New-Item -ItemType Directory -Path $temp -Force | Out-Null
    $zip = Join-Path $temp $archive

    Write-Info ((Msg 'downloading ' '下载 ') + $url)
    try {
        Invoke-WebRequest -Uri $url -OutFile $zip -UseBasicParsing
    } catch {
        Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
        return $false
    }

    if (-not (Test-Checksum -ArchivePath $zip -ChecksumUrl "$url.sha256" -TempDir $temp)) {
        Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
        return $false
    }

    Expand-Archive -Path $zip -DestinationPath $temp -Force
    $binary = Get-ChildItem -Path $temp -Recurse -Filter 'cmds.exe' | Select-Object -First 1
    if (-not $binary) {
        Write-Err (Msg 'cmds.exe was not found inside the archive' '压缩包里没有找到 cmds.exe')
        Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
        return $false
    }

    New-Item -ItemType Directory -Path $Destination -Force | Out-Null
    Copy-Item $binary.FullName (Join-Path $Destination 'cmds.exe') -Force
    Remove-Item $temp -Recurse -Force -ErrorAction SilentlyContinue
    return $true
}

function Install-FromSource {
    param([string]$Destination)

    if (-not (Get-Command cargo -ErrorAction SilentlyContinue)) {
        Write-Err (Msg `
            'no prebuilt package and no cargo; install Rust first: https://rustup.rs' `
            '没有预编译包，也没有 cargo；请先安装 Rust：https://rustup.rs')
        return $false
    }
    # cargo --root 会把二进制放到 <root>\bin\；我们的布局是 <Destination>\cmds.exe，
    # 所以用 Destination 当 root，再把 bin\cmds.exe 挪到 Destination 根目录。
    New-Item -ItemType Directory -Path $Destination -Force | Out-Null

    function Invoke-CargoInstall {
        param([string[]]$ExtraArgs)
        & cargo install --locked --root $Destination @ExtraArgs cmds
        return $LASTEXITCODE -eq 0
    }

    $ok = $false
    if ($Version -eq 'latest') {
        Write-Info (Msg 'installing from crates.io (first build takes about a minute)' `
            '从 crates.io 安装（首次编译约 1 分钟）')
        $ok = Invoke-CargoInstall @()
    } else {
        Write-Info ((Msg 'installing from crates.io: ' '从 crates.io 安装 ') + $Version + `
            (Msg ' (first build takes about a minute)' '（首次编译约 1 分钟）'))
        $ok = Invoke-CargoInstall @('--version', $Version.TrimStart('v'))
    }
    if (-not $ok) {
        Write-Warn2 (Msg 'crates.io install did not succeed, building from the repository' `
            'crates.io 安装未成功，改从仓库源码构建')
        $ok = Invoke-CargoInstall @('--git', "https://github.com/$Repo")
    }
    if (-not $ok) { return $false }

    $built = Join-Path $Destination 'bin\cmds.exe'
    $target = Join-Path $Destination 'cmds.exe'
    if (Test-Path $built) {
        Copy-Item $built $target -Force
    }
    return (Test-Path $target)
}

Write-Host ''
Write-Host 'Commands' -ForegroundColor Cyan -NoNewline
Write-Host (' — ' + (Msg 'a small, fast interactive shell' '轻量高效的交互式终端'))
Write-Host (Msg 'history autosuggestions · Tab candidate menu · starship-style prompt' `
    '历史自动建议 · Tab 候选菜单 · starship 风格提示符') -ForegroundColor DarkGray
Write-Host ''

$target = Get-Target
Write-Info ((Msg 'platform: ' '平台：') + $target)
Write-Info ((Msg 'install directory: ' '安装目录：') + $BinDir)

$exe = Join-Path $BinDir 'cmds.exe'
if ((Test-Path $exe) -and -not $Force) {
    Write-Warn2 ($exe + (Msg ' already exists and will be replaced' ' 已存在，将覆盖升级'))
}

$installed = $false
if ($Build) {
    $installed = Install-FromSource -Destination $BinDir
} else {
    $installed = Install-FromRelease -Target $target -Destination $BinDir
    if (-not $installed) {
        Write-Warn2 (Msg 'no prebuilt package for this platform, building from source' `
            '没有对应平台的预编译包，改为源码构建')
        $installed = Install-FromSource -Destination $BinDir
    }
}

if (-not $installed -or -not (Test-Path $exe)) {
    Write-Err (Msg 'install failed' '安装失败')
    exit 1
}

Write-Ok ((Msg 'installed to ' '已安装到 ') + $exe)
& $exe --version

$userPath = [Environment]::GetEnvironmentVariable('Path', 'User')
if ($userPath -notlike "*$BinDir*") {
    [Environment]::SetEnvironmentVariable('Path', "$BinDir;$userPath", 'User')
    Write-Ok ((Msg 'added ' '已把 ') + $BinDir + `
        (Msg ' to your user PATH (takes effect in a new terminal)' ' 加入用户 PATH（新开终端生效）'))
}
# 当前会话立刻可用
if (($env:Path -split ';') -notcontains $BinDir) {
    $env:Path = "$BinDir;" + $env:Path
}

if (-not $NoModifyPath) {
    try {
        $setupOut = & $exe setup --bin-dir $BinDir 2>&1
        foreach ($line in $setupOut) {
            if ("$line" -match '^✓\s*(.*)$') {
                Write-Ok $Matches[1]
            } elseif ("$line".Trim()) {
                Write-Info "$line"
            }
        }
    } catch {
        Write-Warn2 (Msg 'auto-enable failed; run: cmds setup' '自动启用失败，请手动运行：cmds setup')
    }
}

Write-Host ''
if ($script:UseZh) {
    Write-Host '就绪' -ForegroundColor White
    Write-Host '  • 直接运行：' -NoNewline; Write-Host 'cmds' -ForegroundColor Cyan -NoNewline; Write-Host ' 或 ' -NoNewline; Write-Host 'commands' -ForegroundColor Cyan -NoNewline; Write-Host '（输入 help 查看快捷键）'
    Write-Host '  • 生成配置模板：' -NoNewline; Write-Host 'cmds config init' -ForegroundColor Cyan
    Write-Host '  • 只想用提示符：' -NoNewline; Write-Host 'Invoke-Expression (& cmds init powershell | Out-String)' -ForegroundColor Cyan
    Write-Host ''
    Write-Host '文档：https://junhey.github.io/commands/#guide' -ForegroundColor Blue
} else {
    Write-Host 'Ready' -ForegroundColor White
    Write-Host '  • Run: ' -NoNewline; Write-Host 'cmds' -ForegroundColor Cyan -NoNewline; Write-Host ' or ' -NoNewline; Write-Host 'commands' -ForegroundColor Cyan -NoNewline; Write-Host ' (type help for keybindings)'
    Write-Host '  • Write a config template: ' -NoNewline; Write-Host 'cmds config init' -ForegroundColor Cyan
    Write-Host '  • Prompt only: ' -NoNewline; Write-Host 'Invoke-Expression (& cmds init powershell | Out-String)' -ForegroundColor Cyan
    Write-Host ''
    Write-Host 'Docs: https://junhey.github.io/commands/#guide' -ForegroundColor Blue
}
Write-Host ''
