#!/bin/sh
# On-TV test bursts for kickplayer (run from a root shell on the TV, busybox sh). Each burst:
#   1. records the foreground app and the channel being watched (daemon "playing" slug)
#   2. arms a watchdog that restores the TV even if this shell dies
#   3. runs one short test with the native app (always with a runsecs safety net)
#   4. puts the TV back (relaunch Kick (com.tvcontrol.nativeplayer) with {"slug": slug}, or relaunch the previous app)
# Usage: ontv.sh record | install <ipk> | nav | start <pairs> | fmt | susp | back | run <name> <maxsecs> <params-json> | upload <name> | restore | remove
APP=com.tvcontrol.nativeplayer
DIR=/media/developer/apps/usr/palm/applications/$APP
B=/tmp/burst
LOG=/tmp/kickplayer.log
mkdir -p $B
LS="luna-send -n 1 -f"
fg() { $LS luna://com.webos.applicationManager/getForegroundAppInfo '{}' 2>/dev/null | sed -n 's/.*"appId": *"\([^"]*\)".*/\1/p'; }
cur_slug() { curl -s -m 5 -X POST -H 'Content-Type: application/json' -d '{}' http://127.0.0.1:8787/rpc/getState | sed -n 's/.*"playing":{"slug":"\([^"]*\)".*/\1/p'; }
launch() { $LS luna://com.webos.applicationManager/launch "$1" >/dev/null 2>&1; }

# The app to return to must never be the native test app, an HDMI input or nothing: a record taken while a burst
# was still on screen (or after a timed-out relaunch) once left the TV stranded on the native app. Such values fall
# back to the last good record, else to Kick (com.tvcontrol.nativeplayer) playing the daemon's current slug.
sane_fg() { case "$1" in ""|$APP|com.tvcontrol.kick|com.webos.app.hdmi*|com.webos.app.livetv|com.webos.app.inputcommon) return 1 ;; esac; return 0; }
record() {
  FG=$(fg); SLUG=$(cur_slug); GFG=; GSLUG=
  [ -f $B/good.env ] && { GFG=$(sed -n 's/^FG=//p' $B/good.env); GSLUG=$(sed -n 's/^SLUG=//p' $B/good.env); }
  [ "$GFG" = com.tvcontrol.kick ] && GFG=$APP
  if ! sane_fg "$FG"; then
    echo "record: foreground '$FG' is not a safe place to return to"
    if sane_fg "$GFG"; then FG=$GFG; else FG=$APP; fi
  fi
  [ -z "$SLUG" ] && [ "$FG" = "$APP" ] && SLUG=$GSLUG
  printf 'FG=%s\nSLUG=%s\nAT=%s\n' "$FG" "$SLUG" "$(date +%T)" > $B/state.env
  cp $B/state.env $B/good.env
  echo "recorded: fg=$FG watching=$SLUG at $(date +%T)"
}
launch_kick() {
  if [ -n "$SLUG" ]; then launch "{\"id\":\"$APP\",\"params\":{\"slug\":\"$SLUG\"}}"; else launch "{\"id\":\"$APP\"}"; fi
}
restore() {
  . $B/state.env
  killall kickplayer 2>/dev/null
  [ "$FG" = com.tvcontrol.kick ] && FG=$APP
  if [ "$FG" != "$APP" ] && ! sane_fg "$FG"; then FG=$APP; [ -z "$SLUG" ] && [ -f $B/good.env ] && SLUG=$(sed -n 's/^SLUG=//p' $B/good.env); fi
  if [ "$FG" = "$APP" ]; then launch_kick; else launch "{\"id\":\"$FG\"}"; fi
  sleep 3
  NOW=$(fg)
  if [ -z "$NOW" ] || { [ "$NOW" = "$APP" ] && [ "$FG" != "$APP" ]; } || { [ "$FG" = "$APP" ] && [ "$NOW" != "$APP" ]; }; then # first launch did not take: kill the app and try once more
    killall kickplayer 2>/dev/null; sleep 2
    launch_kick
    sleep 3
  fi
  echo "restored: fg now $(fg) (was $FG, slug $SLUG)"
}
arm() { # watchdog: restore after $1 s if the native app still owns the screen
  cat > $B/wd.sh <<EOF
sleep $1
if [ "\$(luna-send -n 1 -f luna://com.webos.applicationManager/getForegroundAppInfo '{}' | sed -n 's/.*"appId": *"\\([^"]*\\)".*/\\1/p')" = "$APP" ] || pidof kickplayer >/dev/null; then sh $B/ontv.sh restore >> $B/wd.log 2>&1; fi
EOF
  nohup sh $B/wd.sh >/dev/null 2>&1 &
  echo $! > $B/wd.pid
}
disarm() { [ -f $B/wd.pid ] && kill $(cat $B/wd.pid) 2>/dev/null; rm -f $B/wd.pid; }

run_native() { # $1 params object, $2 max seconds, $3 name
  LAUNCH_MS=$($DIR/kickplayer --epoch-ms)
  launch "{\"id\":\"$APP\",\"params\":$1}"
  t=0
  while [ $t -lt $2 ]; do sleep 1; t=$((t+1)); if [ $t -gt 4 ] && ! pidof kickplayer >/dev/null; then break; fi; done
  if pidof kickplayer >/dev/null; then echo "TIMEOUT after $2 s, killing"; killall kickplayer; sleep 1; fi
  cp $LOG $B/$3.log 2>/dev/null
  echo "launch_epoch_ms=$LAUNCH_MS"
}
extract() { # name
  grep -E "start pid|mark \+|NDL_DirectMedia(Init|Load)|NDL callback|format change|preloaded|reload|decoder ready|event type|suspend|resume|key->present|ui frames|first UI frame|fonts loaded|SCRIPT|KEY |daemon has|errors:|A/V offset|resources:|exit|clean|phase|stall|NDL_DirectMediaUnload|open failed|decoder failed" $B/$1.log | sed -E 's/token=[^ &"]*/token=REDACTED/g' | cut -c1-230
  grep STAT $B/$1.log | tail -1 | sed -E 's/^.*(t=[0-9]+s fps=[^ ]+).*(rss=[0-9]+KB cpu=[0-9]+%).*/\1 \2/'
}

case "$1" in
  record) record; echo "daemon: $(curl -s -m 3 -o /dev/null -w '%{http_code}' http://127.0.0.1:8787/)"; ;;
  install) # $2 = IPK URL. Use a plain TV path such as /tmp/np060.ipk: on 15 Dec, file:///tmp/... and http:// URLs
    # failed with "ipk verified failed" (-5) while the same file installed from its plain path.
    case "$2" in
      file://*) echo "install: use the plain path, not file:// (this TV rejected file:// with ipk verified failed)"; exit 1 ;;
      http://*|https://*) echo "install: note: an http URL failed on this TV on 15 Dec; prefer a plain path such as /tmp/np060.ipk" ;;
    esac
    record
    $LS luna://com.webos.appInstallService/dev/install "{\"id\":\"$APP\",\"ipkUrl\":\"$2\",\"subscribe\":true}" >$B/install.log 2>&1 &
    IP=$!; sleep 25; kill $IP 2>/dev/null
    echo "fg after install: $(fg)"; ls $DIR 2>&1 | head -3 ;;
  remove) $LS luna://com.webos.appInstallService/dev/remove "{\"id\":\"$APP\",\"subscribe\":true}" >$B/remove.log 2>&1 & RP=$!; sleep 12; kill $RP 2>/dev/null; echo "fg: $(fg)"; head -c 300 $B/remove.log ;;
  restore) restore ;;
  nav)
    record; arm 130
    run_native '{"keys":"wait1000,right,right,down,left,up,ok,right,ok,ok,back,back,down,right,right,down,down,back,down,right,down,right,right,back,down,right,n,i,red,down,back,back,back,right,left,ok,back,right,ok","runsecs":60}' 75 nav
    disarm; restore; extract nav ;;
  start) # $2 = pairs (preload / no preload), real channel, 12 s each
    record; . $B/state.env; [ -z "$SLUG" ] && { echo "no channel"; exit 1; }
    arm $(( $2 * 40 + 40 ))
    i=1
    while [ $i -le $2 ]; do
      for pl in 1 0; do
        run_native "{\"slug\":\"$SLUG\",\"runsecs\":12,\"preload\":$pl}" 30 start-$pl-$i
        echo "== preload=$pl run $i (launch_epoch_ms $LAUNCH_MS)"; grep -E "start pid|mark \+|decoder ready|reload|errors:" $B/start-$pl-$i.log | sed -E 's/^ *[0-9.]+ //' | cut -c1-160
        sleep 3
      done
      i=$((i+1))
    done
    disarm; restore ;;
  fmt) # simulator on the PC (10.1.1.86:8899): 1080p then 720p, 44.1 kHz audio
    record; arm 130
    echo http://10.1.1.86:8899/master.m3u8 > /tmp/sim.url
    rm -f /tmp/kickplayer.rate
    run_native '{"slug":"sim","url_file":"/tmp/sim.url","runsecs":38}' 55 fmt1; extract fmt1
    run_native '{"slug":"sim","url_file":"/tmp/sim.url","runsecs":12}' 30 fmt2; echo "== second run, rate guess should now be right"; extract fmt2
    disarm; restore ;;
  susp) # Home while playing the simulator, then bring the app back
    record; arm 120
    echo http://10.1.1.86:8899/master.m3u8 > /tmp/sim.url
    ( sleep 18; echo "-> home at $(date +%T)"; launch '{"id":"com.webos.app.home"}'; sleep 12; echo "fg: $(fg)"; pidof kickplayer >/dev/null && echo "app alive in background" || echo "app NOT running in background"; echo "-> relaunch at $(date +%T)"; launch "{\"id\":\"$APP\",\"params\":{\"slug\":\"sim\",\"url_file\":\"/tmp/sim.url\",\"runsecs\":14}}" ) &
    run_native '{"slug":"sim","url_file":"/tmp/sim.url","runsecs":90}' 75 susp
    wait; sleep 14; pidof kickplayer >/dev/null && { echo "app still running after the resume window"; killall kickplayer; sleep 1; }
    cp $LOG $B/susp.log
    disarm; restore; extract susp ;;
  back) # real channel: play, Back, play again in the same process, Back x3, Exit
    record; . $B/state.env; [ -z "$SLUG" ] && { echo "no channel"; exit 1; }
    arm 100
    run_native "{\"slug\":\"$SLUG\",\"keys\":\"wait9000,back,wait2000,play:$SLUG,wait9000,back,wait1500,back,back,right,ok\",\"runsecs\":50}" 60 back
    disarm; restore; extract back ;;
  run) # $2 name, $3 max seconds, $4 launch params. A "yellow" key in the keys script is a screenshot marker (it does nothing in the app).
    NAME=$2; record; arm $(( $3 + 50 ))
    rm -f $B/$NAME-*.jpg $B/$NAME.done $LOG
    ( n=0; while [ ! -f $B/$NAME.done ]; do
        c=$(grep -c "SCRIPT Key(Yellow)" $LOG 2>/dev/null); c=${c:-0}
        while [ $n -lt $c ]; do n=$((n+1)); $LS luna://com.webos.service.capture/executeOneShot "{\"path\":\"$B/$NAME-$n.jpg\",\"method\":\"DISPLAY\",\"width\":1280,\"height\":720,\"format\":\"JPG\"}" >/dev/null 2>&1; done
        sleep 0.2; done ) &
    run_native "$4" $3 $NAME
    touch $B/$NAME.done; sleep 1; disarm; restore; extract $NAME
    ls $B/$NAME-*.jpg 2>/dev/null | wc -l | sed 's/$/ screenshots/'
    grep -E "daemon has|events:|chat:" $B/$NAME.log | sed -E 's/^ *[0-9.]+ //' | sort | uniq -c | head -8 ;;
  upload) # $2 name: PUT screenshots to the PC receiver (recv.py on 8766)
    for f in $B/$2-*.jpg; do [ -f "$f" ] && curl -s -T "$f" http://10.1.1.86:8766/n2tv-$(basename $f) >/dev/null; done; echo "uploaded $(ls $B/$2-*.jpg 2>/dev/null | wc -l)" ;;
  *) echo "usage: ontv.sh record|install <ipk>|nav|start <pairs>|fmt|susp|back|restore|remove" ;;
esac
