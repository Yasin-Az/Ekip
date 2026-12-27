param(
    [switch]$SkipRustBuild,
    [switch]$SkipGradleBuild
)

$ErrorActionPreference = "Stop"
$RepoRoot = (Resolve-Path (Join-Path $PSScriptRoot "..")).Path

if (-not $SkipRustBuild) {
    Write-Host "=== 1. Building arm64-v8a libekip_android.so and regenerating Kotlin UniFFI bindings ==="
    & (Join-Path $PSScriptRoot "build-android-core.ps1") -GenerateKotlinBindings
    if ($LASTEXITCODE -ne 0) { throw "build-android-core.ps1 failed ($LASTEXITCODE)" }
}

Write-Host "=== 2. Syncing .so and Kotlin UniFFI bindings into android/app/src/main ==="
$JniDst = Join-Path $RepoRoot "android\app\src\main\jniLibs\arm64-v8a"
$KtDst = Join-Path $RepoRoot "android\app\src\main\java\uniffi\ekip_android"
New-Item -ItemType Directory -Force -Path $JniDst | Out-Null
New-Item -ItemType Directory -Force -Path $KtDst | Out-Null
Copy-Item -Force (Join-Path $RepoRoot "crates\ekip-android\jniLibs\arm64-v8a\libekip_android.so") (Join-Path $JniDst "libekip_android.so")
Copy-Item -Force (Join-Path $RepoRoot "crates\ekip-android\bindings\kotlin\uniffi\ekip_android\ekip_android.kt") (Join-Path $KtDst "ekip_android.kt")

if (-not $SkipGradleBuild) {
    Write-Host "=== 3. Running Gradle assembleDebug ==="
    $GradleBat = Join-Path $RepoRoot "android\gradlew.bat"
    if (-not (Test-Path $GradleBat)) {
        throw "android\gradlew.bat not found."
    }
    Push-Location (Join-Path $RepoRoot "android")
    try {
        & $GradleBat assembleDebug
        if ($LASTEXITCODE -ne 0) { throw "gradlew assembleDebug failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }
    $Apk = Join-Path $RepoRoot "android\app\build\outputs\apk\debug\app-debug.apk"
    if (Test-Path $Apk) {
        $MiB = [math]::Round((Get-Item $Apk).Length / 1MB, 2)
        Write-Host "Success: $Apk ($MiB MiB, $((Get-Item $Apk).Length) bytes)"
    }
}
