param(
    [Parameter(Mandatory = $true)][string]$PackageRoot,
    [Parameter(Mandatory = $true)][string]$Destination
)
$ErrorActionPreference = 'Stop'
$source = Join-Path $PackageRoot 'skill\geod-agent\SKILL.md'
if (-not (Test-Path -LiteralPath $source)) { throw 'GeoD Agent Skill is missing from the package.' }
$target = [System.IO.Path]::GetFullPath($Destination)
$skillFile = Join-Path $target 'SKILL.md'
function Normalize-GeoDSkill([string]$Content) { return ($Content -replace "`r`n", "`n").TrimEnd() }
$incoming = Get-Content -LiteralPath $source -Raw
if (Test-Path -LiteralPath $target) {
    if (-not (Test-Path -LiteralPath $skillFile)) { throw "A different geod-agent directory already exists: $target" }
    $current = Get-Content -LiteralPath $skillFile -Raw
    if ((Normalize-GeoDSkill $current) -ne (Normalize-GeoDSkill $incoming)) {
        $known = @('geod-agent-0.1.0.md', 'geod-agent-0.1.2.md', 'geod-agent-0.1.3.md')
        $knownHashes = @('a9d82b3fc0cc6edaf833effee3428640310ef3b8b4a3dcf1ae5a938259c61395', '5ae0b27b5e8a2c035bfcd6e0c221cea5eb4b5174ff02f78157dbc05702044458', '25af2b565fe8edef2e67a11c2f2399d0271bc3f14dac0d3c4f2a06edc88487fd', '7611ad86587d5c5ced5c7748f584ad8876453801d944dd72d84d666f75dfaec4', '4cdfeda3af03d79ce7aa43370097369004fb24d48fa3290e991acd5b9f4fe9c7')
        $sha = [System.Security.Cryptography.SHA256]::Create()
        try {
            $bytes = [System.Text.Encoding]::UTF8.GetBytes((Normalize-GeoDSkill $current))
            $digest = [System.BitConverter]::ToString($sha.ComputeHash($bytes)).Replace('-', '').ToLowerInvariant()
        } finally { $sha.Dispose() }
        $isPrevious = $knownHashes -contains $digest
        foreach ($name in $known) {
            $previous = Get-Content -LiteralPath (Join-Path $PackageRoot "scripts\$name") -Raw
            if ((Normalize-GeoDSkill $current) -eq (Normalize-GeoDSkill $previous)) { $isPrevious = $true; break }
        }
        if (-not $isPrevious) { throw "A modified geod-agent Skill already exists: $skillFile" }
        $backup = $skillFile + '.backup-' + (Get-Date -Format 'yyyyMMdd-HHmmss')
        Copy-Item -LiteralPath $skillFile -Destination $backup
        $utf8 = New-Object System.Text.UTF8Encoding($false)
        [System.IO.File]::WriteAllText($skillFile, $incoming, $utf8)
    }
} else {
    New-Item -ItemType Directory -Path $target -Force | Out-Null
    Copy-Item -LiteralPath $source -Destination $skillFile
}
if ((Normalize-GeoDSkill (Get-Content -LiteralPath $skillFile -Raw)) -ne (Normalize-GeoDSkill $incoming)) { throw 'GeoD Agent Skill verification failed.' }
@{ ok = $true; skill = $skillFile } | ConvertTo-Json -Compress
