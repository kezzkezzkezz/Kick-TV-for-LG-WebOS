# deploy-daemon.ps1 - install/upgrade kick-daemon on the LG TV, or roll back to the Node service.
#   powershell -ExecutionPolicy Bypass -File C:\Users\Kezza\lgtv\kick-daemon\deploy-daemon.ps1            # install/upgrade
#   powershell -ExecutionPolicy Bypass -File C:\Users\Kezza\lgtv\kick-daemon\deploy-daemon.ps1 -Rollback  # back to Node
#   powershell -ExecutionPolicy Bypass -File C:\Users\Kezza\lgtv\kick-daemon\deploy-daemon.ps1 -Enable    # undo rollback
param([switch]$Rollback, [switch]$Enable)
$ErrorActionPreference = "Stop"
$Root = Split-Path -Parent $MyInvocation.MyCommand.Path
$Lgtv = Split-Path -Parent $Root
$PcIp = "10.1.1.86"; $Port = 8767; $Base = "http://$($PcIp):$($Port)"
function Invoke-Tv([string]$Cmd) { $o = python "$Lgtv\tvsh.py" $Cmd; Write-Host $o; return $o }
if ($Rollback) {
  Invoke-Tv 'touch /media/developer/kick-daemon.disabled; [ -f /tmp/kick-daemon.supervisor.pid ] && kill $(cat /tmp/kick-daemon.supervisor.pid); pkill -f /media/developer/kick-daemon/kick-daemon; sleep 1; pgrep -fl kick-daemon || echo "kick-daemon stopped; the Kick app now uses the Node Luna service"' | Out-Null
  return
}
if ($Enable) {
  Invoke-Tv 'rm -f /media/developer/kick-daemon.disabled; pkill -f com.tvcontrol.kick.service; sh /var/lib/webosbrew/init.d/70-tvcontrol-kick-daemon; sleep 2; curl -s http://127.0.0.1:8787/health' | Out-Null
  return
}
$server = $null
try {
  $server = Start-Process -FilePath python -ArgumentList "-m","http.server","$Port","--bind",$PcIp -WorkingDirectory $Root -PassThru -WindowStyle Hidden
  Start-Sleep -Seconds 2
  $get = "curl -fsS -o /tmp/kd-p3-bin $Base/kick-daemon && curl -fsS -o /tmp/kd-p3-initd $Base/70-tvcontrol-kick-daemon && curl -fsS -o /tmp/kd-p3-install.sh $Base/install-daemon.sh"
  if (Test-Path "$Root\seed.json") { $get += " && curl -fsS -o /tmp/kd-p3-seed.json $Base/seed.json" }
  Invoke-Tv "$get && md5sum /tmp/kd-p3-bin" | Out-Null
  Invoke-Tv "sh /tmp/kd-p3-install.sh" | Out-Null
} finally {
  if ($server -and -not $server.HasExited) { Stop-Process -Id $server.Id -Force -ErrorAction SilentlyContinue }
}
