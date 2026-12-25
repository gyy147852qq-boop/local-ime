# 安装 ime-tsf（M1 骨架，仅 Windows）
# 用法（普通 PowerShell 即可，不需要管理员；若失败再试管理员）：
#   .\scripts\install-tsf.ps1 -Dll ..\ime-target\release\ime_tsf.dll
# 说明：
#   1. 在 HKCU\Software\Classes\CLSID 写入 COM 进程内组件注册（按当前用户，不污染系统）。
#   2. 调用 regsvr32 执行 DLL 的 DllRegisterServer，向 TSF 注册文本服务与键盘类别。
#   3. 设置用户环境变量 LOCAL_IME_DATA 指向 data 目录（词典 + 重排模型）。
param(
    [string]$Dll = "",
    [string]$DataDir = ""
)
$ErrorActionPreference = "Stop"
$clsid = "{A7E3B1C2-5D4F-4E6A-9B8C-1D2E3F4A5B6C}"
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Dll) {
    if ($env:CARGO_TARGET_DIR) { $Dll = Join-Path $env:CARGO_TARGET_DIR "release\ime_tsf.dll" }
    else { $Dll = Join-Path $repo "target\release\ime_tsf.dll" }
}
if (-not (Test-Path -LiteralPath $Dll)) { throw "找不到 DLL：$Dll（先运行 cargo build --release -p ime-tsf）" }
$Dll = (Resolve-Path -LiteralPath $Dll).Path
if (-not $DataDir) { $DataDir = Join-Path $repo "data" }
$DataDir = (Resolve-Path -LiteralPath $DataDir).Path
if (-not (Test-Path -LiteralPath (Join-Path $DataDir "lexicon.bin"))) { throw "data 目录缺少 lexicon.bin：$DataDir" }

# 1) COM 注册（HKCU）
$key = "HKCU:\Software\Classes\CLSID\$clsid"
New-Item -Path $key -Force | Out-Null
Set-ItemProperty -Path $key -Name "(default)" -Value "Local IME Text Service"
$inproc = Join-Path $key "InprocServer32"
New-Item -Path $inproc -Force | Out-Null
Set-ItemProperty -Path $inproc -Name "(default)" -Value $Dll
Set-ItemProperty -Path $inproc -Name "ThreadingModel" -Value "Apartment"
Write-Host "已写入 COM 注册（HKCU）：$key"

# 2) 用户环境变量：引擎从该目录读 lexicon.bin / 重排模型
[Environment]::SetEnvironmentVariable("LOCAL_IME_DATA", $DataDir, "User")
$env:LOCAL_IME_DATA = $DataDir

# 3) 调 regsvr32 执行 DllRegisterServer
$p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList @("/s", "`"$Dll`"") -PassThru -Wait
Write-Host "regsvr32 退出码：$($p.ExitCode)"
if ($p.ExitCode -ne 0) {
    Write-Warning "DllRegisterServer 返回非 0。可能需要在管理员 PowerShell 中重试；也可查看事件查看器或手动在「设置→时间和语言→语言」里确认「本地拼音（local-ime）」是否出现。"
}
Write-Host "完成。注销/重新登录后，在任务栏输入法列表里应能看到「本地拼音（local-ime）」。"
Write-Host "卸载：.\scripts\uninstall-tsf.ps1 -Dll `"$Dll`""