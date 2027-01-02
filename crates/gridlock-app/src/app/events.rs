//! Results coming back from worker threads, and the live readings.
use super::*;

impl GridLockApp {
    pub(super) fn poll(&mut self, ctx: &egui::Context) {
        while let Ok(m) = self.rx.try_recv() {
            match m {
                Msg::Scanned(s) => self.on_scanned(s),
                Msg::Telemetry(t) => self.on_telemetry(t),
                Msg::Preview(key, plan) => {
                    if let Some(Dialog::Preview { key: k, plan: p, .. }) = &mut self.dialog
                        && *k == key
                    {
                        *p = Some(plan);
                    }
                }
                Msg::BundlePreview(id, list) => {
                    if let Some(Dialog::Bundle { id: did, items, .. }) = &mut self.dialog
                        && *did == id
                    {
                        *items = Some(list);
                    }
                }
                Msg::Data(key, v) => self.on_data(key, v),
                Msg::Done(r, key) => self.on_done(ctx, r, key),
            }
        }
        self.drain_interceptor();
        self.sample_system();
        self.sample_gpus(ctx);
        // Numbers that move are only on some pages; elsewhere a look now and then is for the download check.
        let counting = matches!(self.dialog, Some(Dialog::KeepDisplay { .. }));
        let secs = if counting || self.panel == Panel::Sysmon || self.gpu_shown() { 1 } else { 3 };
        ctx.request_repaint_after(Duration::from_secs(secs));
    }

    /// The open page shows the graphics card's numbers.
    fn gpu_shown(&self) -> bool {
        matches!(self.panel, Panel::Dashboard | Panel::Overclock | Panel::Nvidia | Panel::Amd | Panel::Sysmon)
    }

    fn on_scanned(&mut self, s: Box<Scan>) {
        if self.ks_tunnel.is_none() {
            self.ks_tunnel = s.vpn.configs.first().cloned();
        }
        self.scan = Some(*s);
    }

    fn on_telemetry(&mut self, t: Vec<Option<Telemetry>>) {
        let util = t.iter().flatten().filter_map(|t| t.util_pct).max();
        push_hist(&mut self.gpu_hist, util.map(|u| u as f32).unwrap_or(0.0));
        // Sparklines run 0–100; temperatures to 110 °C.
        let temp = t.iter().flatten().filter_map(|t| t.temp_c).reduce(f32::max);
        push_hist(&mut self.temp_hist, temp.map_or(0.0, |c| (c / 1.1).min(100.0)));
        self.telemetry = t;
        self.telemetry_inflight = false;
        self.last_telemetry = Some(Instant::now());
    }

    fn on_data(&mut self, key: String, mut v: Value) {
        self.inflight.remove(&key);
        // A load may carry one audit line (e.g. a finished latency test).
        if let Some(a) = v.as_object_mut().and_then(|o| o.remove("audit"))
            && let Some(text) = a["text"].as_str()
        {
            self.events.push((SystemTime::now(), text.to_string(), a["ok"].as_bool().unwrap_or(true)));
        }
        self.data.insert(key, v);
    }

    fn on_done(&mut self, ctx: &egui::Context, r: Response, key: Option<String>) {
        self.busy = None;
        self.events.push((SystemTime::now(), r.message.clone(), r.ok));
        if self.events.len() > 200 {
            self.events.remove(0);
        }
        // Something may have changed: re-read everything but the catalogs.
        self.data.retain(|k, _| crate::data::STATIC_KEYS.contains(&k.as_str()) || k.starts_with("result:"));
        if let Some(k) = key {
            self.data.insert(format!("result:{k}"), serde_json::json!({ "ok": r.ok, "message": r.message, "detail": r.detail }));
        }
        if r.ok && r.detail["pending_display"] == true {
            let secs = r.detail["confirm_secs"].as_u64().unwrap_or(15);
            self.dialog = Some(Dialog::KeepDisplay {
                device: r.detail["device"].as_str().unwrap_or_default().to_string(),
                msg: r.message.clone(),
                until: Instant::now() + Duration::from_secs(secs),
            });
        }
        // The Setup replaces GridLock's files: close so it can.
        if r.ok && r.detail["quit_for_update"] == true {
            ctx.send_viewport_cmd(egui::ViewportCommand::Close);
        }
        if r.ok && r.detail["restart_for_update"] == true {
            self.update_restart = r.detail["version"].as_str().map(str::to_string);
        }
        self.toast = Some((r.message, r.ok, Instant::now()));
        self.rescan(ctx);
    }

    /// Downloads verdicts arrive from its workers.
    fn drain_interceptor(&mut self) {
        for e in gridlock_platform::scan::interceptor::drain() {
            let when = SystemTime::UNIX_EPOCH + Duration::from_secs(e.when);
            let quiet = matches!(e.level, "ok" | "info");
            self.events.push((when, format!("{} — {}", e.action, e.detail), quiet || e.level == "warn"));
            if e.level == "danger" {
                self.toast = Some((e.detail.clone(), false, Instant::now()));
            }
            self.data.remove("quarantine");
            self.data.remove("scan.recent");
            if let Some(v) = e.verdict {
                self.intercepts.push_front(v);
                self.intercepts.truncate(10);
            }
        }
        if self.events.len() > 200 {
            let extra = self.events.len() - 200;
            self.events.drain(..extra);
        }
    }

    /// CPU and RAM every second, disk every 30 s, processes every two.
    fn sample_system(&mut self) {
        if self.last_metrics.elapsed() >= Duration::from_secs(1) {
            if let Some(sys) = &mut self.sys {
                sys.refresh_cpu_usage();
                sys.refresh_memory();
                self.cpu = sys.global_cpu_usage();
                self.mem = (sys.used_memory(), sys.total_memory());
            }
            push_hist(&mut self.cpu_hist, self.cpu);
            let (u, t) = self.mem;
            push_hist(&mut self.mem_hist, if t > 0 { u as f32 / t as f32 * 100.0 } else { 0.0 });
            self.last_metrics = Instant::now();
        }
        if self.last_disk.is_none_or(|t| t.elapsed() >= Duration::from_secs(30)) {
            if let Some(d) = &mut self.disks {
                d.refresh(true);
                self.disk = system_disk(d);
            }
            self.last_disk = Some(Instant::now());
        }
        if self.panel == Panel::Sysmon && !self.procs_paused && self.last_procs.is_none_or(|t| t.elapsed() >= Duration::from_secs(2)) {
            self.refresh_procs();
        }
    }

    fn sample_gpus(&mut self, ctx: &egui::Context) {
        let due = self.last_telemetry.is_none_or(|t| t.elapsed() >= Duration::from_secs(2));
        if self.gpu_shown()
            && due
            && !self.telemetry_inflight
            && let Some(gpus) = self.scan.as_ref().map(|s| s.gpus.clone())
        {
            self.telemetry_inflight = true;
            self.spawn(ctx, move |p| {
                let root = p.sys_root();
                Msg::Telemetry(gpus.iter().map(|g| gridlock_gpu::telemetry(&root, g)).collect())
            });
        }
    }

    pub fn refresh_procs(&mut self) {
        self.last_procs = Some(Instant::now());
        let Some(sys) = &mut self.sys else { return };
        // The default refresh leaves out the owner, so every process looked
        // like another user's; read it once per process.
        use sysinfo::{ProcessRefreshKind, ProcessesToUpdate, UpdateKind};
        let kind = ProcessRefreshKind::nothing()
            .with_memory()
            .with_cpu()
            .with_disk_usage()
            .with_exe(UpdateKind::OnlyIfNotSet)
            .with_user(UpdateKind::OnlyIfNotSet)
            .with_tasks();
        sys.refresh_processes_specifics(ProcessesToUpdate::All, true, kind);
        let me = sysinfo::get_current_pid().ok().and_then(|pid| sys.process(pid)).and_then(|p| p.user_id().cloned());
        let ncpu = sys.cpus().len().max(1) as f32;
        let mut groups: HashMap<String, ProcRow> = HashMap::new();
        for (pid, p) in sys.processes() {
            if p.thread_kind().is_some() {
                continue; // Linux threads are listed as tasks; count the process once.
            }
            let name = p.name().to_string_lossy().into_owned();
            let e = groups.entry(name.clone()).or_insert(ProcRow { name, pids: Vec::new(), cpu: 0.0, mem: 0, mine: true });
            e.pids.push(pid.as_u32());
            e.cpu += p.cpu_usage() / ncpu;
            e.mem += p.memory();
            e.mine &= me.is_some() && p.user_id() == me.as_ref();
        }
        let mut v: Vec<ProcRow> = groups.into_values().collect();
        v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.mem.cmp(&a.mem)));
        self.procs = v;
    }
}

fn push_hist(h: &mut VecDeque<f32>, v: f32) {
    if h.len() == HISTORY {
        h.pop_front();
    }
    h.push_back(v);
}

/// (mount, total, available) of the system drive (`C:\` / `/`).
fn system_disk(d: &sysinfo::Disks) -> Option<(String, u64, u64)> {
    let want = if cfg!(windows) { std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()) + "\\" } else { "/".into() };
    d.into_iter()
        .find(|x| x.mount_point().to_string_lossy().eq_ignore_ascii_case(&want))
        .map(|x| (want.trim_end_matches('\\').to_string(), x.total_space(), x.available_space()))
}
