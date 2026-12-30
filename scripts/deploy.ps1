# Legacy old web Kick app (com.tvcontrol.kick). Current app: native/ (com.tvcontrol.nativeplayer). Use this script only to reinstall the old app for a rollback.
# Build com.tvcontrol.kick (app + service) and install it on the LG TV.
# powershell -ExecutionPolicy Bypass -File C:\Users\Kezza\lgtv\kick-app\deploy.ps1
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$Lgtv = Split-Path -Parent $Root
$PcIp = "10.1.1.86"
$Port = 8767
$AppId = "com.tvcontrol.kick"
$Base = "http://$($PcIp):$($Port)"
Set-Location $Root
python "$Root\pack_ipk.py"
$ipk = Get-ChildItem "$Root\$($AppId)_*_all.ipk" | Sort-Object LastWriteTime -Descending | Select-Object -First 1
if (-not $ipk) { throw "IPK was not created" }
Copy-Item $ipk.FullName "$Root\k.ipk" -Force
function Invoke-Tv([string]$Cmd) { Write-Host "TV> $Cmd"; $o = python "$Lgtv\tvsh.py" $Cmd; Write-Host $o; return $o }
$server = $null
try {
  $server = Start-Process -FilePath python -ArgumentList "-m","http.server","$Port","--bind","0.0.0.0" -WorkingDirectory $Root -PassThru -WindowStyle Hidden
  Start-Sleep -Seconds 2
  Invoke-Tv "pkill -f $AppId.service; curl -fsS -o /tmp/kick-tvc.ipk $Base/k.ipk && curl -fsS -o /tmp/ik.sh $Base/install.sh && ls -l /tmp/kick-tvc.ipk" | Out-Null
  Invoke-Tv "sh /tmp/ik.sh" | Out-Null
  Start-Sleep -Seconds 1
  $chk = python "$Lgtv\tvsh.py" "ls /media/developer/apps/usr/palm/applications/$AppId/appinfo.json /media/developer/apps/usr/palm/services/$AppId.service/service.js"
  if (-not ($chk -match "service\.js")) { throw "Install finished but $AppId was not found on the TV" }
  Invoke-Tv "rm -f /tmp/kick-tvc.ipk /tmp/ik.sh" | Out-Null
  Write-Host "Installed $AppId"
} finally {
  if ($server -and -not $server.HasExited) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
  Remove-Item "$Root\k.ipk" -Force -ErrorAction SilentlyContinue
}
python "$Lgtv\lgtv.py" app $AppId
