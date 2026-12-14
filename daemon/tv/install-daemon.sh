#!/bin/sh
# Phase 3 install (run as root via tvsh). Files were fetched to /tmp/kd-p3-*.
D=/media/developer/kick-daemon; INIT=/var/lib/webosbrew/init.d/70-tvcontrol-kick-daemon
mkdir -p $D
cp /tmp/kd-p3-bin $D/kick-daemon.new && chmod 0755 $D/kick-daemon.new && mv -f $D/kick-daemon.new $D/kick-daemon
cp /tmp/kd-p3-initd $INIT.new && chown root:root $INIT.new && chmod 0755 $INIT.new && mv -f $INIT.new $INIT
rm -f /media/developer/kick-daemon.disabled
# upgrade path: stop an older supervisor + daemon
[ -f /tmp/kick-daemon.supervisor.pid ] && kill "$(cat /tmp/kick-daemon.supervisor.pid)" 2>/dev/null
pkill -f $D/kick-daemon 2>/dev/null
# free 8787 from the Node service and start the daemon straight away (before Luna can respawn Node)
pkill -f com.tvcontrol.kick.service 2>/dev/null; sh $INIT
sleep 2
ls -l $D/kick-daemon $INIT
echo "supervisor $(cat /tmp/kick-daemon.supervisor.pid)"; pgrep -fl kick-daemon
netstat -tlnp 2>/dev/null | grep ':8787 '
echo "-- health"; curl -s -m 5 http://127.0.0.1:8787/health; echo
if [ -f /tmp/kd-p3-seed.json ]; then
  echo "-- seed channels"; curl -s -m 5 -X POST -H 'Content-Type: application/json' --data @/tmp/kd-p3-seed.json http://127.0.0.1:8787/rpc/channels; echo
fi
echo "-- companion"; curl -s -m 5 -o /dev/null -w 'GET http://10.1.1.252:8787/ -> %{http_code} %{size_download}B\n' http://10.1.1.252:8787/
echo "-- ext preflight"; curl -s -m 5 -o /dev/null -D - -X OPTIONS -H 'Origin: chrome-extension://abcdefghijklmnopabcdefghijklmnop' -H 'Access-Control-Request-Method: POST' http://10.1.1.252:8787/api/session | grep -iE '^HTTP|allow-origin'
echo "-- null preflight"; curl -s -m 5 -o /dev/null -D - -X OPTIONS -H 'Origin: null' -H 'Access-Control-Request-Method: POST' http://127.0.0.1:8787/rpc/getState | grep -iE '^HTTP|allow-origin'
sleep 1; echo "-- data file"; ls -l /media/developer/tvcontrol-kick-data.json; head -c 300 /media/developer/tvcontrol-kick-data.json | sed 's/"sessionToken":"[^"]*"/"sessionToken":"<hidden>"/'; echo
rm -f /tmp/kd-p3-bin /tmp/kd-p3-initd /tmp/kd-p3-seed.json /tmp/kd-p3-install.sh
echo INSTALL_DONE
