#!/bin/sh
# Legacy old web Kick app (com.tvcontrol.kick). Current app: native/ (com.tvcontrol.nativeplayer). Use this script only to reinstall the old app for a rollback.
luna-send -n 30 -f luna://com.webos.appInstallService/dev/install '{"id":"com.tvcontrol.kick","ipkUrl":"/tmp/kick-tvc.ipk","subscribe":true}'
