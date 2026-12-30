# Legacy migration to the old web Kick app. Afterwards apply patch_home_native_kick.patch so the Kick tile opens com.tvcontrol.nativeplayer.
import json, re, shutil, os
os.chdir(r"C:\Users\Kezza\lgtv\home-app")
s = open("index.html", encoding="utf-8").read()
shutil.copy("index.html", "index.v173.bak.html")
old = '{ id: "com.barisahmet.kicktv", name: "Kick", tag: "Live streams and creators", art: "art-kick", icon: "icons/com.barisahmet.kicktv.png", tile: "icons/com.barisahmet.kicktv.tile.png", bg: "#0B0E0F" }'
assert s.count(old) == 1
s = s.replace(old, old.replace('com.barisahmet.kicktv', 'com.tvcontrol.kick'))
m = 'var MORE = ['
assert s.count(m) == 1
s = s.replace(m, m + '\n      { id: "com.barisahmet.kicktv", name: "Kick (classic)", tag: "Original Kick TV app", art: "art-kick", icon: "icons/com.barisahmet.kicktv.png", tile: "icons/com.barisahmet.kicktv.tile.png", bg: "#0B0E0F" },')
r = '      store = loadStore();\n      if (flags.resetBar) {'
assert s.count(r) == 1
s = s.replace(r, '      store = loadStore();\n      if (store) migrateKickTile(store);\n      if (flags.resetBar) {')
fn = '    function reconcileLayout() {'
s = s.replace(fn, '''    // v1.7.4: the Kick tile now opens com.tvcontrol.kick, in the same bar slot as the old com.barisahmet.kicktv tile.
    function migrateKickTile(store) {
      try {
        if (localStorage.getItem("tvc.kickMigrated") === "1") return;
        var i = store.bar.indexOf("com.barisahmet.kicktv");
        if (i !== -1 && store.bar.indexOf("com.tvcontrol.kick") === -1) store.bar[i] = "com.tvcontrol.kick";
        store.known = store.known || [];
        if (store.known.indexOf("com.tvcontrol.kick") === -1) store.known.push("com.tvcontrol.kick");
        localStorage.setItem(STORE_KEY, JSON.stringify(store));
        localStorage.setItem("tvc.kickMigrated", "1");
      } catch (e) {}
    }

''' + fn, 1)
open("index.html", "w", encoding="utf-8").write(s)
for suf in (".png", ".tile.png"):
    shutil.copy("icons/com.barisahmet.kicktv" + suf, "icons/com.tvcontrol.kick" + suf)
a = json.load(open("appinfo.json"))
a["version"] = "1.7.4"
open("appinfo.json", "w").write(json.dumps(a, indent=2))
print("patched", a["version"])
