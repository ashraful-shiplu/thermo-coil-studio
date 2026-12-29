# Prepares the current PowerShell session to build the workspace for
# x86_64-pc-windows-gnu with only rustup's bundled GNU linker (no MinGW-w64
# assembler). Dot-source it from the repository root before running cargo:
#
#     . .\tools\windows-gnu-env.ps1
#
# It builds a dlltool stand-in that writes import libraries with lld-link and
# links every binary with LLD. GNU ld 2.44 misplaces the import descriptors of
# those libraries, which made binaries crash at startup with 0xC0000005.
# Hosts with a complete MinGW-w64 toolchain do not need this script.

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$cargoBin = Join-Path $env:USERPROFILE '.cargo\bin'
if (Test-Path -LiteralPath $cargoBin) { $env:PATH = "$cargoBin;$env:PATH" }

$sysroot = (& rustc --print sysroot).Trim()
$host_ = ((& rustc -vV) | Select-String '^host: ').Line.Substring(6).Trim()
if ($host_ -ne 'x86_64-pc-windows-gnu') { throw "This script is for x86_64-pc-windows-gnu; rustc host is $host_." }
$rustBin = Join-Path $sysroot 'lib\rustlib\x86_64-pc-windows-gnu\bin'
$lldLink = Join-Path $rustBin 'gcc-ld\lld-link.exe'
$rustLld = Join-Path $rustBin 'rust-lld.exe'
foreach ($tool in @($lldLink, $rustLld)) {
    if (!(Test-Path -LiteralPath $tool -PathType Leaf)) { throw "Missing $tool. Reinstall the rustup GNU toolchain." }
}

$toolchain = Join-Path $repo 'target\toolchain'
$lldDir = Join-Path $toolchain 'lld'
New-Item -ItemType Directory -Force -Path $lldDir | Out-Null

$shim = Join-Path $toolchain 'dlltool.exe'
$shimSource = Join-Path $PSScriptRoot 'dlltool-shim.rs'
if (!(Test-Path -LiteralPath $shim) -or (Get-Item $shimSource).LastWriteTime -gt (Get-Item $shim).LastWriteTime) {
    & rustc --edition 2024 -O $shimSource -o $shim
    if ($LASTEXITCODE) { throw 'Cannot build the dlltool shim.' }
}

# gcc runs the program named `ld` from its -B directory. rust-lld picks its
# GNU (MinGW) flavor from that name.
$ld = Join-Path $lldDir 'ld.exe'
if (!(Test-Path -LiteralPath $ld) -or (Get-Item $rustLld).LastWriteTime -gt (Get-Item $ld).LastWriteTime) {
    Copy-Item -LiteralPath $rustLld -Destination $ld -Force
}

$env:PATH = "$toolchain;$env:PATH"
$env:THERMOCOIL_LLD_LINK = $lldLink
# The libraries name their source files in error messages. Without the folders
# of this computer in them, the programs can be passed on. The separator allows
# spaces in the paths.
$cargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE '.cargo' }
$env:CARGO_ENCODED_RUSTFLAGS = @(
    "-Clink-arg=-B$lldDir\"
    "--remap-path-prefix=$cargoHome=cargo"
    "--remap-path-prefix=$repo=thermocoil"
) -join [char]0x1f
Write-Host "Windows GNU build environment ready: dlltool shim and LLD linker from $toolchain."

# Native CoolProp for the CLI, desktop and the ignored native tests. The folder
# must hold libCoolProp.dll together with libstdc++-6, libgcc_s_seh-1 and
# libwinpthread-1; without them Windows fails the load with error 126.
$coolprop = Join-Path $repo 'native\coolprop\libCoolProp.dll'
if (!$env:THERMOCOIL_COOLPROP -and (Test-Path -LiteralPath $coolprop -PathType Leaf)) {
    $env:THERMOCOIL_COOLPROP = $coolprop
    Write-Host "CoolProp: $coolprop"
}
