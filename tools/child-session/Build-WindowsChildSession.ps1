#requires -Version 7.0
param(
    [Parameter(Mandatory)]
    [string]$InstallDir
)

$ErrorActionPreference = 'Stop'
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

# MXU（带内置子会话的完整源码）直接放在 tools/child-session/MXU，
# 基于 MaaXYZ/MXU v2.13.0-beta.3（ca0c09f），改动见 tools/child-session/README.md。
$mxu = Join-Path $PSScriptRoot 'MXU'
if (!(Test-Path -LiteralPath (Join-Path $mxu 'package.json') -PathType Leaf)) {
    throw "MXU source tree is missing at $mxu"
}

Set-MaaEndExecutableIcon $mxu

Push-Location $mxu
try {
    Invoke-BuildCommand pnpm @('install', '--frozen-lockfile', '--ignore-scripts')
    Invoke-BuildCommand node @('node_modules/typescript/bin/tsc')
    Invoke-BuildCommand node @('node_modules/vite/bin/vite.js', 'build')
    Invoke-BuildCommand cargo @('build', '--locked', '--release', '--features', 'tauri/custom-protocol', '--manifest-path', 'src-tauri/Cargo.toml')
}
finally { Pop-Location }

Copy-Item -LiteralPath (Join-Path $mxu 'LICENSE') -Destination (Join-Path $InstallDir 'MXU-LICENSE') -Force
Copy-Item -LiteralPath (Join-Path $mxu 'src-tauri/target/release/mxu.exe') -Destination (Join-Path $InstallDir 'MaaEnd.exe') -Force
