#requires -Version 7
<#
.SYNOPSIS
  构建 Android 版「本地拼音」APK（M2）：
  Rust 内核（ime-android，arm64）→ aapt2 资源/清单 → javac → d8 → 打包 → zipalign → 签名。
  不依赖 Gradle。产物默认在 local-ime\dist\local-ime-android.apk。

.PARAMETER Sdk
  Android SDK 路径，默认取环境变量 ANDROID_HOME。

.PARAMETER Ndk
  NDK 路径；不传时自动在 $Sdk\ndk 下找带 clang.exe 的版本。

.PARAMETER Api
  minSdk / 链接 API，默认 26。

.PARAMETER SkipNative
  跳过 cargo 交叉编译，复用已有的 libime_android.so。
#>
param(
    [string]$Sdk = $env:ANDROID_HOME,
    [string]$Ndk = "",
    [int]$Api = 26,
    [switch]$SkipNative
)

$ErrorActionPreference = "Stop"

$root = Split-Path -Parent $PSScriptRoot
$proj = Join-Path $root "crates\ime-android\android"
$dist = Join-Path $root "dist"
$targetDir = if ($env:CARGO_TARGET_DIR) { $env:CARGO_TARGET_DIR } else { Join-Path $root "target" }
if (-not $Sdk) { throw "未指定 Android SDK（ANDROID_HOME 为空）" }

if (-not $Ndk) {
    $cands = Get-ChildItem (Join-Path $Sdk "ndk") -Directory -ErrorAction SilentlyContinue |
        Where-Object { $_.Name -notmatch "\.delete$" -and (Test-Path (Join-Path $_.FullName "toolchains\llvm\prebuilt\windows-x86_64\bin\clang.exe")) } |
        Sort-Object Name -Descending
    if (-not $cands) { throw "找不到可用的 NDK（ndk\*\...\bin\clang.exe 缺失），请先 sdkmanager `"ndk;27.2.12479018`"" }
    $Ndk = $cands[0].FullName
}
$llvmBin = Join-Path $Ndk "toolchains\llvm\prebuilt\windows-x86_64\bin"
$linker = Join-Path $llvmBin "aarch64-linux-android$Api-clang.cmd"
if (-not (Test-Path $linker)) { throw "找不到 NDK 链接器：$linker" }

# build-tools 34 的 d8 在本机对匿名内部类会内部崩溃（R8 NPE），统一用 36.0.0。
$bt = Join-Path $Sdk "build-tools\36.0.0"
$aapt2 = Join-Path $bt "aapt2.exe"
$d8 = Join-Path $bt "d8.bat"
$zipalign = Join-Path $bt "zipalign.exe"
$apksigner = Join-Path $bt "apksigner.bat"
$platformJar = Join-Path $Sdk "platforms\android-34\android.jar"
foreach ($p in @($aapt2, $d8, $zipalign, $apksigner, $platformJar)) {
    if (-not (Test-Path $p)) { throw "缺少构建工具：$p" }
}
$javac = (Get-Command javac -ErrorAction SilentlyContinue).Source
$jar = (Get-Command jar -ErrorAction SilentlyContinue).Source
$keytool = (Get-Command keytool -ErrorAction SilentlyContinue).Source
if (-not $javac -or -not $jar -or -not $keytool) { throw "找不到 JDK（javac/jar/keytool）" }

# 1) Rust 交叉编译
$env:CARGO_TARGET_DIR = $targetDir
if (-not $SkipNative) {
    $env:CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER = $linker
    $env:CC_aarch64_linux_android = $linker
    $env:AR_aarch64_linux_android = Join-Path $llvmBin "llvm-ar.exe"
    Push-Location $root
    try {
        & cargo build --release -p ime-android --target aarch64-linux-android
        if ($LASTEXITCODE -ne 0) { throw "cargo build 失败" }
    } finally {
        Pop-Location
    }
}
$so = Join-Path $targetDir "aarch64-linux-android\release\libime_android.so"
if (-not (Test-Path $so)) { throw "找不到 native 库：$so" }
Write-Host "[native] $so ($((Get-Item $so).Length) 字节)"

# 2) 准备构建目录与 assets
$build = Join-Path $targetDir "android-build"
if (Test-Path $build) { Remove-Item -Recurse -Force $build }
New-Item -ItemType Directory -Force -Path $build, "$build\assets", "$build\gen", "$build\classes", "$build\dex", "$build\pkg\lib\arm64-v8a" | Out-Null
Copy-Item (Join-Path $root "data\lexicon.bin") "$build\assets\lexicon.bin"
Copy-Item (Join-Path $root "data\sentence-model-4m.safetensors") "$build\assets\sentence-model-4m.safetensors"

# 3) 资源与清单
& $aapt2 compile --dir "$proj\res" -o "$build\res.zip"
if ($LASTEXITCODE -ne 0) { throw "aapt2 compile 失败" }
& $aapt2 link -o "$build\base.apk" -I $platformJar --manifest "$proj\AndroidManifest.xml" -A "$build\assets" --java "$build\gen" --min-sdk-version $Api --target-sdk-version 34 "$build\res.zip"
if ($LASTEXITCODE -ne 0) { throw "aapt2 link 失败" }

# 4) Java 编译
$srcs = @(Get-ChildItem "$proj\src" -Recurse -Filter *.java | ForEach-Object { $_.FullName })
$srcs += @(Get-ChildItem "$build\gen" -Recurse -Filter *.java | ForEach-Object { $_.FullName })
& $javac --release 8 -nowarn -encoding UTF-8 -cp $platformJar -d "$build\classes" @srcs
if ($LASTEXITCODE -ne 0) { throw "javac 失败" }
& $jar cf "$build\classes.jar" -C "$build\classes" .
if ($LASTEXITCODE -ne 0) { throw "jar 打包 classes 失败" }

# 5) dex
& $d8 --release --lib $platformJar --min-api $Api --output "$build\dex" "$build\classes.jar"
if ($LASTEXITCODE -ne 0) { throw "d8 失败" }
if (-not (Test-Path "$build\dex\classes.dex")) { throw "d8 未产出 classes.dex" }

# 6) 打包 dex + so 进 APK
Copy-Item "$build\dex\classes.dex" "$build\pkg\classes.dex"
Copy-Item $so "$build\pkg\lib\arm64-v8a\libime_android.so"
Copy-Item "$build\base.apk" "$build\unsigned.apk"
& $jar --update --file "$build\unsigned.apk" -C "$build\pkg" .
if ($LASTEXITCODE -ne 0) { throw "jar 更新 APK 失败" }

# 7) 对齐 + 签名（调试密钥，本地生成）
& $zipalign -f 4 "$build\unsigned.apk" "$build\aligned.apk"
if ($LASTEXITCODE -ne 0) { throw "zipalign 失败" }
$ks = Join-Path $proj "debug.keystore"
if (-not (Test-Path $ks)) {
    & $keytool -genkeypair -keystore $ks -storepass android -keypass android -alias androiddebugkey -keyalg RSA -keysize 2048 -validity 10000 -dname "CN=LocalIME, O=LocalIME, C=CN" 2>&1 | Out-Null
    if (-not (Test-Path $ks)) { throw "生成调试签名失败" }
}
New-Item -ItemType Directory -Force -Path $dist | Out-Null
$outApk = Join-Path $dist "local-ime-android.apk"
& $apksigner sign --ks $ks --ks-pass pass:android --key-pass pass:android --out $outApk "$build\aligned.apk"
if ($LASTEXITCODE -ne 0) { throw "apksigner 失败" }
Write-Host "[ok] $outApk ($((Get-Item $outApk).Length) 字节)"