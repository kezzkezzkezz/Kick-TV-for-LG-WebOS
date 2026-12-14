#!/usr/bin/env python3
"""Build com.tvcontrol.kick .ipk (web app + JS service)."""
import gzip, hashlib, io, json, os, tarfile, time
# This script lives in scripts/; app/ and service/ are in the repository root.
# The .ipk is written next to this script (scripts/), where deploy.ps1 serves it from.
_HERE = os.path.dirname(os.path.abspath(__file__))
ROOT = _HERE if os.path.isdir(os.path.join(_HERE, "app")) else os.path.dirname(_HERE)
OUT = _HERE
def tar_gz(members):
    raw = io.BytesIO(); mtime = int(time.time())
    with tarfile.open(fileobj=raw, mode="w", format=tarfile.USTAR_FORMAT) as tf:
        dirs = set()
        for name, _, _ in members:
            parts = name.split("/")
            for i in range(1, len(parts)):
                dirs.add("/".join(parts[:i]))
        for d in sorted(dirs):
            info = tarfile.TarInfo(name="./" + d); info.type = tarfile.DIRTYPE; info.mode = 0o755; info.mtime = mtime; info.uname = info.gname = "root"
            tf.addfile(info)
        for name, data, mode in members:
            info = tarfile.TarInfo(name="./" + name); info.size = len(data); info.mode = mode; info.mtime = mtime; info.uname = info.gname = "root"
            tf.addfile(info, io.BytesIO(data))
    gz = io.BytesIO()
    with gzip.GzipFile(fileobj=gz, mode="wb", mtime=mtime, filename="") as g: g.write(raw.getvalue())
    return gz.getvalue()
def ar(files):
    out = io.BytesIO(); out.write(b"!<arch>\n"); mtime = int(time.time())
    for name, data in files:
        out.write(name.ljust(16).encode() + str(mtime).ljust(12).encode() + b"0     0     100644  " + str(len(data)).ljust(10).encode() + bytes([96, 10]))
        out.write(data)
        if len(data) % 2: out.write(b"\n")
    return out.getvalue()
def main():
    info = json.load(open(os.path.join(ROOT, "app", "appinfo.json"), encoding="utf-8"))
    pid, ver = info["id"], info["version"]; sid = pid + ".service"
    members = []; total = 0
    for sub, dest in (("app", "usr/palm/applications/" + pid), ("service", "usr/palm/services/" + sid)):
        base = os.path.join(ROOT, sub)
        for dp, dn, fn in os.walk(base):
            for f in sorted(fn):
                p = os.path.join(dp, f); rel = os.path.relpath(p, base).replace("\\", "/")
                d = open(p, "rb").read(); total += len(d)
                members.append((dest + "/" + rel, d, 0o644))
    pkg = json.dumps({"id": pid, "version": ver, "app": pid, "services": [sid]}, indent=2).encode()
    members.append(("usr/palm/packages/%s/packageinfo.json" % pid, pkg, 0o644))
    control = ("Package: %s\nVersion: %s\nSection: misc\nPriority: optional\nArchitecture: all\nInstalled-Size: %d\nMaintainer: Tv Control <tvcontrol@local>\nDescription: Kick for TV\n") % (pid, ver, max(1, total // 1024))
    ipk = ar([("debian-binary", b"2.0\n"), ("control.tar.gz", tar_gz([("control", control.encode(), 0o644)])), ("data.tar.gz", tar_gz(members))])
    name = "%s_%s_all.ipk" % (pid, ver)
    open(os.path.join(OUT, name), "wb").write(ipk)
    h = hashlib.sha256(ipk).hexdigest(); open(os.path.join(OUT, name + ".sha256"), "w").write(h)
    print(name, len(ipk), h)
if __name__ == "__main__": main()
