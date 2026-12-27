# Shared by the Windows builder and package checks. No build or install on import.
function Resolve-AirglowPackageVersion {
    param([string]$RepoRoot, [string]$RequestedVersion)
    $cargo = Get-Content -Raw -LiteralPath (Join-Path $RepoRoot 'Cargo.toml')
    $section = [regex]::Match($cargo, '(?ms)^\[workspace\.package\][^\r\n]*\r?\n(.*?)(?=^\[|\z)')
    $versions = [regex]::Matches($section.Groups[1].Value, '(?m)^[ \t]*version\s*=\s*"([0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z]+(?:\.[0-9A-Za-z]+)*)?)"[ \t]*(?:#.*)?\r?$')
    if ($versions.Count -ne 1) { throw 'Expected one supported [workspace.package] version in Cargo.toml.' }
    $version = $versions[0].Groups[1].Value
    if ($RequestedVersion -and $RequestedVersion -cne $version) {
        throw "Version $RequestedVersion does not match workspace version $version in Cargo.toml."
    }
    return $version
}

function Get-AirglowPublicGuides {
    param([string]$RepoRoot)
    $docs = Get-Item -LiteralPath (Join-Path $RepoRoot 'docs')
    $list = Get-Item -LiteralPath (Join-Path $RepoRoot 'installer/public-guides.txt')
    if ($docs.LinkType -or $list.LinkType) { throw 'Redirected documentation path.' }
    $seen = @{}
    foreach ($name in (Get-Content -LiteralPath $list.FullName -Encoding ASCII)) {
        if ($name -cnotmatch '^[A-Z][A-Z0-9_]*\.md$' -or $seen.ContainsKey($name)) {
            throw 'Invalid or duplicate public guide name.'
        }
        $file = Get-Item -LiteralPath (Join-Path $docs.FullName $name)
        if ($file.PSIsContainer -or $file.LinkType -or !$file.Length -or $file.Name -cne $name) {
            throw "Expected a regular public guide at docs/$name."
        }
        $seen[$name] = $true
        $file
    }
    if (!$seen.Count) { throw 'Missing public guides.' }
}
