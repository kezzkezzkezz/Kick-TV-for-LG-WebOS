//! ipkpack <app-dir> <out.ipk>
//! app-dir must hold appinfo.json (id, version, type "native", main) and the files to ship.
//! Writes an ar archive: debian-binary, control.tar.gz, data.tar.gz with
//! usr/palm/applications/<id>/* and usr/palm/packages/<id>/packageinfo.json (webOS refuses an IPK without it).
use flate2::{write::GzEncoder, Compression};
use std::io::Write;
use std::path::Path;

fn json_field(j: &str, k: &str) -> Option<String> {
    let pat = format!("\"{k}\"");
    let rest = &j[j.find(&pat)? + pat.len()..];
    let rest = &rest[rest.find('"')? + 1..];
    Some(rest[..rest.find('"')?].to_string())
}

fn octal(buf: &mut [u8], v: u64) {
    let s = format!("{:0w$o}\0", v, w = buf.len() - 1);
    buf.copy_from_slice(s.as_bytes());
}

fn tar_entry(out: &mut Vec<u8>, name: &str, data: &[u8], mode: u32, dir: bool, mtime: u64) {
    let mut h = [0u8; 512];
    let n = name.as_bytes();
    assert!(n.len() < 100, "path too long for ustar: {name}");
    h[..n.len()].copy_from_slice(n);
    octal(&mut h[100..108], mode as u64);
    octal(&mut h[108..116], 0);
    octal(&mut h[116..124], 0);
    octal(&mut h[124..136], if dir { 0 } else { data.len() as u64 });
    octal(&mut h[136..148], mtime);
    h[148..156].copy_from_slice(b"        ");
    h[156] = if dir { b'5' } else { b'0' };
    h[257..263].copy_from_slice(b"ustar\0");
    h[263..265].copy_from_slice(b"00");
    h[265..269].copy_from_slice(b"root");
    h[297..301].copy_from_slice(b"root");
    let sum: u32 = h.iter().map(|&b| b as u32).sum();
    let s = format!("{:06o}\0 ", sum);
    h[148..156].copy_from_slice(s.as_bytes());
    out.extend_from_slice(&h);
    if !dir {
        out.extend_from_slice(data);
        out.resize(out.len() + (512 - data.len() % 512) % 512, 0);
    }
}

fn tar_gz(files: &[(String, Vec<u8>, u32)], mtime: u64) -> Vec<u8> {
    let mut t = Vec::new();
    let mut dirs = std::collections::BTreeSet::new();
    for (name, _, _) in files {
        let parts: Vec<&str> = name.split('/').collect();
        for i in 1..parts.len() { dirs.insert(parts[..i].join("/")); }
    }
    for d in &dirs { tar_entry(&mut t, &format!("./{d}/"), &[], 0o755, true, mtime); }
    for (name, data, mode) in files { tar_entry(&mut t, &format!("./{name}"), data, *mode, false, mtime); }
    t.extend_from_slice(&[0u8; 1024]);
    let mut gz = GzEncoder::new(Vec::new(), Compression::best());
    gz.write_all(&t).unwrap();
    gz.finish().unwrap()
}

fn ar(files: &[(&str, Vec<u8>)], mtime: u64) -> Vec<u8> {
    let mut o = b"!<arch>\n".to_vec();
    for (name, data) in files {
        o.extend_from_slice(format!("{:<16}{:<12}0     0     100644  {:<10}\x60\n", name, mtime, data.len()).as_bytes());
        o.extend_from_slice(data);
        if data.len() % 2 == 1 { o.push(b'\n'); }
    }
    o
}

fn main() {
    let a: Vec<String> = std::env::args().collect();
    if a.len() != 3 { eprintln!("usage: ipkpack <app-dir> <out.ipk>"); std::process::exit(2); }
    let src = Path::new(&a[1]);
    let info = std::fs::read_to_string(src.join("appinfo.json")).expect("appinfo.json");
    let id = json_field(&info, "id").expect("appinfo id");
    let ver = json_field(&info, "version").expect("appinfo version");
    let main = json_field(&info, "main").unwrap_or_default();
    let mtime = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    let mut names: Vec<_> = std::fs::read_dir(src).unwrap().filter_map(|e| e.ok()).filter(|e| e.path().is_file()).collect();
    names.sort_by_key(|e| e.file_name());
    let mut files = vec![];
    let mut total = 0usize;
    for e in names {
        let fname = e.file_name().to_string_lossy().into_owned();
        let data = std::fs::read(e.path()).unwrap();
        total += data.len();
        #[cfg(unix)]
        let exec = { use std::os::unix::fs::PermissionsExt; e.metadata().unwrap().permissions().mode() & 0o111 != 0 };
        #[cfg(not(unix))]
        let exec = false;
        let mode = if exec || fname == main { 0o755 } else { 0o644 };
        files.push((format!("usr/palm/applications/{id}/{fname}"), data, mode));
    }
    files.push((format!("usr/palm/packages/{id}/packageinfo.json"), format!("{{\"id\":\"{id}\",\"version\":\"{ver}\",\"app\":\"{id}\"}}").into_bytes(), 0o644));
    let control = format!("Package: {id}\nVersion: {ver}\nSection: misc\nPriority: optional\nArchitecture: arm\nInstalled-Size: {}\nMaintainer: Kick TV <tvcontrol@local>\nDescription: Kick TV native player\n", (total / 1024).max(1));
    let ipk = ar(&[("debian-binary", b"2.0\n".to_vec()), ("control.tar.gz", tar_gz(&[("control".into(), control.into_bytes(), 0o644)], mtime)), ("data.tar.gz", tar_gz(&files, mtime))], mtime);
    std::fs::write(&a[2], &ipk).expect("write ipk");
    println!("{} {} bytes ({} files)", a[2], ipk.len(), files.len());
}
