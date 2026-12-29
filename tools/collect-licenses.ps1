# Writes the licenses of all libraries that are linked into the desktop and the
# command-line program to one text file. The texts come from the crates that
# cargo has downloaded, so run it after a build.
[CmdletBinding()]
param([Parameter(Mandatory)][string]$OutFile)

$ErrorActionPreference = 'Stop'
$repo = (Resolve-Path (Join-Path $PSScriptRoot '..')).Path
$platform = ((& rustc -vV) | Select-String '^host: ').Line.Substring(6).Trim()
$encoding = [Console]::OutputEncoding
try {
    [Console]::OutputEncoding = New-Object Text.UTF8Encoding($false)
    $json = & cargo metadata --format-version 1 --locked --filter-platform $platform --manifest-path (Join-Path $repo 'Cargo.toml')
    if ($LASTEXITCODE) { throw "cargo metadata returned $LASTEXITCODE." }
} finally {
    [Console]::OutputEncoding = $encoding
}
$metadata = ($json | Out-String) | ConvertFrom-Json
$packages = @{}
$nodes = @{}
foreach ($package in $metadata.packages) { $packages[$package.id] = $package }
foreach ($node in $metadata.resolve.nodes) { $nodes[$node.id] = $node }

# Follow the normal dependencies of both programs. Build scripts and test
# libraries do not end up in them.
$linked = @{}
$open = New-Object Collections.Queue
$metadata.packages | Where-Object { $_.name -in 'thermocoil-ui', 'thermocoil-cli' } | ForEach-Object { $open.Enqueue($_.id) }
while ($open.Count) {
    $id = $open.Dequeue()
    if ($linked.ContainsKey($id)) { continue }
    $linked[$id] = $packages[$id]
    foreach ($dependency in $nodes[$id].deps) {
        if (@($dependency.dep_kinds | Where-Object { $null -eq $_.kind }).Count) { $open.Enqueue($dependency.pkg) }
    }
}
$libraries = @($linked.Values | Where-Object { $_.source } | Sort-Object name, version)

# Equal texts are written once, with the libraries that use them.
$texts = [ordered]@{}
$bare = @()
foreach ($library in $libraries) {
    $label = "$($library.name) $($library.version)"
    $folder = Split-Path -Parent $library.manifest_path
    $files = @(Get-ChildItem -LiteralPath $folder -Recurse -File | Where-Object {
            $_.Length -lt 100KB -and $_.Extension -in '', '.txt', '.md', '.html', '.mit', '.apache' -and (
                $_.Name -match '^(un)?licen[sc]e|^(copying|copyright|notices?)\b|^(OFL|UFL)\b|licen[sc]e\.txt$' -or
                ($_.Extension -eq '.txt' -and (Test-Path -LiteralPath ([IO.Path]::ChangeExtension($_.FullName, '.ttf')))))
        } | Sort-Object FullName)
    if (!$files.Count) { $bare += $label }
    foreach ($file in $files) {
        $text = [IO.File]::ReadAllText($file.FullName).Replace("`r`n", "`n").Trim()
        if (!$text) { continue }
        if (!$texts.Contains($text)) { $texts[$text] = New-Object Collections.Generic.List[string] }
        if (!$texts[$text].Contains($label)) { $texts[$text].Add($label) }
    }
}

$rule = '=' * 78
$out = New-Object Text.StringBuilder
[void]$out.Append("Licenses of the libraries in ThermoCoil Studio`n`n")
[void]$out.Append("The programs contain $($libraries.Count) libraries. Their licenses are listed first, and the texts`nfollow. ThermoCoil Studio itself is under the Apache License 2.0, see LICENSE.`n`n$rule`n`n")
foreach ($library in $libraries) {
    [void]$out.Append(("{0,-40} {1}`n" -f "$($library.name) $($library.version)", $library.license))
    if ($library.repository) { [void]$out.Append("    $($library.repository)`n") }
}
if ($bare.Count) {
    [void]$out.Append("`nThese libraries name their license but come without its text. Where the Apache`nLicense 2.0 is one of the choices, it applies here, and LICENSE has its text:`n")
    foreach ($label in $bare) { [void]$out.Append("    $label`n") }
}
foreach ($entry in $texts.GetEnumerator()) {
    [void]$out.Append("`n$rule`n$($entry.Value -join ', ')`n$rule`n`n$($entry.Key)`n")
}
[IO.File]::WriteAllText($OutFile, $out.ToString(), (New-Object Text.UTF8Encoding($false)))
Write-Host "$($libraries.Count) libraries, $($texts.Count) license texts: $OutFile"
