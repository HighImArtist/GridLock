//! Keeping the line busy while the pings go out.
use super::*;

/// Resolver that answers every lookup with the one edge address the probes use.
#[derive(Debug)]
pub(super) struct Pinned(SocketAddr);

impl ureq::unversioned::resolver::Resolver for Pinned {
    fn resolve(
        &self,
        _uri: &ureq::http::Uri,
        _config: &ureq::config::Config,
        _timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let mut v = self.empty();
        v.push(self.0);
        Ok(v)
    }
}

pub(super) fn agent(ip: IpAddr) -> ureq::Agent {
    // Pinned to the same edge IP the probe uses; SNI/Host stay the real name.
    let cfg = ureq::Agent::config_builder()
        .user_agent(UA)
        .http_status_as_error(false)
        .timeout_connect(Some(Duration::from_secs(4)))
        .timeout_recv_response(Some(Duration::from_secs(6)))
        // Whole-body bound beyond the 40 s cap: a stalled stream can't hang the test.
        .timeout_recv_body(Some(Duration::from_secs(45)))
        .timeout_send_body(Some(Duration::from_secs(45)));
    #[cfg(windows)]
    let cfg = cfg.tls_config(
        ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build(),
    );
    ureq::Agent::with_parts(cfg.build(), ureq::unversioned::transport::DefaultConnector::new(), Pinned(SocketAddr::new(ip, 443)))
}

/// State shared by one direction's load streams.
#[derive(Default)]
pub(crate) struct LoadShared {
    pub(super) stop: AtomicBool,
    /// App-level bytes (download: received; upload: handed to the HTTP body —
    /// not proof of delivery, so only a fallback/diagnostic).
    pub(crate) bytes: AtomicU64,
    /// Every failed request or read: transport, TLS, reset, timeout, HTTP status.
    pub(crate) errors: AtomicU32,
    /// The subset of `errors` that were HTTP error statuses (refusal, 429…).
    pub(super) status_errors: AtomicU32,
    pub(super) http_status: AtomicU16,
    pub(super) last_error: Mutex<Option<String>>,
    /// Cloudflare answered 429: every stream stops at once (retrying only makes
    /// the block longer) and the phase ends.
    pub(crate) rate_limited: AtomicBool,
    /// Its Retry-After, in seconds (0 = not given).
    pub(crate) retry_after_s: AtomicU32,
}

impl LoadShared {
    fn note(&self, what: String) {
        if self.stop.load(Ordering::Relaxed) {
            return; // our own abort at phase end, not a failure
        }
        self.errors.fetch_add(1, Ordering::Relaxed);
        if let Ok(mut l) = self.last_error.lock() {
            *l = Some(clip(&what));
        }
    }
    fn note_ureq(&self, e: &ureq::Error) {
        self.note(e.to_string());
    }
    /// An HTTP error status (refusal, 429…). True when the response is usable.
    fn check_status(&self, resp: &ureq::http::Response<ureq::Body>) -> bool {
        let code = resp.status().as_u16();
        if code < 400 {
            return true;
        }
        if !self.stop.load(Ordering::Relaxed) {
            self.http_status.store(code, Ordering::Relaxed);
            self.status_errors.fetch_add(1, Ordering::Relaxed);
            if code == 429 {
                let secs = resp.headers().get("Retry-After").and_then(|v| v.to_str().ok()).and_then(parse_retry_after).unwrap_or(0);
                self.retry_after_s.store(secs.min(u32::MAX as u64) as u32, Ordering::Relaxed);
                self.rate_limited.store(true, Ordering::Relaxed);
            }
        }
        self.note(format!("HTTP {code}"));
        false
    }
}

pub(crate) struct Load {
    pub(crate) sh: Arc<LoadShared>,
    pub(super) handles: Vec<JoinHandle<()>>,
}

impl Load {
    pub(crate) fn finish(self) -> Arc<LoadShared> {
        self.sh.stop.store(true, Ordering::Relaxed);
        for h in self.handles {
            let _ = h.join();
        }
        self.sh
    }
}

pub(crate) fn start_download(ip: IpAddr) -> Load {
    let sh = Arc::new(LoadShared::default());
    let url = format!("https://{HOST}/__down?bytes={DOWN_REQ_BYTES}");
    let handles = (0..DOWN_STREAMS)
        .map(|_| {
            let (sh, url) = (sh.clone(), url.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                let mut buf = vec![0u8; 256 * 1024];
                while !sh.stop.load(Ordering::Relaxed)
                    && !sh.rate_limited.load(Ordering::Relaxed)
                    && sh.bytes.load(Ordering::Relaxed) < DOWN_BYTES_CAP
                {
                    match a.get(&url).call() {
                        Ok(resp) if !sh.check_status(&resp) => {
                            if !sh.rate_limited.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(300));
                            }
                        }
                        Ok(resp) => {
                            let mut r = resp.into_body().into_reader();
                            while !sh.stop.load(Ordering::Relaxed) {
                                match r.read(&mut buf) {
                                    Ok(0) => break,
                                    Ok(n) => {
                                        sh.bytes.fetch_add(n as u64, Ordering::Relaxed);
                                    }
                                    Err(e) => {
                                        sh.note(format!("read: {}", e.kind()));
                                        break;
                                    }
                                }
                            }
                        }
                        Err(e) => {
                            sh.note_ureq(&e);
                            if !sh.rate_limited.load(Ordering::Relaxed) {
                                std::thread::sleep(Duration::from_millis(300));
                            }
                        }
                    }
                }
            })
        })
        .collect();
    Load { sh, handles }
}

/// Request body for an upload stream: slices of one shared pre-filled buffer (no
/// per-request generation), aborting the request as soon as the phase stops.
pub(super) struct UpBody {
    pub(super) data: Arc<Vec<u8>>,
    pub(super) pos: usize,
    pub(super) sh: Arc<LoadShared>,
}

impl Read for UpBody {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        if self.sh.stop.load(Ordering::Relaxed) {
            return Err(std::io::Error::other("phase stopped"));
        }
        let n = buf.len().min(self.data.len() - self.pos).min(64 * 1024);
        buf[..n].copy_from_slice(&self.data[self.pos..self.pos + n]);
        self.pos += n;
        self.sh.bytes.fetch_add(n as u64, Ordering::Relaxed);
        Ok(n)
    }
}

pub(crate) fn start_upload(ip: IpAddr) -> Load {
    let sh = Arc::new(LoadShared::default());
    // Incompressible-looking filler, generated once (xorshift).
    let mut x: u32 = 0x9E37_79B9;
    let data: Arc<Vec<u8>> = Arc::new(
        (0..UP_BODY_BYTES)
            .map(|_| {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                x as u8
            })
            .collect(),
    );
    let url = format!("https://{HOST}/__up");
    let handles = (0..UP_STREAMS)
        .map(|_| {
            let (sh, url, data) = (sh.clone(), url.clone(), data.clone());
            std::thread::spawn(move || {
                let a = agent(ip);
                while !sh.stop.load(Ordering::Relaxed)
                    && !sh.rate_limited.load(Ordering::Relaxed)
                    && sh.bytes.load(Ordering::Relaxed) < UP_BYTES_CAP
                {
                    let body = UpBody { data: data.clone(), pos: 0, sh: sh.clone() };
                    let res = a
                        .post(&url)
                        .header("Content-Type", "application/octet-stream")
                        .header("Content-Length", UP_BODY_BYTES.to_string())
                        .send(ureq::SendBody::from_owned_reader(body));
                    let failed = match res {
                        Ok(resp) => !sh.check_status(&resp),
                        Err(e) => {
                            sh.note_ureq(&e);
                            true
                        }
                    };
                    if failed && !sh.stop.load(Ordering::Relaxed) && !sh.rate_limited.load(Ordering::Relaxed) {
                        std::thread::sleep(Duration::from_millis(300));
                    }
                }
            })
        })
        .collect();
    Load { sh, handles }
}
