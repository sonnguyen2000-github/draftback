param(
    [string]$Version = "",
    [string]$Arch = "",
    [string]$Target = "",
    [string]$OutDir = "dist",
    [switch]$SkipBuild
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
Set-Location $RepoRoot

if (-not $Version) {
    $CargoToml = Get-Content (Join-Path $RepoRoot "Cargo.toml") -Raw
    if ($CargoToml -match 'version\s*=\s*"([^"]+)"') {
        $Version = $Matches[1]
    } else {
        throw "Could not determine version from Cargo.toml"
    }
}

if (-not $Arch) {
    if ($env:PROCESSOR_ARCHITECTURE -eq "ARM64") {
        $Arch = "arm64"
    } else {
        $Arch = "x64"
    }
}

if (-not $SkipBuild) {
    Write-Host "[1/4] Building release binaries (draftback-win-daemon, draftback-win-ui, draftback-cli)..."
    if ($Target) {
        cargo build --release --target $Target -p draftback-win-daemon -p draftback-win-ui -p draftback-cli
    } else {
        cargo build --release -p draftback-win-daemon -p draftback-win-ui -p draftback-cli
    }
    if ($LASTEXITCODE -ne 0) {
        throw "cargo build --release failed with exit code $LASTEXITCODE"
    }
}

$TargetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $RepoRoot "target" }
$ReleaseDir = if ($Target) { Join-Path $TargetDir "$Target\release" } else { Join-Path $TargetDir "release" }

$OutRoot = if ([System.IO.Path]::IsPathRooted($OutDir)) { $OutDir } else { Join-Path $RepoRoot $OutDir }
$StageDir = Join-Path $OutRoot "stage-$Arch"
if (Test-Path $StageDir) {
    Remove-Item -Recurse -Force $StageDir
}
New-Item -ItemType Directory -Force -Path $StageDir | Out-Null

$Bins = @("draftback-daemon.exe", "draftback-ui.exe", "draftback.exe")
foreach ($b in $Bins) {
    $src = Join-Path $ReleaseDir $b
    if (-not (Test-Path $src)) {
        throw "Missing release binary: $src"
    }
    Copy-Item $src (Join-Path $StageDir $b)
}
Copy-Item (Join-Path $RepoRoot "LICENSE") (Join-Path $StageDir "LICENSE")
Copy-Item (Join-Path $RepoRoot "README.md") (Join-Path $StageDir "README.md")

function Invoke-OptionalSign([string]$FilePath) {
    if ($env:DRAFTBACK_WIN_SIGN_CMD) {
        Write-Host "Signing $FilePath..."
        $cmd = $env:DRAFTBACK_WIN_SIGN_CMD.Replace("{file}", $FilePath)
        cmd.exe /c $cmd
        if ($LASTEXITCODE -ne 0) {
            throw "Signing failed for $FilePath (exit $LASTEXITCODE)"
        }
    }
}

function Write-Sha256File([string]$FilePath) {
    $hash = (Get-FileHash -Path $FilePath -Algorithm SHA256).Hash.ToLowerInvariant()
    $name = [System.IO.Path]::GetFileName($FilePath)
    Set-Content -Path "$FilePath.sha256" -Value "$hash  $name" -Encoding ASCII
}

foreach ($b in $Bins) {
    Invoke-OptionalSign (Join-Path $StageDir $b)
}

Write-Host "[2/4] Creating Portable ZIP..."
$ZipName = "Draftback-v$Version-windows-$Arch-portable.zip"
$ZipPath = Join-Path $OutRoot $ZipName
if (Test-Path $ZipPath) { Remove-Item -Force $ZipPath }
Compress-Archive -Path "$StageDir\*" -DestinationPath $ZipPath -CompressionLevel Optimal
Write-Sha256File $ZipPath

Write-Host "[3/4] Building NSIS Installer..."
$MakeNsis = Get-Command makensis.exe -ErrorAction SilentlyContinue | Select-Object -ExpandProperty Source
if (-not $MakeNsis) {
    foreach ($candidate in @(
        "C:\NSIS\makensis.exe",
        "${env:ProgramFiles(x86)}\NSIS\makensis.exe",
        "${env:ProgramFiles}\NSIS\makensis.exe"
    )) {
        if (Test-Path $candidate) {
            $MakeNsis = $candidate
            break
        }
    }
}
if (-not $MakeNsis) {
    throw "makensis.exe not found. Install NSIS or add makensis.exe to PATH."
}

$SetupName = "Draftback-v$Version-windows-$Arch-setup.exe"
$SetupPath = Join-Path $OutRoot $SetupName
if (Test-Path $SetupPath) { Remove-Item -Force $SetupPath }

$NsiScript = Join-Path $RepoRoot "scripts\installer\draftback.nsi"
& $MakeNsis "/DVERSION=$Version" "/DARCH=$Arch" "/DSOURCE_DIR=$StageDir" "/DOUTFILE=$SetupPath" $NsiScript
if ($LASTEXITCODE -ne 0) {
    throw "makensis failed with exit code $LASTEXITCODE"
}

Invoke-OptionalSign $SetupPath
Write-Sha256File $SetupPath

Write-Host "[4/4] Done! Artifacts in $OutRoot :"
Get-ChildItem $OutRoot -Filter "Draftback-v$Version-windows-$Arch-*" | Select-Object Name, Length | Format-Table -AutoSize
