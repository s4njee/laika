#Requires -Version 5.1
$ErrorActionPreference = 'Stop'

if ($env:OS -ne 'Windows_NT') {
    throw 'This script builds Laika for Windows.'
}

$repoRoot = Split-Path -Parent $PSScriptRoot
$target = 'x86_64-pc-windows-msvc'
$buildDir = Join-Path $repoRoot 'target/windows'
$vswhere = Join-Path ${env:ProgramFiles(x86)} 'Microsoft Visual Studio/Installer/vswhere.exe'
$requirements = @(
    'Microsoft.VisualStudio.Component.VC.Tools.x86.x64'
    'Microsoft.VisualStudio.Component.VC.CMake.Project'
    'Microsoft.VisualStudio.Component.VC.Llvm.Clang'
)
$installHelp = 'Install Visual Studio Build Tools with the x64 C++ build tools, C++ CMake tools, Clang for Windows, and a recent Windows SDK.'
if (!(Test-Path -LiteralPath $vswhere -PathType Leaf)) {
    throw $installHelp
}
$vsRoot = & $vswhere -latest -products '*' -requires @requirements -property installationPath
if ($LASTEXITCODE -ne 0 -or !$vsRoot) {
    throw $installHelp
}

Import-Module (Join-Path $vsRoot 'Common7/Tools/Microsoft.VisualStudio.DevShell.dll')
Enter-VsDevShell -VsInstallPath $vsRoot -SkipAutomaticLocation -DevCmdArguments '-arch=x64 -host_arch=x64'
$cmakeTools = Join-Path $vsRoot 'Common7/IDE/CommonExtensions/Microsoft/CMake'
$env:LAIKA_REAL_CMAKE = Join-Path $cmakeTools 'CMake/bin/cmake.exe'
$env:Path = "$(Join-Path $cmakeTools 'Ninja');$env:Path"
$env:CC_x86_64_pc_windows_msvc = Join-Path $vsRoot 'VC/Tools/Llvm/x64/bin/clang-cl.exe'
$env:CXX_x86_64_pc_windows_msvc = $env:CC_x86_64_pc_windows_msvc

if (!$env:WindowsSdkVerBinPath) {
    throw 'Install a Windows SDK that includes the x64 DirectX Shader Compiler.'
}
$sdkBin = Join-Path $env:WindowsSdkVerBinPath 'x64'
$shaderDlls = @('dxcompiler.dll', 'dxil.dll')
foreach ($dll in $shaderDlls) {
    if (!(Test-Path -LiteralPath (Join-Path $sdkBin $dll) -PathType Leaf)) {
        throw "The selected Windows SDK is missing $dll in $sdkBin."
    }
}
$dxc = (Get-Item -LiteralPath (Join-Path $sdkBin 'dxcompiler.dll')).VersionInfo
if ([version]::new($dxc.FileMajorPart, $dxc.FileMinorPart, $dxc.FileBuildPart) -lt [version]'1.8.2502') {
    throw "The selected Windows SDK contains DXC $($dxc.FileVersion). Laika needs DXC 1.8.2502 or newer."
}

# jpegxl-src passes the Visual Studio-specific -T ClangCL option even with Ninja.
# Select clang-cl through CC and CXX and drop that option before calling CMake.
$toolDir = New-Item -ItemType Directory -Force -Path (Join-Path $buildDir 'tools')
$adapterSource = Join-Path $toolDir.FullName 'cmake-ninja.rs'
$adapterExe = Join-Path $toolDir.FullName 'cmake-ninja.exe'
if (!(Test-Path -LiteralPath $adapterExe) -or
    (Get-Item -LiteralPath $adapterExe).LastWriteTimeUtc -lt (Get-Item -LiteralPath $PSCommandPath).LastWriteTimeUtc) {
    @'
use std::{env, ffi::OsStr, process::{self, Command}};

fn main() {
    let mut args = env::args_os().skip(1).peekable();
    let mut cmake = Command::new(env::var_os("LAIKA_REAL_CMAKE").expect("Visual Studio CMake path"));
    while let Some(arg) = args.next() {
        if arg == "-T" && args.peek().map(|value| value.as_os_str()) == Some(OsStr::new("ClangCL")) {
            args.next();
        } else {
            cmake.arg(arg);
        }
    }
    let status = cmake.status().expect("run Visual Studio CMake");
    process::exit(status.code().unwrap_or(1));
}
'@ | Set-Content -LiteralPath $adapterSource -Encoding ascii
    & rustc --target $target $adapterSource -o $adapterExe
    if ($LASTEXITCODE -ne 0) {
        throw "Could not build the CMake adapter (exit code $LASTEXITCODE)."
    }
}

$env:CMAKE = $adapterExe
$env:CMAKE_GENERATOR = 'Ninja'
$env:CARGO_PROFILE_DEV_DEBUG = '0'
Push-Location -LiteralPath $repoRoot
try {
    & cargo build --locked --bin laika --target $target --target-dir $buildDir
    if ($LASTEXITCODE -ne 0) {
        throw "Laika build failed (exit code $LASTEXITCODE)."
    }
} finally {
    Pop-Location
}

$binDir = Join-Path $buildDir "$target/debug"
foreach ($dll in $shaderDlls) {
    $source = Join-Path $sdkBin $dll
    $destination = Join-Path $binDir $dll
    if (!(Test-Path -LiteralPath $destination) -or
        (Get-FileHash -LiteralPath $source).Hash -ne (Get-FileHash -LiteralPath $destination).Hash) {
        Copy-Item -LiteralPath $source -Destination $destination -Force
    }
}

Start-Process -FilePath (Join-Path $binDir 'laika.exe') -WorkingDirectory $repoRoot -WindowStyle Normal
