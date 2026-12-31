
$ErrorActionPreference = 'Stop'

$dest = if ($env:BUNDLE_DEST) { $env:BUNDLE_DEST } else { 'desktop\src-tauri' }
New-Item -ItemType Directory -Path $dest -Force | Out-Null
$mcpServersDir = if ($env:BUNDLE_MCP_SERVERS_DIR) { $env:BUNDLE_MCP_SERVERS_DIR } else { 'mcp-servers' }
$containersDir = if ($env:BUNDLE_CONTAINERS_DIR) { $env:BUNDLE_CONTAINERS_DIR } else { 'containers' }
if (-not (Test-Path -Path $mcpServersDir -PathType Container)) {
    [Console]::Error.WriteLine("ERROR: mcp-servers tree not found at $mcpServersDir (BUNDLE_MCP_SERVERS_DIR).")
    exit 1
}
if (-not (Test-Path -Path $containersDir -PathType Container)) {
    [Console]::Error.WriteLine("ERROR: containers tree not found at $containersDir (BUNDLE_CONTAINERS_DIR).")
    exit 1
}

$lockDir = "$dest\.bundle.lock"
$wasmPkgDir = if ($env:BUNDLE_WASM_PKG_DIR) { $env:BUNDLE_WASM_PKG_DIR } else { 'mcp-servers/policies/wasm-pkg' }
$wasmParentDir = Split-Path -Parent $wasmPkgDir
if (-not $wasmParentDir) { $wasmParentDir = '.' }
$wasmLockDir = Join-Path $wasmParentDir '.wasm-build.lock'
New-Item -ItemType Directory -Path $wasmParentDir -Force | Out-Null

function Test-LockHolderDead {
    param([string]$dir)
    $holder = (Get-Content "$dir\pid" -ErrorAction SilentlyContinue | Select-Object -First 1)
    if (-not $holder) { return $false }  
    try {
        $null = Get-Process -Id ([int]$holder) -ErrorAction Stop
        return $false                      
    } catch [Microsoft.PowerShell.Commands.ProcessCommandException] {
        return $true                       
    } catch {
        return $false                      
    }
}

$heldLocks = [System.Collections.Generic.List[string]]::new()

function Acquire-Lock {
    param([string]$dir)
    while ($true) {
        try {
            New-Item -ItemType Directory -Path $dir -ErrorAction Stop | Out-Null
            break
        } catch {
            if (Test-LockHolderDead $dir) {
                Remove-Item -Recurse -Force $dir -ErrorAction SilentlyContinue
                continue
            }
            Start-Sleep -Milliseconds 300
        }
    }
    $heldLocks.Add($dir)
    "$PID" | Out-File -FilePath "$dir\pid" -Encoding ascii
    return $true
}

try {
Acquire-Lock $lockDir | Out-Null
Acquire-Lock $wasmLockDir | Out-Null

Remove-Item -Recurse -Force "$dest\build-context","$dest\mcp-os" -ErrorAction SilentlyContinue

bash 'crates/pii-engine-wasm/build-wasm.sh' $wasmPkgDir
if ($LASTEXITCODE -ne 0) {
    [Console]::Error.WriteLine('ERROR: failed to build the PII engine wasm artifact (crates/pii-engine-wasm).')
    [Console]::Error.WriteLine("Install the toolchain with 'make setup-dev' (rustup target wasm32-unknown-unknown + wasm-pack) and retry.")
    exit 1
}
$wasmArtifacts = Get-ChildItem -Path $wasmPkgDir -Filter '*_bg.wasm' -File -ErrorAction SilentlyContinue
if ((-not $wasmArtifacts) -or ($wasmArtifacts | Where-Object { $_.Length -eq 0 })) {
    [Console]::Error.WriteLine("ERROR: PII engine wasm artifact missing or empty in $wasmPkgDir after build (expected *_bg.wasm).")
    exit 1
}


function Copy-Tree {
    param([string]$src, [string]$destDir)
    New-Item -ItemType Directory -Path $destDir -Force | Out-Null
    foreach ($item in Get-ChildItem -LiteralPath $src -Force) {
        $isLink = [bool]($item.Attributes -band [System.IO.FileAttributes]::ReparsePoint)
        if (($item.PSIsContainer -or $isLink) -and $item.Name -in 'target', 'dist', 'node_modules') { continue }
        if ($item.PSIsContainer) {
            Copy-Tree $item.FullName (Join-Path $destDir $item.Name)
        } else {
            Copy-Item -LiteralPath $item.FullName -Destination $destDir
        }
    }
}

Copy-Tree $containersDir "$dest\build-context\containers"

Copy-Tree crates\access-policy "$dest\build-context\containers\crates\access-policy"
Copy-Tree crates\pii-engine "$dest\build-context\containers\crates\pii-engine"
Copy-Tree crates\speedwave-crypto "$dest\build-context\containers\crates\speedwave-crypto"
Copy-Tree crates\claude-code-adapter "$dest\build-context\containers\crates\claude-code-adapter"
Copy-Tree crates\harness-protocol "$dest\build-context\containers\crates\harness-protocol"
Copy-Tree crates\speedwave-runtime\harnesses\claude-code\container "$dest\build-context\containers\crates\speedwave-runtime\harnesses\claude-code\container"
Copy-Tree crates\opencode-adapter "$dest\build-context\containers\crates\opencode-adapter"
Copy-Tree crates\speedwave-runtime\harnesses\opencode\container "$dest\build-context\containers\crates\speedwave-runtime\harnesses\opencode\container"

New-Item -ItemType Directory -Path "$dest\build-context\containers\mcp-servers\policies" -Force | Out-Null
Copy-Item "$mcpServersDir\policies\rules.yaml" "$dest\build-context\containers\mcp-servers\policies\rules.yaml"

$utf8NoBom = [System.Text.UTF8Encoding]::new($false)
Get-ChildItem -Path "$dest\build-context\containers" -Recurse -Include '*.sh' -File |
    ForEach-Object {
        $content = [System.IO.File]::ReadAllText($_.FullName, $utf8NoBom)
        if ($content.Contains("`r")) {
            [System.IO.File]::WriteAllText($_.FullName, $content.Replace("`r", ""), $utf8NoBom)
        }
    }

New-Item -ItemType Directory -Path "$dest\build-context\mcp-servers" -Force | Out-Null
Copy-Item "$mcpServersDir\tsconfig.base.json","$mcpServersDir\package.json","$mcpServersDir\package-lock.json" "$dest\build-context\mcp-servers\"

$services = @('shared','policies','hub','slack','sharepoint','redmine','gitlab','github','atlassian','office','playwright','context7')

foreach ($svc in $services) {
    $svcSrc = "$mcpServersDir\$svc"
    $svcDest = "$dest\build-context\mcp-servers\$svc"
    New-Item -ItemType Directory -Path $svcDest -Force | Out-Null
    Copy-Item "$svcSrc\package.json" "$svcDest\"
    if (Test-Path "$svcSrc\package-lock.json") {
        Copy-Item "$svcSrc\package-lock.json" "$svcDest\"
    }
    if (Test-Path "$svcSrc\src") {
        Copy-Item -Recurse "$svcSrc\src" "$svcDest\src"
    }
    if (Test-Path "$svcSrc\tsconfig.json") {
        Copy-Item "$svcSrc\tsconfig.json" "$svcDest\"
    }
    if (Test-Path "$svcSrc\templates") {
        Copy-Item -Recurse "$svcSrc\templates" "$svcDest\templates"
    }
    if ($svc -eq 'policies') {
        New-Item -ItemType Directory -Path "$svcDest\wasm-pkg" -Force | Out-Null
        Copy-Item -Recurse "$wasmPkgDir\*" "$svcDest\wasm-pkg\" -Force
    }
    if (Test-Path "$svcSrc\scripts") {
        New-Item -ItemType Directory -Path "$svcDest\scripts" -Force | Out-Null
        Get-ChildItem -Path "$svcSrc\scripts" -File | Where-Object { $_.Name -notlike 'test_*.py' } |
            ForEach-Object { Copy-Item $_.FullName "$svcDest\scripts\" }
    }
    if (Test-Path "$svcSrc\requirements.txt") {
        Copy-Item "$svcSrc\requirements.txt" "$svcDest\"
    }
    foreach ($f in @('Dockerfile','Containerfile')) {
        if (Test-Path "$svcSrc\$f") {
            Copy-Item "$svcSrc\$f" "$svcDest\"
        }
    }
}

foreach ($staged in @("$dest\build-context\containers", "$dest\build-context\mcp-servers")) {
    $treeDir = (Resolve-Path -LiteralPath $staged).ProviderPath
    [string[]]$shipped = @(Get-ChildItem -LiteralPath $treeDir -Recurse -Force |
        Where-Object { -not $_.PSIsContainer } |
        ForEach-Object { $_.FullName.Substring($treeDir.Length + 1).Replace('\', '/') } |
        Where-Object { $_ -ne '.speedwave-shipped-files' })
    [Array]::Sort($shipped, [System.StringComparer]::Ordinal)
    [System.IO.File]::WriteAllText((Join-Path $treeDir '.speedwave-shipped-files'), (($shipped -join "`n") + "`n"), $utf8NoBom)
}


function Stage-Host-Worker {
    param([string]$worker, [string]$bundle)
    $installDir = "$dest\$bundle\.npm-ci"
    New-Item -ItemType Directory -Path "$dest\$bundle\$worker","$dest\$bundle\shared","$installDir\shared" -Force | Out-Null
    Copy-Item -Recurse "$mcpServersDir\$worker\dist" "$dest\$bundle\$worker\dist"
    Copy-Item -Recurse "$mcpServersDir\shared\dist" "$dest\$bundle\shared\dist"
    Copy-Item "$mcpServersDir\shared\package.json" "$dest\$bundle\shared\"
    Copy-Item "$mcpServersDir\package.json","$mcpServersDir\package-lock.json" "$installDir\"
    Copy-Item "$mcpServersDir\shared\package.json" "$installDir\shared\"
    Push-Location $installDir
    npm ci --omit=dev --ignore-scripts --workspace=shared
    $npmExit = $LASTEXITCODE
    Pop-Location
    if ($npmExit -ne 0) { throw "npm ci --omit=dev --workspace=shared failed in $installDir" }
    Remove-Item -Recurse -Force "$installDir\node_modules\@speedwave"
    Move-Item "$installDir\node_modules" "$dest\$bundle\shared\node_modules"
    Copy-Item "$installDir\package-lock.json" "$dest\$bundle\shared\package-lock.json"
    Remove-Item -Recurse -Force $installDir
    New-Item -ItemType Directory -Path "$dest\$bundle\$worker\node_modules\@speedwave" -Force | Out-Null
    Copy-Item -Recurse "$dest\$bundle\shared" "$dest\$bundle\$worker\node_modules\@speedwave\mcp-shared"
}

Stage-Host-Worker -worker os -bundle mcp-os

Write-Host "Build context bundled into $dest"

} finally {
    if ($heldLocks.Count -gt 0) { Remove-Item -Recurse -Force $heldLocks -ErrorAction SilentlyContinue }
}
