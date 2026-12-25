# 卸载 ime-tsf（M1 骨架，仅 Windows）
param(
    [string]$Dll = ""
)
$clsid = "{A7E3B1C2-5D4F-4E6A-9B8C-1D2E3F4A5B6C}"
$repo = Split-Path -Parent $PSScriptRoot
if (-not $Dll) {
    if ($env:CARGO_TARGET_DIR) { $Dll = Join-Path $env:CARGO_TARGET_DIR "release\ime_tsf.dll" }
    else { $Dll = Join-Path $repo "target\release\ime_tsf.dll" }
}
if (Test-Path -LiteralPath $Dll) {
    $p = Start-Process -FilePath "$env:SystemRoot\System32\regsvr32.exe" -ArgumentList @("/s", "/u", "`"$Dll`"") -PassThru -Wait
    Write-Host "regsvr32 /u 退出码：$($p.ExitCode)"
}
$key = "HKCU:\Software\Classes\CLSID\$clsid"
if (Test-Path $key) { Remove-Item -Path $key -Recurse -Force; Write-Host "已删除 $key" }
[Environment]::SetEnvironmentVariable("LOCAL_IME_DATA", $null, "User")
Write-Host "已移除用户环境变量 LOCAL_IME_DATA。"
Write-Host "本地词频文件保留在 %LOCALAPPDATA%\local-ime\user_model.json，如需清除请手动删除。"