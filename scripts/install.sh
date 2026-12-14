#!/bin/sh
luna-send -n 30 -f luna://com.webos.appInstallService/dev/install '{"id":"com.tvcontrol.kick","ipkUrl":"/tmp/kick-tvc.ipk","subscribe":true}'
