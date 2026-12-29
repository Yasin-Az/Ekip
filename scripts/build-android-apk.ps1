param(
    [switch]$Release,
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
    $GradleTask = if ($Release) { "assembleRelease" } else { "assembleDebug" }
    Write-Host "=== 3. Running Gradle $GradleTask ==="
    $GradleBat = Join-Path $RepoRoot "android\gradlew.bat"
    if (-not (Test-Path $GradleBat)) { throw "android\gradlew.bat not found." }
    Push-Location (Join-Path $RepoRoot "android")
    try {
        & $GradleBat $GradleTask
        if ($LASTEXITCODE -ne 0) { throw "gradlew $GradleTask failed ($LASTEXITCODE)" }
    } finally {
        Pop-Location
    }

    $ApkDir = if ($Release) {
        Join-Path $RepoRoot "android\app\build\outputs\apk\release"
    } else {
        Join-Path $RepoRoot "android\app\build\outputs\apk\debug"
    }
    $Apk = Get-ChildItem -File -Path $ApkDir -Filter "*.apk" -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -ne "Ekip-v2.0.1-arm64.apk" } |
        Select-Object -First 1
    if ($Apk) {
        $FinalApk = Join-Path $ApkDir "Ekip-v2.0.1-arm64.apk"
        Copy-Item -Force $Apk.FullName $FinalApk
        $MiB = [math]::Round((Get-Item $FinalApk).Length / 1MB, 2)
        $Hash = (Get-FileHash -Algorithm SHA256 -Path $FinalApk).Hash
        Write-Host "Success: $FinalApk ($MiB MiB, $((Get-Item $FinalApk).Length) bytes)"
        Write-Host "SHA-256: $Hash"
    }
}
