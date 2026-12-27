param(
    [int]$ApiLevel = 26,
    [switch]$ForceRebuildOpus,
    [switch]$GenerateKotlinBindings
)

$ErrorActionPreference = "Stop"

$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path
$TargetAbi = "arm64-v8a"
$RustTarget = "aarch64-linux-android"

# 1. Resolve Android NDK
$NdkHome = $env:ANDROID_NDK_HOME
if (-not $NdkHome) { $NdkHome = $env:ANDROID_NDK_ROOT }
if (-not $NdkHome -and $env:LOCALAPPDATA) {
    $NdkRoot = Join-Path $env:LOCALAPPDATA "Android\Sdk\ndk"
    if (Test-Path $NdkRoot) {
        $NdkHome = Get-ChildItem -Directory $NdkRoot |
            Sort-Object Name -Descending |
            Select-Object -First 1 -ExpandProperty FullName
    }
}
if (-not $NdkHome -or -not (Test-Path $NdkHome)) {
    throw "Android NDK not found. Set ANDROID_NDK_HOME or install NDK via Android Studio."
}
$ToolchainFile = Join-Path $NdkHome "build\cmake\android.toolchain.cmake"
if (-not (Test-Path $ToolchainFile)) {
    throw "NDK toolchain file not found at $ToolchainFile"
}
$env:ANDROID_NDK_HOME = $NdkHome
Write-Host "Using Android NDK: $NdkHome"

# 2. Resolve CMake and Ninja
$CmakeExe = (Get-Command cmake -ErrorAction SilentlyContinue).Source
$NinjaExe = (Get-Command ninja -ErrorAction SilentlyContinue).Source
if ($env:LOCALAPPDATA) {
    $SdkCmakeRoot = Join-Path $env:LOCALAPPDATA "Android\Sdk\cmake"
    if (Test-Path $SdkCmakeRoot) {
        $LatestCmakeBin = Get-ChildItem -Directory $SdkCmakeRoot |
            Sort-Object Name -Descending |
            Select-Object -First 1 |
            ForEach-Object { Join-Path $_.FullName "bin" }
        if ($LatestCmakeBin) {
            if (-not $CmakeExe -and (Test-Path (Join-Path $LatestCmakeBin "cmake.exe"))) {
                $CmakeExe = Join-Path $LatestCmakeBin "cmake.exe"
            }
            if (-not $NinjaExe -and (Test-Path (Join-Path $LatestCmakeBin "ninja.exe"))) {
                $NinjaExe = Join-Path $LatestCmakeBin "ninja.exe"
            }
        }
    }
}
if (-not $CmakeExe) { throw "cmake not found." }
if (-not $NinjaExe) { throw "ninja not found. Install CMake via Android SDK Manager." }
Write-Host "Using CMake: $CmakeExe"
Write-Host "Using Ninja: $NinjaExe"

# 3. Locate vendored libopus C sources inside cargo registry (audiopus_sys-*)
$CargoHome = if ($env:CARGO_HOME) { $env:CARGO_HOME } else { Join-Path $env:USERPROFILE ".cargo" }
$OpusSrcDir = Get-ChildItem -Path (Join-Path $CargoHome "registry\src") -Recurse -Depth 2 -Directory -Filter "audiopus_sys-*" -ErrorAction SilentlyContinue |
    Sort-Object Name -Descending |
    Select-Object -First 1 |
    ForEach-Object { Join-Path $_.FullName "opus" }
if (-not $OpusSrcDir -or -not (Test-Path (Join-Path $OpusSrcDir "opus_sources.mk"))) {
    throw "Could not locate audiopus_sys vendored opus sources under $CargoHome\registry\src. Run 'cargo fetch' first."
}
Write-Host "Using vendored Opus source: $OpusSrcDir"

# 4. Build static libopus.a for arm64-v8a
$OpusBuildDir = Join-Path $RepoRoot "target\android-deps\opus-build-$TargetAbi"
$OpusLibDir = Join-Path $RepoRoot "target\android-deps\$TargetAbi"
$LibOpusPath = Join-Path $OpusLibDir "libopus.a"

if ($ForceRebuildOpus -or -not (Test-Path $LibOpusPath)) {
    New-Item -ItemType Directory -Force -Path $OpusBuildDir | Out-Null
    New-Item -ItemType Directory -Force -Path $OpusLibDir | Out-Null

    function Get-MkSources {
        param([string]$MkPath, [string[]]$VarNames)
        $lines = Get-Content $MkPath
        $currentVar = $null
        $files = New-Object System.Collections.Generic.List[string]
        foreach ($raw in $lines) {
            $line = $raw.Trim()
            if ($line -match '^([A-Z0-9_]+)\s*=\s*(.*)$') {
                $currentVar = $matches[1]
                $rest = $matches[2].TrimEnd('\').Trim()
                if ($rest -and ($VarNames -contains $currentVar)) {
                    foreach ($tok in ($rest -split '\s+')) {
                        if ($tok.EndsWith('.c')) { $files.Add($tok) }
                    }
                }
                if (-not $raw.TrimEnd().EndsWith('\')) { $currentVar = $null }
            } elseif ($currentVar -and ($VarNames -contains $currentVar)) {
                $rest = $line.TrimEnd('\').Trim()
                if ($rest) {
                    foreach ($tok in ($rest -split '\s+')) {
                        if ($tok.EndsWith('.c')) { $files.Add($tok) }
                    }
                }
                if (-not $raw.TrimEnd().EndsWith('\')) { $currentVar = $null }
            } elseif (-not $raw.TrimEnd().EndsWith('\')) {
                $currentVar = $null
            }
        }
        return $files
    }

    $Sources = @()
    $Sources += Get-MkSources (Join-Path $OpusSrcDir "opus_sources.mk") @("OPUS_SOURCES", "OPUS_SOURCES_FLOAT")
    $Sources += Get-MkSources (Join-Path $OpusSrcDir "celt_sources.mk") @("CELT_SOURCES")
    $Sources += Get-MkSources (Join-Path $OpusSrcDir "silk_sources.mk") @("SILK_SOURCES", "SILK_SOURCES_FLOAT")

    $OpusSrcCMake = $OpusSrcDir.Replace('\', '/')
    $SourceEntries = ($Sources | ForEach-Object { "    `"$OpusSrcCMake/$_`"" }) -join "`n"

    $CMakeLists = @"
cmake_minimum_required(VERSION 3.18)
project(opus_android C)

add_library(opus STATIC
$SourceEntries
)

target_include_directories(opus PRIVATE
    "$OpusSrcCMake/include"
    "$OpusSrcCMake/celt"
    "$OpusSrcCMake/silk"
    "$OpusSrcCMake/silk/float"
    "$OpusSrcCMake"
)

target_compile_definitions(opus PRIVATE
    OPUS_BUILD=1
    USE_ALLOCA=1
    HAVE_LRINTF=1
    HAVE_LRINT=1
    HAVE_STDINT_H=1
    HAVE_STDLIB_H=1
    HAVE_MEMORY_H=1
    PACKAGE_VERSION="1.3.1"
)

target_compile_options(opus PRIVATE
    -O3
    -fPIC
    -fvisibility=hidden
    -fno-strict-aliasing
    -Wno-sign-compare
    -Wno-unused-parameter
)
"@
    Set-Content -Path (Join-Path $OpusBuildDir "CMakeLists.txt") -Value $CMakeLists -Encoding ASCII

    Write-Host "Configuring libopus for $TargetAbi (android-$ApiLevel)..."
    & $CmakeExe -S $OpusBuildDir -B (Join-Path $OpusBuildDir "build") `
        -G Ninja `
        "-DCMAKE_MAKE_PROGRAM=$($NinjaExe.Replace('\', '/'))" `
        "-DCMAKE_TOOLCHAIN_FILE=$($ToolchainFile.Replace('\', '/'))" `
        "-DANDROID_ABI=$TargetAbi" `
        "-DANDROID_PLATFORM=android-$ApiLevel" `
        "-DCMAKE_BUILD_TYPE=Release"
    if ($LASTEXITCODE -ne 0) { throw "CMake configure for libopus failed ($LASTEXITCODE)" }

    Write-Host "Building libopus.a..."
    & $CmakeExe --build (Join-Path $OpusBuildDir "build") --config Release
    if ($LASTEXITCODE -ne 0) { throw "CMake build for libopus failed ($LASTEXITCODE)" }

    Copy-Item -Force (Join-Path $OpusBuildDir "build\libopus.a") $LibOpusPath
    Write-Host "Built $LibOpusPath ($((Get-Item $LibOpusPath).Length) bytes)"
} else {
    Write-Host "Reusing cached $LibOpusPath"
}

# 5. Cross-compile libekip_android.so (arm64-v8a, 16 KB page-size aligned for Android 15+)
$env:OPUS_LIB_DIR = $OpusLibDir
$env:OPUS_STATIC = "1"
$env:LIBOPUS_NO_PKG = "1"
$env:CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS = "-C link-arg=-Wl,-z,max-page-size=16384"

$JniOut = Join-Path $RepoRoot "crates\ekip-android\jniLibs"
Write-Host "Building ekip-android for $TargetAbi ($RustTarget)..."
cargo ndk -t $TargetAbi --platform $ApiLevel -o $JniOut build -p ekip-android --release --lib
if ($LASTEXITCODE -ne 0) { throw "cargo-ndk build failed ($LASTEXITCODE)" }

$SoPath = Join-Path $JniOut "$TargetAbi\libekip_android.so"
if (Test-Path $SoPath) {
    $SizeMB = [math]::Round((Get-Item $SoPath).Length / 1MB, 2)
    Write-Host "Success: $SoPath ($SizeMB MB, $((Get-Item $SoPath).Length) bytes)"
}

# 6. Optionally regenerate Kotlin UniFFI bindings from host cdylib
if ($GenerateKotlinBindings) {
    Write-Host "Building host cdylib and regenerating Kotlin UniFFI bindings..."
    cargo build -p ekip-android
    if ($LASTEXITCODE -ne 0) { throw "Host ekip-android build failed ($LASTEXITCODE)" }
    cargo run -p ekip-android --features bindgen --bin uniffi-bindgen -- `
        generate --library (Join-Path $RepoRoot "target\debug\ekip_android.dll") `
        --language kotlin `
        --out-dir (Join-Path $RepoRoot "crates\ekip-android\bindings\kotlin")
    if ($LASTEXITCODE -ne 0) { throw "uniffi-bindgen failed ($LASTEXITCODE)" }
}
