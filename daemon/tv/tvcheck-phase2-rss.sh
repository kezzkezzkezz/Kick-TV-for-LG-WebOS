#!/bin/sh
B=/tmp/kick-daemon; D=/tmp/kick-daemon-test-data.json; L=/tmp/kick-daemon-test.log; P=18787; H=http://127.0.0.1:$P
J='Content-Type: application/json'
echo '{"channels":[]}' > $D; chmod 755 $B
$B --bind 127.0.0.1:$P --data $D > $L 2>&1 &
KP=$!; sleep 1
rss() { echo "$1: $(grep -E 'VmRSS|VmHWM' /proc/$KP/status | tr -s ' \t\n' ' ')"; }
call() { curl -s -m 20 -o /tmp/kick-daemon-r.txt -w "%{http_code} %{size_download}B %{time_total}s" -X POST -H "$J" -d "$2" $H/rpc/$1; echo -n " "; rss "$1"; }
rss idle
call categories '{}'
call browse '{"page":1}'
call browse '{"page":2}'
call channel '{"slug":"xqc"}'
call channel '{"slug":"zz-no-such-channel-kd9"}'
call search '{"q":"xqc"}'
call sevenTv '{"global":true}'
call emotes '{"userId":676}'
call chatConnection '{"channelId":668}'
for T in $(curl -s -X POST -H "$J" -d '{"page":1}' $H/rpc/browse | grep -o '"thumb":"https:[^"]*"' | head -24 | sed -e 's/^"thumb":"//' -e 's/"$//' -e 's/%/%25/g' -e 's/&/%26/g' -e 's/?/%3F/g' -e 's/=/%3D/g'); do curl -s -o /dev/null "$H/img?u=$T"; done
rss after-24-thumbs
i=0; while [ $i -lt 5 ]; do curl -s -o /dev/null -X POST -H "$J" -d '{"page":1}' $H/rpc/browse; curl -s -o /dev/null -X POST -H "$J" -d '{"userId":676}' $H/rpc/emotes; i=$((i+1)); done
rss after-5-more-rounds
curl -s $H/health | grep -o '"imgCache":{[^}]*}'; echo
kill -TERM $KP; sleep 2; kill -0 $KP 2>/dev/null && { echo STILL; kill -9 $KP; } || echo exited cleanly
echo "== live node service (read-only)"
NP=$(pgrep -f com.tvcontrol.kick.service | head -1); echo "pid=$NP"
if [ -n "$NP" ]; then grep VmRSS /proc/$NP/status; ls -l /proc/$NP/cwd /proc/$NP/root; tr '\0' ' ' < /proc/$NP/cmdline; echo; ls -l /proc/$NP/root/media/developer 2>&1 | head; find /proc/$NP/root -maxdepth 6 -name 'tvcontrol-kick-data.json*' 2>/dev/null | head; fi
ls -la /var/palm/jail/com.tvcontrol.kick.service 2>&1 | head -20
find /var/palm/jail/com.tvcontrol.kick.service -maxdepth 8 -name 'tvcontrol-kick-data*' 2>/dev/null | head
rm -f /tmp/kick-daemon /tmp/kick-daemon-test-data.json /tmp/kick-daemon-test.log /tmp/kick-daemon-r.txt /tmp/kick-daemon-check.sh
ls /tmp | grep kick-daemon
echo "== DONE"
