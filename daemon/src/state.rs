//! Shared daemon state: data, rev counter, playing, logs, SSE broadcast, debounced saver.
use crate::config::{Config, VERSION};
use crate::store::{self, Data};
use crate::util;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};
use tokio::sync::{broadcast, watch, Notify};

pub struct Inner {
    pub data: Data,
    pub rev: u64,
    pub playing: Option<Value>,
    pub chat_log: VecDeque<Value>,
    pub logs: VecDeque<String>,
    pub dirty: bool,
    pub saves: u64,
    pub last_save_error: Option<String>,
}

impl Inner {
    /// 80-line ring of at most 400 chars, like service.js. Never pass secrets here.
    pub fn log(&mut self, m: &str) {
        let line = format!("{} {}", util::iso_from_ms(util::now_ms()), util::truncate_chars(m, 400));
        eprintln!("{line}");
        self.logs.push_back(line);
        while self.logs.len() > 80 {
            self.logs.pop_front();
        }
    }
}

pub struct AppState {
    pub cfg: Config,
    pub started: Instant,
    inner: Mutex<Inner>,
    save_lock: Mutex<()>,
    pub events: broadcast::Sender<String>,
    save_kick: Notify,
    pub shutdown_tx: watch::Sender<bool>,
    pub kick: crate::kick::Kick,
    pub img: Mutex<crate::img::Cache>,
    pub chat_client_id: String,
    /// Requests from the file:// TV app (Origin: null from loopback): rpc count, total rpc micros, SSE connects.
    pub tv_rpc: std::sync::atomic::AtomicU64,
    pub tv_rpc_us: std::sync::atomic::AtomicU64,
    pub tv_sse: std::sync::atomic::AtomicU64,
    pub rejects: std::sync::atomic::AtomicU64,
}

impl AppState {
    pub fn new(cfg: Config, data: Data) -> Arc<Self> {
        Self::new_with_kick(cfg, data, crate::kick::Kick::new())
    }

    pub fn new_with_kick(cfg: Config, data: Data, kick: crate::kick::Kick) -> Arc<Self> {
        let (events, _) = broadcast::channel(64);
        let (shutdown_tx, _) = watch::channel(false);
        Arc::new(AppState {
            cfg,
            started: Instant::now(),
            inner: Mutex::new(Inner { data, rev: 1, playing: None, chat_log: VecDeque::new(), logs: VecDeque::new(), dirty: false, saves: 0, last_save_error: None }),
            save_lock: Mutex::new(()),
            events,
            save_kick: Notify::new(),
            shutdown_tx,
            kick,
            img: Mutex::new(crate::img::Cache::default()),
            chat_client_id: crate::oauth::b64url(&crate::oauth::rand_bytes(12)),
            tv_rpc: Default::default(),
            tv_rpc_us: Default::default(),
            tv_sse: Default::default(),
            rejects: Default::default(),
        })
    }

    pub fn lock(&self) -> MutexGuard<'_, Inner> {
        self.inner.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn log(&self, m: impl AsRef<str>) {
        self.lock().log(m.as_ref());
    }

    /// service.js changed(): rev++, schedule a save, push {event:"state",rev} to /events.
    pub fn change<R>(&self, f: impl FnOnce(&mut Inner) -> R) -> R {
        let (r, rev) = {
            let mut g = self.lock();
            let r = f(&mut g);
            g.rev += 1;
            g.dirty = true;
            (r, g.rev)
        };
        self.save_kick.notify_one();
        self.broadcast(json!({"event": "state", "rev": rev}));
        r
    }

    /// service.js save() without changed(): persist, but no rev bump or push.
    pub fn save_only(&self, f: impl FnOnce(&mut Inner)) {
        {
            let mut g = self.lock();
            f(&mut g);
            g.dirty = true;
        }
        self.save_kick.notify_one();
    }

    /// setPlaying only bumps rev (no save, no push), same as service.js.
    pub fn bump_rev(&self, f: impl FnOnce(&mut Inner)) {
        let mut g = self.lock();
        f(&mut g);
        g.rev += 1;
    }

    pub fn broadcast(&self, v: Value) {
        let _ = self.events.send(v.to_string());
    }

    pub fn request_shutdown(&self) {
        let _ = self.shutdown_tx.send(true);
    }

    /// Write the data file now if anything changed. Safe to call from any thread.
    pub fn flush(&self) -> std::io::Result<bool> {
        let _guard = self.save_lock.lock().unwrap_or_else(|e| e.into_inner());
        let snap = {
            let mut g = self.lock();
            if !g.dirty {
                return Ok(false);
            }
            g.dirty = false;
            g.data.clone()
        };
        match store::save_atomic(&self.cfg.data, &snap) {
            Ok(()) => {
                let mut g = self.lock();
                g.saves += 1;
                g.last_save_error = None;
                Ok(true)
            }
            Err(e) => {
                let mut g = self.lock();
                g.dirty = true;
                g.last_save_error = Some(e.to_string());
                let msg = format!("save failed {}: {}", self.cfg.data.display(), e);
                g.log(&msg);
                Err(e)
            }
        }
    }

    /// Debounced saver: bursts of changes within 150 ms coalesce into one fsync'd write.
    pub async fn saver(self: Arc<Self>) {
        let mut sd = self.shutdown_tx.subscribe();
        loop {
            tokio::select! {
                _ = self.save_kick.notified() => {}
                _ = sd.changed() => break,
            }
            tokio::time::sleep(Duration::from_millis(150)).await;
            let me = self.clone();
            let _ = tokio::task::spawn_blocking(move || me.flush()).await;
        }
    }

    /// Same shape as service.js publicState(): no secrets, only hasSecret / hasSession flags.
    pub fn public_state(&self, i: &Inner) -> Value {
        let port = self.cfg.bind.port();
        let ip = util::lan_ip();
        let d = &i.data;
        let signed_in = util::truthy(d.oauth.get("access_token"));
        let scope = if d.oauth.is_object() { d.oauth.get("scope").cloned().unwrap_or(Value::Null) } else { json!("") };
        json!({
            "rev": i.rev, "port": port, "ip": ip, "url": format!("http://{ip}:{port}"), "server": true,
            "clientId": d.client_id, "hasSecret": !d.client_secret.is_empty(), "redirectMode": d.redirect_mode,
            "redirectLan": format!("http://{ip}:{port}/oauth/callback"),
            "redirectLocal": format!("http://localhost:{port}/oauth/callback"),
            "signedIn": signed_in, "user": d.user, "scope": scope,
            "hasSession": !d.session_token.is_empty(), "followSync": d.follow_sync,
            "channels": d.channels, "playing": i.playing, "dataPath": self.cfg.data.to_string_lossy(),
            "daemon": "kick-daemon", "version": VERSION
        })
    }
}
