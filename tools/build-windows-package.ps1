# Builds the Windows installer and the portable archive from the two release
# programs. Build them first: cargo build --locked --release --workspace --bins
[CmdletBinding()]
param(
    [string]$ReleaseBinDir,
    [string]$OutputDir,
    [string]$IsccPath,
    [string]$CoolPropRuntimeDir
)

$ErrorActionPreference = 'Stop'
if ([Environment]::OSVersion.Platform -ne [PlatformID]::Win32NT) { throw 'Build the Windows package on Windows.' }
Add-Type -AssemblyName System.IO.Compression, System.IO.Compression.FileSystem

$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
if (!$ReleaseBinDir) { $ReleaseBinDir = Join-Path $repo 'target/release' }
if (!$IsccPath) { $IsccPath = (Get-Command ISCC.exe -ErrorAction SilentlyContinue).Source }
if (!$IsccPath) { throw 'Specify the absolute path to Inno Setup via -IsccPath.' }
$compiler = (Resolve-Path -LiteralPath $IsccPath).Path
$binaries = @('thermocoil-studio.exe', 'thermocoil.exe')
foreach ($binary in $binaries) {
    if (!(Test-Path -LiteralPath (Join-Path $ReleaseBinDir $binary) -PathType Leaf)) {
        throw "Missing release binary $binary in $ReleaseBinDir. Build the release workspace first."
    }
}
if ($CoolPropRuntimeDir) {
    $CoolPropRuntimeDir = (Resolve-Path -LiteralPath $CoolPropRuntimeDir).Path
    $coolpropDll = @('CoolProp.dll', 'libCoolProp.dll') | Where-Object {
        Test-Path -LiteralPath (Join-Path $CoolPropRuntimeDir $_) -PathType Leaf
    }
    if (@($coolpropDll).Count -ne 1 -or !(Test-Path -LiteralPath (Join-Path $CoolPropRuntimeDir 'licenses') -PathType Container)) {
        throw 'The CoolProp runtime directory must contain one CoolProp DLL and its licenses directory.'
    }
}

$manifest = Get-Content -LiteralPath (Join-Path $repo 'Cargo.toml') -Raw
$releaseVersion = [regex]::Match($manifest, '(?m)^version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+)"\s*$').Groups[1].Value
if (!$releaseVersion) { throw 'Cannot read the workspace release version.' }
if (!$OutputDir) { $OutputDir = Join-Path $repo "target/windows-$releaseVersion" }
$output = (New-Item -ItemType Directory -Force -Path $OutputDir).FullName
$stage = (New-Item -ItemType Directory -Path (Join-Path $output ('.staging-' + [Guid]::NewGuid()))).FullName
$payload = (New-Item -ItemType Directory -Path (Join-Path $stage 'ThermoCoil Studio')).FullName

try {
    foreach ($binary in $binaries) {
        Copy-Item -LiteralPath (Join-Path $ReleaseBinDir $binary) -Destination $payload
    }
    foreach ($folder in @('docs', 'examples')) {
        Copy-Item -LiteralPath (Join-Path $repo $folder) -Destination $payload -Recurse
    }
    if ($CoolPropRuntimeDir) {
        $runtime = New-Item -ItemType Directory -Path (Join-Path $payload 'runtime/coolprop') -Force
        Get-ChildItem -LiteralPath $CoolPropRuntimeDir -File -Filter '*.dll' | Copy-Item -Destination $runtime.FullName
        Copy-Item -LiteralPath (Join-Path $CoolPropRuntimeDir 'licenses') -Destination $runtime.FullName -Recurse
    }
    foreach ($file in @('README.md', 'CHANGELOG.md', 'LICENSE', 'NOTICE', 'THIRD-PARTY-NOTICES.md')) {
        Copy-Item -LiteralPath (Join-Path $repo $file) -Destination $payload
    }
    & (Join-Path $PSScriptRoot 'collect-licenses.ps1') -OutFile (Join-Path $payload 'THIRD-PARTY-LICENSES.txt')

    # Zip entries cannot hold dates before 1980. Runtime archives often carry the
    # Unix epoch, so clamp the staged copies only.
    $zipEpoch = [datetime]::new(1980, 1, 2, 0, 0, 0, [DateTimeKind]::Local)
    Get-ChildItem -LiteralPath $payload -Recurse -File | Where-Object { $_.LastWriteTime -lt $zipEpoch } | ForEach-Object { $_.LastWriteTime = $zipEpoch }

    $base = "ThermoCoil-Studio-$releaseVersion-x64"
    & $compiler "/DPayload=$payload" "/DVersion=$releaseVersion" "/O$output" (Join-Path $PSScriptRoot 'windows-installer.iss')
    if ($LASTEXITCODE) { throw "Inno Setup returned $LASTEXITCODE." }
    $installer = Join-Path $output "$base-Setup.exe"
    $portable = Join-Path $output "$base-Portable.zip"
    # Write entries with forward slashes under the top "ThermoCoil Studio" folder.
    # Windows PowerShell's Compress-Archive 1.0 writes backslashes instead.
    if (Test-Path -LiteralPath $portable) { Remove-Item -LiteralPath $portable -Force }
    $zip = [System.IO.Compression.ZipFile]::Open($portable, [System.IO.Compression.ZipArchiveMode]::Create)
    try {
        $root = Split-Path -Parent $payload
        foreach ($file in Get-ChildItem -LiteralPath $payload -Recurse -File) {
            $entry = $file.FullName.Substring($root.Length + 1).Replace('\', '/')
            [void][System.IO.Compression.ZipFileExtensions]::CreateEntryFromFile($zip, $file.FullName, $entry, [System.IO.Compression.CompressionLevel]::Optimal)
        }
    } finally {
        $zip.Dispose()
    }
    $hashes = foreach ($item in @($installer, $portable)) {
        $entry = Get-FileHash -LiteralPath $item -Algorithm SHA256
        "$($entry.Hash.ToLowerInvariant())  $(Split-Path -Leaf $entry.Path)"
    }
    $hashes | Set-Content -LiteralPath (Join-Path $output "$base-SHA256.txt") -Encoding ascii
    Get-Item -LiteralPath @($installer, $portable)
} finally {
    $resolved = (Resolve-Path -LiteralPath $stage).Path
    if ((Split-Path -Parent $resolved) -eq $output -and (Split-Path -Leaf $resolved).StartsWith('.staging-')) {
        Remove-Item -LiteralPath $resolved -Recurse -Force
    }
}
