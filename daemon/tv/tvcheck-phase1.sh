#!/bin/sh
# Phase 1 on-TV check for kick-daemon. Test port 18787 + /tmp data only; never touches 8787 or the live data file.
B=/tmp/kick-daemon; D=/tmp/kick-daemon-test-data.json; L=/tmp/kick-daemon-test.log; P=18787; H=http://127.0.0.1:$P
J='Content-Type: application/json'; EXT=chrome-extension://abcdefghijklmnopabcdefghijklmnop
echo '{"clientId":"","channels":[{"slug":"xqc","name":"xQc","pinned":false,"src":"kick","added":1}],"phase1Marker":"keep"}' > $D
chmod 755 $B; ls -l $B; $B --version
$B --bind 0.0.0.0:$P --data $D > $L 2>&1 &
KP=$!; sleep 1
rss() { grep -E 'VmRSS|VmHWM' /proc/$KP/status | tr -s ' \t\n' ' '; echo; }
echo "== idle rss"; rss
echo "== health"; curl -s $H/health; echo
echo "== companion /"; curl -s -o /tmp/kick-daemon-page.html -w 'HTTP %{http_code} %{size_download} bytes\n' $H/; grep -c 'TV companion' /tmp/kick-daemon-page.html
echo "== rpc/status"; curl -s -X POST -H "$J" -d '{}' $H/rpc/status; echo
echo "== rpc/browse (phase 2 stub)"; curl -s -w ' HTTP %{http_code}\n' -X POST -H "$J" -d '{}' $H/rpc/browse
echo "== preflight chrome-extension"; curl -s -o /dev/null -D - -X OPTIONS -H "Origin: $EXT" -H 'Access-Control-Request-Method: POST' -H 'Access-Control-Request-Headers: content-type' $H/api/session | grep -iE '^HTTP|allow-origin|allow-private'
echo "== preflight Origin null (loopback)"; curl -s -o /dev/null -D - -X OPTIONS -H 'Origin: null' -H 'Access-Control-Request-Method: POST' $H/rpc/getState | grep -iE '^HTTP|allow-origin'
echo "== Origin null from TV LAN address (expect 403)"; curl -s -w ' HTTP %{http_code}\n' -X POST -H 'Origin: null' -H "$J" -d '{}' http://10.1.1.252:$P/rpc/getState
echo "== evil cross-site POST (expect 403)"; curl -s -w ' HTTP %{http_code}\n' -X POST -H 'Origin: https://attacker.example' -H "$J" -d '{"token":"attackertoken12345"}' $H/api/session
echo "== text/plain simple POST (expect 415)"; curl -s -w ' HTTP %{http_code}\n' -X POST -H 'Content-Type: text/plain' -d '{"action":"add","slug":"evil"}' $H/api/channels
echo "== rebinding Host (expect 403)"; curl -s -w ' HTTP %{http_code}\n' -H 'Host: rebind.attacker.example:18787' $H/api/state
echo "== SSE + writes"; (curl -sN -H 'Origin: null' $H/events > /tmp/kick-daemon-sse.txt 2>/dev/null &); sleep 1
curl -s -o /dev/null -w 'channels add HTTP %{http_code}\n' -X POST -H "$J" -d '{"action":"add","slug":"adinross"}' $H/rpc/channels
curl -s -w ' HTTP %{http_code}\n' -X POST -H "Origin: $EXT" -H "$J" -d '{"token":"session_token=DUMMYphase1test0000; Path=/"}' $H/api/session
sleep 1; echo "-- sse"; cat /tmp/kick-daemon-sse.txt
echo "== data file"; ls -l $D; cat $D; echo; echo "-- tmp leftovers:"; ls -a /tmp | grep -E 'kick-daemon-test-data.json\.' || echo none
echo "== token leak check"; curl -s $H/api/state | grep -c DUMMYphase1 ; grep -c DUMMYphase1 $L
echo "== active: 300 requests"; T0=$(date +%s); i=0; while [ $i -lt 300 ]; do curl -s -o /dev/null -X POST -H "$J" -d '{}' $H/rpc/getState; i=$((i+1)); done; T1=$(date +%s); echo "300 getState in $((T1-T0)) s"; rss
echo "== node service rss (reference)"; for p in $(pgrep -f com.tvcontrol.kick.service); do grep VmRSS /proc/$p/status; done
echo "== live 8787 untouched"; curl -s -o /dev/null -w 'live /api/state HTTP %{http_code}\n' http://127.0.0.1:8787/api/state
echo "== SIGTERM"; kill -TERM $KP; sleep 2; if kill -0 $KP 2>/dev/null; then echo STILL RUNNING; kill -9 $KP; else echo exited cleanly; fi
echo "-- daemon log"; cat $L
rm -f /tmp/kick-daemon /tmp/kick-daemon-test-data.json /tmp/kick-daemon-test.log /tmp/kick-daemon-page.html /tmp/kick-daemon-sse.txt /tmp/kick-daemon-check.sh
echo "== cleanup"; ls /tmp | grep kick-daemon || echo "no /tmp/kick-daemon* left"
