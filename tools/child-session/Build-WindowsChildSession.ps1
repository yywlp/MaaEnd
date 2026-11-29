#requires -Version 7.0
param(
    [Parameter(Mandatory)]
    [string]$InstallDir,
    [string]$BuildRoot = (Join-Path $PSScriptRoot '../../.cache/child-session')
)

$ErrorActionPreference = 'Stop'
$useManagedCache = !$PSBoundParameters.ContainsKey('BuildRoot')
if (!$IsWindows -or [Runtime.InteropServices.RuntimeInformation]::OSArchitecture -ne 'X64') {
    throw 'The Child Session package requires Windows x64.'
}

function Invoke-BuildCommand {
    param([string]$Program, [string[]]$Arguments)
    & $Program @Arguments | Out-Host
    if ($LASTEXITCODE -ne 0) {
        throw "$Program exited with code $LASTEXITCODE."
    }
}

function Initialize-Dependency {
    param([string]$Name, [string]$Url, [string]$Commit)
    $patch = Join-Path $PSScriptRoot "$Name.patch"
    $checkoutName = $Name
    if ($useManagedCache) {
        $patchHash = (Get-FileHash -LiteralPath $patch).Hash.Substring(0, 16)
        $checkoutName = "$Name-$($Commit.Substring(0, 8))-$patchHash"
    }
    $checkout = Join-Path $BuildRoot $checkoutName
    if (!(Test-Path -LiteralPath $checkout)) {
        New-Item -ItemType Directory -Path $checkout | Out-Null
        Invoke-BuildCommand git @('-C', $checkout, 'init')
        Invoke-BuildCommand git @('-C', $checkout, 'fetch', '--depth', '1', $Url, $Commit)
        Invoke-BuildCommand git @('-C', $checkout, 'checkout', '--detach', 'FETCH_HEAD')
    }
    $actual = (& git -C $checkout rev-parse HEAD)
    if ($LASTEXITCODE -ne 0 -or $actual -ne $Commit) {
        throw "$Name must be checked out at $Commit."
    }

    & git -C $checkout apply --reverse --check $patch 2>$null
    if ($LASTEXITCODE -ne 0) {
        & git -C $checkout apply --check $patch
        if ($LASTEXITCODE -ne 0) {
            throw "$Name has changes that conflict with this patch at $checkout. Use a fresh checkout or omit -BuildRoot."
        }
        Invoke-BuildCommand git @('-C', $checkout, 'apply', $patch)
    }
    return $checkout
}

function Set-MaaEndExecutableIcon {
    param([string]$Checkout)
    Add-Type -AssemblyName System.Drawing
    $source = Join-Path $PSScriptRoot '../../assets/locales/MaaEnd-Tiny.png'
    $image = [Drawing.Image]::FromFile($source)
    try {
        $sizes = @(16, 24, 32, 48, 64, 128, 256)
        $frames = foreach ($size in $sizes) {
            $bitmap = [Drawing.Bitmap]::new($size, $size)
            $png = [IO.MemoryStream]::new()
            try {
                $graphics = [Drawing.Graphics]::FromImage($bitmap)
                try {
                    $graphics.InterpolationMode = [Drawing.Drawing2D.InterpolationMode]::HighQualityBicubic
                    $graphics.DrawImage($image, 0, 0, $size, $size)
                } finally { $graphics.Dispose() }
                $bitmap.Save($png, [Drawing.Imaging.ImageFormat]::Png)
                @{ Size = $size; Bytes = $png.ToArray() }
            } finally { $png.Dispose(); $bitmap.Dispose() }
        }
        $path = Join-Path $Checkout 'src-tauri/icons/icon.ico'
        $writer = [IO.BinaryWriter]::new([IO.File]::Create($path))
        try {
            $writer.Write([uint16]0)
            $writer.Write([uint16]1)
            $writer.Write([uint16]$frames.Count)
            $offset = 6 + 16 * $frames.Count
            foreach ($frame in $frames) {
                $dimension = [byte]($frame.Size % 256)
                $writer.Write($dimension)
                $writer.Write($dimension)
                $writer.Write([uint16]0)
                $writer.Write([uint16]1)
                $writer.Write([uint16]32)
                $writer.Write([uint32]$frame.Bytes.Length)
                $writer.Write([uint32]$offset)
                $offset += $frame.Bytes.Length
            }
            foreach ($frame in $frames) { $writer.Write([byte[]]$frame.Bytes) }
        } finally { $writer.Dispose() }
    } finally { $image.Dispose() }
}

$InstallDir = (Resolve-Path -LiteralPath $InstallDir).Path
if (!(Test-Path -LiteralPath (Join-Path $InstallDir 'interface.json') -PathType Leaf)) {
    throw 'InstallDir must contain a staged MaaEnd installation.'
}
$BuildRoot = [IO.Path]::GetFullPath($BuildRoot)
New-Item -ItemType Directory -Path $BuildRoot -Force | Out-Null
$mxu = Initialize-Dependency 'MXU' 'https://github.com/MaaXYZ/MXU.git' 'f13fcb3ff743156a7f163301d543dbb9e6ad4adf'
$paraDesk = Initialize-Dependency 'ParaDesk' 'https://github.com/sinpoce/ParaDesk.git' 'ad8c77a8151f42ab2341d33ec869daf1b91088c5'

Set-MaaEndExecutableIcon $mxu

Push-Location $mxu
try {
    Invoke-BuildCommand pnpm @('install', '--frozen-lockfile', '--ignore-scripts')
    Invoke-BuildCommand node @('node_modules/typescript/bin/tsc')
    Invoke-BuildCommand node @('node_modules/vite/bin/vite.js', 'build')
    Invoke-BuildCommand cargo @('build', '--locked', '--release', '--features', 'tauri/custom-protocol', '--manifest-path', 'src-tauri/Cargo.toml')
}
finally { Pop-Location }
Invoke-BuildCommand dotnet @('build', (Join-Path $paraDesk 'src/ParaDesk.App/ParaDesk.App.csproj'), '-c', 'Release')

$desktopDir = Join-Path $InstallDir 'child-session'
$previewDir = Join-Path $desktopDir 'ParaDesk'
New-Item -ItemType Directory -Path $previewDir -Force | Out-Null
$previewBuild = Join-Path $paraDesk 'src/ParaDesk.App/bin/Release/net48'
Get-ChildItem -LiteralPath $previewBuild -File | Copy-Item -Destination $previewDir -Force
Copy-Item -LiteralPath (Join-Path $paraDesk 'LICENSE') -Destination $previewDir -Force
Copy-Item -LiteralPath (Join-Path $mxu 'LICENSE') -Destination (Join-Path $desktopDir 'MXU-LICENSE') -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'Start-MaaEndChildSession.ps1') -Destination $desktopDir -Force
Copy-Item -LiteralPath (Join-Path $PSScriptRoot 'View-Desktop-Session.cmd') -Destination $InstallDir -Force
Copy-Item -LiteralPath (Join-Path $mxu 'src-tauri/target/release/mxu.exe') -Destination (Join-Path $InstallDir 'MaaEnd.exe') -Force
