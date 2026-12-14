#!/bin/sh
# Phase 2 on-TV check: real Kick/7TV calls via kick-daemon on test port 18787, /tmp data only.
B=/tmp/kick-daemon; D=/tmp/kick-daemon-test-data.json; L=/tmp/kick-daemon-test.log; P=18787; H=http://127.0.0.1:$P
J='Content-Type: application/json'
rpc() { curl -s -m 20 -w ' [HTTP %{http_code} %{time_total}s]' -X POST -H "$J" -d "$2" $H/rpc/$1; echo; }
urlenc() { echo "$1" | sed -e 's/%/%25/g' -e 's/&/%26/g' -e 's/?/%3F/g' -e 's/=/%3D/g' -e 's/+/%2B/g' -e 's/ /%20/g' -e 's/#/%23/g'; }
echo '{"channels":[],"phase2Marker":"keep"}' > $D
chmod 755 $B; ls -l $B; $B --version
$B --bind 127.0.0.1:$P --data $D > $L 2>&1 &
KP=$!; sleep 1
rss() { grep -E 'VmRSS|VmHWM' /proc/$KP/status | tr -s ' \t\n' ' '; echo; }
echo "== idle rss"; rss
echo "== categories"; rpc categories '{}' | cut -c1-300
echo "== browse"; rpc browse '{"page":1}' > /tmp/kick-daemon-browse.txt; cut -c1-300 /tmp/kick-daemon-browse.txt; tail -c 60 /tmp/kick-daemon-browse.txt; echo
echo "streams: $(grep -o '"slug":' /tmp/kick-daemon-browse.txt | wc -l)"
echo "== browse just-chatting"; rpc browse '{"page":1,"category":"just-chatting"}' | tail -c 80
echo "== channel xqc"; rpc channel '{"slug":"xqc"}' | cut -c1-500
echo "== channel 404"; rpc channel '{"slug":"zz-no-such-channel-kd9"}'
echo "== search"; rpc search '{"q":"xqc"}' | cut -c1-300
echo "== emotes global"; rpc sevenTv '{"global":true}' | cut -c1-160
echo "== emotes xqc (userId 676)"; rpc emotes '{"userId":676}' | cut -c1-160
echo "== chatConnection 668"; rpc chatConnection '{"channelId":668}' | cut -c1-200
echo "== rss after api calls"; rss
echo "== /img"; i=0
for T in $(grep -o '"thumb":"https:[^"]*"' /tmp/kick-daemon-browse.txt | head -12 | sed -e 's/^"thumb":"//' -e 's/"$//'); do
  E=$(urlenc "$T"); R1=$(curl -s -m 20 -o /dev/null -D - "$H/img?u=$E" | grep -iE '^HTTP|x-kick-daemon-cache|content-type' | tr -d '\r' | tr '\n' ' ')
  i=$((i+1)); [ $i -le 2 ] && echo "$i: $R1"
done
T=$(grep -o '"thumb":"https:[^"]*"' /tmp/kick-daemon-browse.txt | head -1 | sed -e 's/^"thumb":"//' -e 's/"$//'); echo "thumb host: $(echo $T | cut -d/ -f3)"
E=$(urlenc "$T"); echo "repeat first: $(curl -s -o /dev/null -w '%{http_code} %{size_download}B %{time_total}s' -D /tmp/kick-daemon-h.txt "$H/img?u=$E") $(grep -i x-kick-daemon-cache /tmp/kick-daemon-h.txt | tr -d '\r')"
A=$(grep -o '"avatar":"https:[^"]*"' /tmp/kick-daemon-browse.txt | head -1 | sed -e 's/^"avatar":"//' -e 's/"$//'); [ -n "$A" ] && echo "avatar: $(curl -s -o /dev/null -w '%{http_code} %{size_download}B %{content_type}' "$H/img?u=$(urlenc "$A")")"
echo "== SSRF"; for U in 'http://169.254.169.254/latest/meta-data' 'https://10.1.1.1/x' 'https://evil.com/a.jpg' 'https://files.kick.com.evil.com/a' 'https://127.0.0.1/a'; do echo "$U -> $(curl -s -o /dev/null -w '%{http_code}' "$H/img?u=$(urlenc "$U")")"; done
echo "== health after thumbnails"; curl -s $H/health; echo; rss
echo "== live node / 8787 (read-only)"; for p in $(pgrep -f com.tvcontrol.kick.service); do echo "node pid $p $(grep VmRSS /proc/$p/status)"; done; netstat -tln | grep -E ':8787 ' || echo "8787 not listening"
echo "== SIGTERM"; kill -TERM $KP; sleep 2; if kill -0 $KP 2>/dev/null; then echo STILL RUNNING; kill -9 $KP; else echo exited cleanly; fi
echo "-- daemon log"; cat $L
echo "-- data file"; ls -l $D; cut -c1-200 $D; echo
echo "== find live data file (read-only)"
find /media/developer /media/cryptofs/apps/usr/palm/services /var/palm/jail /var/lib /home /tmp -name 'tvcontrol-kick-data.json*' 2>/dev/null | grep -v kick-daemon | while read f; do ls -l "$f"; done
rm -f /tmp/kick-daemon /tmp/kick-daemon-test-data.json /tmp/kick-daemon-test.log /tmp/kick-daemon-browse.txt /tmp/kick-daemon-h.txt /tmp/kick-daemon-check.sh
echo "== cleanup"; ls /tmp | grep kick-daemon || echo "no /tmp/kick-daemon* left"
echo "== DONE"
