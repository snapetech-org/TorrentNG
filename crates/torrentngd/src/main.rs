use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{
    atomic::{AtomicU64, Ordering},
    Arc,
};
use std::time::Instant;

use anyhow::Context;
use axum::{
    body::Body,
    extract::{ConnectInfo, MatchedPath, State},
    http::{header, HeaderMap, HeaderName, HeaderValue, Request, StatusCode},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    Router,
};
use tokio::sync::{oneshot, Notify, RwLock, Semaphore};
use tower_http::services::{ServeDir, ServeFile};
use tracing::info;

#[cfg(feature = "compat-deluge")]
use rt_api_deluge::AppState as DelugeState;
use rt_api_model::{
    api_token_allowed, bearer_token as model_bearer_token, csrf_request_allowed,
    has_browser_request_headers, session_cookie_value, ApiRuntimeMetrics,
    MAX_API_URI_BYTES as MAX_REQUEST_URI_BYTES,
};
use rt_api_native::state::{AppState as TorrentNgApiState, AuthCredentials};
use rt_api_qbit::router::{qbit_router_factory, QbitMount};
use rt_api_qbit::state::AppState as QbitState;
#[cfg(feature = "compat-transmission")]
use rt_api_transmission::AppState as TransmissionState;
use rt_config::Config;
use rt_engine::Engine;
use rt_session::SessionRegistry;

mod automation;
mod export;
mod migrate;
mod remote;
mod requirements;
#[cfg(target_os = "linux")]
mod startup_pages;
#[cfg(windows)]
mod wfp;

// `tikv-jemalloc-sys` reads this compile-time config before main(). It only
// applies when Jemalloc is selected as the global allocator.
#[cfg(all(target_os = "linux", feature = "jemalloc-allocator"))]
#[allow(non_upper_case_globals)]
#[export_name = "_rjem_malloc_conf"]
static malloc_conf: Option<&'static std::ffi::c_char> = Some(unsafe {
    union CCharRef {
        byte: &'static u8,
        c_char: &'static std::ffi::c_char,
    }

    CCharRef {
        byte: &b"thp:never\0"[0],
    }
    .c_char
});

#[cfg(any(
    all(feature = "system-allocator", feature = "jemalloc-allocator"),
    all(feature = "system-allocator", feature = "mimalloc-allocator"),
    all(feature = "jemalloc-allocator", feature = "mimalloc-allocator"),
    not(any(
        feature = "system-allocator",
        feature = "jemalloc-allocator",
        feature = "mimalloc-allocator"
    ))
))]
compile_error!("select exactly one TorrentNG allocator feature");

// System is the default. Alternative allocators are opt-in so measurements and
// allocator-specific metrics cannot silently describe a different heap.
#[cfg(feature = "system-allocator")]
#[global_allocator]
static GLOBAL: std::alloc::System = std::alloc::System;

#[cfg(all(target_os = "linux", feature = "jemalloc-allocator"))]
#[global_allocator]
static GLOBAL: tikv_jemallocator::Jemalloc = tikv_jemallocator::Jemalloc;

#[cfg(all(target_os = "linux", feature = "mimalloc-allocator"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

#[cfg(target_os = "linux")]
fn parse_thp_disable_setting(value: Option<&[u8]>) -> Option<bool> {
    match value {
        None => Some(true),
        Some(value)
            if [b"1".as_slice(), b"true", b"yes", b"on"]
                .iter()
                .any(|accepted| value.eq_ignore_ascii_case(accepted)) =>
        {
            Some(true)
        }
        Some(value)
            if [b"0".as_slice(), b"false", b"no", b"off"]
                .iter()
                .any(|accepted| value.eq_ignore_ascii_case(accepted)) =>
        {
            Some(false)
        }
        Some(_) => None,
    }
}

#[cfg(target_os = "linux")]
fn disable_transparent_huge_pages() {
    const ENV_NAME: &[u8] = b"TORRENTNGD_DISABLE_THP\0";
    // PR_SET_THP_DISABLE is 41 in linux/prctl.h. libc does not expose it for
    // every Linux C library target, so use the stable Linux ABI value here.
    const PR_SET_THP_DISABLE: libc::c_long = 41;

    // Read getenv directly and avoid creating a Rust String before the process
    // THP policy is applied; a first small allocation can itself fault a huge
    // page when the host's global THP mode is `always`.
    let value = unsafe {
        let value = libc::getenv(ENV_NAME.as_ptr().cast());
        if value.is_null() {
            None
        } else {
            Some(std::ffi::CStr::from_ptr(value).to_bytes())
        }
    };
    let (disable, invalid_setting) = match parse_thp_disable_setting(value) {
        Some(disable) => (disable, false),
        None => (true, true),
    };
    if !disable {
        return;
    }

    // SAFETY: the Linux prctl syscall takes PR_SET_THP_DISABLE followed by
    // the disable flag and three zero arguments. It is process-local and needs
    // no elevated privileges.
    let result = unsafe {
        libc::syscall(
            libc::SYS_prctl,
            PR_SET_THP_DISABLE,
            1 as libc::c_long,
            0 as libc::c_long,
            0 as libc::c_long,
            0 as libc::c_long,
        )
    };
    if result == -1 {
        eprintln!(
            "torrentngd: could not disable transparent huge pages for this process: {}",
            std::io::Error::last_os_error()
        );
    }
    if invalid_setting {
        eprintln!("torrentngd: invalid TORRENTNGD_DISABLE_THP value; disabling THP");
    }
}

// Keep the default runtime footprint small; deployments can explicitly raise
// the worker count for workloads that benefit from more async concurrency.
const DEFAULT_MAX_TOKIO_WORKER_THREADS: usize = 1;

const ENABLED_API_SURFACES: &[&str] = &[
    "native",
    "qBittorrent",
    #[cfg(feature = "compat-transmission")]
    "Transmission",
    #[cfg(feature = "compat-deluge")]
    "Deluge",
];

fn tokio_worker_threads_for(
    override_value: Option<&str>,
    available_parallelism: Option<usize>,
) -> anyhow::Result<usize> {
    if let Some(value) = override_value {
        let workers = value
            .parse::<usize>()
            .context("TOKIO_WORKER_THREADS must be a positive integer")?;
        anyhow::ensure!(
            workers > 0,
            "TOKIO_WORKER_THREADS must be greater than zero"
        );
        return Ok(workers);
    }

    Ok(available_parallelism
        .unwrap_or(1)
        .clamp(1, DEFAULT_MAX_TOKIO_WORKER_THREADS))
}

fn configured_tokio_worker_threads() -> anyhow::Result<usize> {
    let override_value = match std::env::var("TOKIO_WORKER_THREADS") {
        Ok(value) => Some(value),
        Err(std::env::VarError::NotPresent) => None,
        Err(std::env::VarError::NotUnicode(_)) => {
            anyhow::bail!("TOKIO_WORKER_THREADS must be valid Unicode")
        }
    };
    let available_parallelism = std::thread::available_parallelism()
        .ok()
        .map(std::num::NonZeroUsize::get);
    tokio_worker_threads_for(override_value.as_deref(), available_parallelism)
}

/// Bound request handlers that can fan out into engine/database work. The
/// limit is deliberately enforced at the daemon boundary so all mounted API
/// facades share one budget instead of each compatibility router admitting
/// its own workload.
const MAX_CONCURRENT_DAEMON_REQUESTS: usize = 256;

#[derive(Clone)]
struct DaemonAuthGate {
    grants: Arc<rt_api_native::access::Grants>,
    api_tokens: Arc<Vec<String>>,
    local_webui_session_token: Option<Arc<str>>,
}

fn apply_daemon_guards(app: Router, auth: DaemonAuthGate, limiter: Arc<Semaphore>) -> Router {
    // Router::layer walks every endpoint and boxes the result. Build the
    // stack once in request order. Keep it inside routing for MatchedPath
    // and include the static fallback and method-not-allowed responses.
    app.layer(
        tower::ServiceBuilder::new()
            .layer(middleware::from_fn_with_state(
                limiter,
                request_concurrency_guard,
            ))
            .layer(middleware::from_fn_with_state(auth, daemon_auth_guard))
            .layer(middleware::from_fn(request_log))
            .layer(middleware::from_fn(request_uri_guard)),
    )
}

/// In deferred mode build each qBit prefix once on first use, without I/O.
/// Both mounts share the request limiter and the factory's upload limit.
/// Select before routing so the original URI, MatchedPath and ConnectInfo
/// are available to the same layers in either mode.
fn daemon_routes(
    core: Router,
    build_qbit: impl Fn(QbitMount) -> Router + Clone + Send + Sync + 'static,
    static_dir: PathBuf,
    auth: DaemonAuthGate,
    limiter: Arc<Semaphore>,
    lazy: bool,
) -> impl Fn(&str) -> Router + Clone {
    let guard = move |app: Router| {
        let files = ServeDir::new(&static_dir)
            .not_found_service(ServeFile::new(static_dir.join("index.html")));
        apply_daemon_guards(
            app.fallback_service(files),
            auth.clone(),
            Arc::clone(&limiter),
        )
    };
    let (core, deferred) = if lazy {
        let core = guard(core);
        let qbit = [QbitMount::Standard, QbitMount::Prefixed].map(|mount| {
            let build = build_qbit.clone();
            let guard = guard.clone();
            std::sync::LazyLock::new(move || guard(build(mount)))
        });
        (core, Some(Arc::new(qbit)))
    } else {
        (guard(core.merge(build_qbit(QbitMount::Both))), None)
    };
    move |path| {
        if let Some(qbit) = &deferred {
            if path.starts_with("/api/v2/") {
                return std::sync::LazyLock::force(&qbit[0]).clone();
            }
            if path.starts_with("/api/qb/v2/") {
                return std::sync::LazyLock::force(&qbit[1]).clone();
            }
        }
        core.clone()
    }
}

fn install_panic_payload_redacting_hook() {
    use std::io::Write as _;

    std::panic::set_hook(Box::new(|panic| {
        let mut stderr = std::io::stderr().lock();
        if let Some(location) = panic.location() {
            let _ = writeln!(
                stderr,
                "TorrentNG panic at {}:{}:{}; panic payload omitted",
                location.file(),
                location.line(),
                location.column()
            );
        } else {
            let _ = writeln!(stderr, "TorrentNG panic; panic payload omitted");
        }
    }));
}

// Keep the macOS startup protocol covered on every test runner.
#[cfg(any(target_os = "macos", test))]
fn pf_preflight(
    adapter: &str,
    supervisor: Option<&str>,
    mut pipe: impl std::io::Read,
) -> anyhow::Result<()> {
    anyhow::ensure!(
        supervisor == Some(adapter),
        "start with the macOS PF supervisor"
    );
    let mut preflight = [0u8; 4];
    pipe.read_exact(&mut preflight)?;
    anyhow::ensure!(preflight == *b"PF1\n", "PF preflight missing");
    Ok(())
}

#[test]
fn pf_requires_the_configured_tunnel_and_a_complete_handshake() {
    for (supervisor, message) in [
        (None, "PF1\n"),
        (Some("utun5"), "PF1\n"),
        (Some("utun3"), "PF"),
        (Some("utun3"), "PF2\n"),
    ] {
        assert!(pf_preflight("utun3", supervisor, message.as_bytes()).is_err());
    }
    assert!(pf_preflight("utun3", Some("utun3"), "PF1\n".as_bytes()).is_ok());
}

fn main() -> anyhow::Result<()> {
    #[cfg(target_os = "linux")]
    disable_transparent_huge_pages();
    install_panic_payload_redacting_hook();
    let worker_threads = configured_tokio_worker_threads()?;
    tokio::runtime::Builder::new_multi_thread()
        .worker_threads(worker_threads)
        .enable_all()
        .build()
        .context("failed to build Tokio runtime")?
        .block_on(torrentngd_main(worker_threads))
}

fn merge_compatibility_routers(
    app: Router,
    transmission_router: Option<Router>,
    deluge_router: Option<Router>,
) -> Router {
    #[cfg(feature = "compat-transmission")]
    let app = match transmission_router {
        Some(router) => app.merge(router),
        None => app,
    };
    #[cfg(not(feature = "compat-transmission"))]
    let _ = transmission_router;

    #[cfg(feature = "compat-deluge")]
    let app = match deluge_router {
        Some(router) => app.merge(router),
        None => app,
    };
    #[cfg(not(feature = "compat-deluge"))]
    let _ = deluge_router;

    app
}

async fn torrentngd_main(tokio_worker_threads: usize) -> anyhow::Result<()> {
    let argv: Vec<String> = std::env::args().collect();
    match argv.get(1).map(String::as_str) {
        Some("-h" | "--help" | "help") => {
            print_help();
            return Ok(());
        }
        Some("-V" | "--version" | "version") => {
            println!("torrentngd {}", rt_api_model::BUILD_VERSION);
            return Ok(());
        }
        Some("migrate") => {
            let rest = argv[2..].to_vec();
            return tokio::task::spawn_blocking(move || migrate::run(&rest))
                .await
                .map_err(|error| {
                    anyhow::Error::msg(rt_engine::task_join_error_summary(
                        "migrate command",
                        &error,
                    ))
                })?;
        }
        Some("export") => {
            let rest = argv[2..].to_vec();
            return tokio::task::spawn_blocking(move || export::run(&rest))
                .await
                .map_err(|error| {
                    anyhow::Error::msg(rt_engine::task_join_error_summary("export command", &error))
                })?;
        }
        #[cfg(windows)]
        Some("vpn") => {
            return match &argv[2..] {
                [cmd, alias] if matches!(cmd.as_str(), "install" | "verify") => {
                    wfp::apply(cmd, alias)
                }
                [cmd] if cmd == "remove" => wfp::apply(cmd, ""),
                _ => anyhow::bail!(
                    "usage: torrentngd vpn install|verify ADAPTER or torrentngd vpn remove"
                ),
            };
        }
        Some("automation") => {
            return automation::inspect(&load_config()?.daemon.session_dir, &argv[2..])
        }
        Some("auth-token") => {
            let config = load_config()?;
            let (_, credentials, _) = resolve_auth_credentials(&config)?;
            write_auth_credentials_to_terminal(&credentials)?;
            return Ok(());
        }
        _ => {}
    }

    let mut config = load_base_config()?;
    if let Some(dns) = config.network.vpn_dns_https.as_deref() {
        rt_engine::configure_guarded_dns(dns)?;
    }
    if let Some(adapter) = config.network.vpn_interface.as_deref() {
        anyhow::ensure!(
            !adapter.is_empty() && config.network.vpn_dns_https.is_some(),
            "VPN enforcement requires an adapter and vpn_dns_https"
        );
        anyhow::ensure!(
            config
                .daemon
                .api_bind
                .parse::<SocketAddr>()?
                .ip()
                .is_loopback(),
            "native VPN mode requires a loopback API"
        );
        #[cfg(windows)]
        wfp::apply("verify", adapter)?;
        #[cfg(target_os = "macos")]
        {
            use std::io::Read;
            pf_preflight(
                adapter,
                std::env::var("TNG_PF_SUPERVISED").ok().as_deref(),
                std::io::stdin(),
            )?;
            // The supervisor owns the only write end. Do not orphan an
            // unsupervised process if it is killed or loses its PF monitor.
            std::thread::Builder::new()
                .name("pf-supervisor".into())
                .spawn(|| {
                    let mut eof = [0u8; 1];
                    let _ = std::io::stdin().read_exact(&mut eof);
                    std::process::exit(78);
                })?;
        }
        #[cfg(not(any(windows, target_os = "macos")))]
        anyhow::bail!(
            "native VPN interface policy is unavailable here. Use a guarded service on Linux"
        );
    }
    // Serialize startup with offline cutover, including Desktop's regenerated config.
    let _owners = ownership::acquire(&mut config)?;
    let config = Arc::new(config);
    let jobs = automation::Plan::load()?;
    let resources =
        requirements::Requirements::from_env().context("checking required resources")?;
    let api_addr: SocketAddr = config
        .daemon
        .api_bind
        .parse()
        .context("invalid api_bind address")?;
    if let Some(requirements) = &resources {
        requirements.check_api(api_addr, &config.auth.api_tokens)?;
    }
    let public_bind = !api_addr.ip().is_loopback();
    let local_webui_session_token = if config.auth.api_tokens.is_empty() {
        Some(format!("tng-local-{}", uuid::Uuid::new_v4().simple()))
    } else {
        None
    };
    rt_logging::init(&config.logging, Some(&config.daemon.log_level));
    if config.metrics.include_torrent_ids {
        tracing::warn!(
            component = "metrics",
            operation = "startup",
            "raw torrent identifiers are enabled in Prometheus labels; prefer the default hashed labels"
        );
    }
    info!(
        component = "daemon",
        operation = "startup",
        version = rt_api_model::BUILD_VERSION,
        api_bind = %config.daemon.api_bind,
        listen_port = config.network.listen_port,
        tokio_worker_threads,
        compatibility_apis = ?ENABLED_API_SURFACES,
        "torrentngd starting"
    );

    // Ensure session directory exists
    rt_storage::create_dir_all_no_follow(&config.daemon.session_dir)
        .with_context(|| format!("creating session_dir {:?}", config.daemon.session_dir))?;

    let (configured_auth_credentials, auth_credentials, auth_settings_path) =
        resolve_auth_credentials(&config)?;

    // Resolve (and persist, if not already done) this install's tracker
    // peer id before any engine/tracker task can observe it. Must run
    // before Engine::start. See docs/TRACKER-IDENTITY.md.
    rt_engine::peer_id::init(&config.daemon.session_dir);

    // Shared in-memory session registry
    let registry = Arc::new(RwLock::new(SessionRegistry::new()));

    let grants = match std::env::var_os("TORRENTNG_SCOPED_TOKENS_FILE") {
        Some(path) => rt_api_native::access::Grants::load(
            std::path::Path::new(&path),
            &config.auth.api_tokens,
        )
        .map_err(|message| anyhow::anyhow!(message))?,
        None => rt_api_native::access::Grants::default(),
    };
    let grants = Arc::new(grants);
    let remote_playback = std::env::var_os("TORRENTNG_SCOPED_TOKENS_FILE").is_some()
        || std::env::var("TORRENTNG_PAIRING").as_deref() == Ok("1");
    automation::watch_playback(
        config.storage.playback_marker.clone(),
        config.storage.playback_audio,
        remote_playback.then(|| grants.clone()),
    )?;
    // Start the engine (TCP listener + torrent task supervisor)
    let engine_handle = Engine::start(Arc::clone(&config), Arc::clone(&registry))
        .await
        .context("starting engine")?;

    // Build the API routers
    let api_metrics = ApiRuntimeMetrics::new();
    let mut torrentng_api_state = TorrentNgApiState::with_engine_and_tokens_metrics_config(
        Arc::clone(&registry),
        engine_handle.clone(),
        config.auth.api_tokens.clone(),
        Arc::clone(&api_metrics),
        config.metrics.include_torrent_ids,
    );
    torrentng_api_state.grants = grants.clone();
    if let Some(path) = std::env::var_os("TORRENTNG_SCOPED_TOKENS_FILE") {
        let path = PathBuf::from(path);
        let admins = config.auth.api_tokens.clone();
        let roles = Arc::clone(&grants);
        std::thread::Builder::new()
            .name("token-reload".into())
            .spawn(move || {
                let mut failed = false;
                loop {
                    std::thread::sleep(std::time::Duration::from_secs(1));
                    let result = roles.reload(&path, &admins);
                    if result.is_err() && !failed {
                        tracing::warn!("scoped tokens unavailable, scoped access suspended");
                    } else if result.is_ok() && failed {
                        tracing::info!("scoped tokens restored");
                    }
                    failed = result.is_err();
                }
            })
            .context("starting scoped credential reload")?;
    }
    torrentng_api_state.egress_policy =
        rt_engine::OutboundEgressPolicy::from_config(&config.tracker);
    torrentng_api_state.configure_auth_credentials(
        auth_credentials,
        configured_auth_credentials,
        auth_settings_path,
        public_bind,
        local_webui_session_token.clone(),
    );
    let jobs = jobs.map(|plan| (plan, torrentng_api_state.clone()));
    let torrentng_api_router =
        rt_api_native::router::build_router(torrentng_api_state).merge(remote::router(
            &config.daemon.session_dir,
            &config.auth.api_tokens,
            grants.clone(),
        )?);

    let shutdown_notify = Arc::new(Notify::new());
    let resource_failure = Arc::new(std::sync::atomic::AtomicBool::new(false));
    #[cfg(windows)]
    if let Some(adapter) = config.network.vpn_interface.clone() {
        let stop = shutdown_notify.clone();
        let failed = resource_failure.clone();
        std::thread::Builder::new()
            .name("wfp-monitor".into())
            .spawn(move || loop {
                std::thread::sleep(std::time::Duration::from_secs(2));
                if wfp::apply("verify", &adapter).is_err() {
                    tracing::error!("VPN interface or WFP policy is unavailable. Shutting down");
                    failed.store(true, Ordering::Release);
                    stop.notify_one();
                    break;
                }
            })?;
    }
    if let Some(resources) = resources {
        if let Err(error) =
            resources.monitor(Arc::clone(&shutdown_notify), Arc::clone(&resource_failure))
        {
            engine_handle.shutdown().await;
            return Err(error.context("starting required resource checks"));
        }
    }
    let mut qbit_state = QbitState::with_engine_and_tokens_and_metrics(
        Arc::clone(&registry),
        engine_handle.clone(),
        config.auth.api_tokens.clone(),
        Arc::clone(&api_metrics),
    );
    qbit_state.egress_policy = rt_engine::OutboundEgressPolicy::from_config(&config.tracker);
    qbit_state.shutdown = Some(Arc::clone(&shutdown_notify));

    #[cfg(feature = "compat-transmission")]
    let transmission_router = {
        let mut transmission_state = TransmissionState::with_engine_and_tokens(
            Arc::clone(&registry),
            engine_handle.clone(),
            config.auth.api_tokens.clone(),
        );
        if let Err(error) = transmission_state.restore_persisted_state().await {
            engine_handle.shutdown().await;
            return Err(
                anyhow::Error::msg(error).context("restoring Transmission compatibility state")
            );
        }
        transmission_state.shutdown = Some(Arc::clone(&shutdown_notify));
        Some(rt_api_transmission::build_transmission_router(
            transmission_state,
        ))
    };
    #[cfg(not(feature = "compat-transmission"))]
    let transmission_router = None;

    #[cfg(feature = "compat-deluge")]
    let deluge_router = {
        let mut deluge_state = DelugeState::with_engine_and_tokens(
            Arc::clone(&registry),
            engine_handle.clone(),
            config.auth.api_tokens.clone(),
        );
        deluge_state.shutdown = Some(Arc::clone(&shutdown_notify));
        Some(rt_api_deluge::build_deluge_router(deluge_state))
    };
    #[cfg(not(feature = "compat-deluge"))]
    let deluge_router = None;

    let static_dir = static_dir();
    let static_index = static_dir.join("index.html");
    if static_index.exists() {
        info!(
            component = "http",
            operation = "static_webui",
            static_dir = %static_dir.display(),
            "serving WebUI assets"
        );
    } else {
        tracing::warn!(
            component = "http",
            operation = "static_webui",
            static_dir = %static_dir.display(),
            "WebUI index.html not found; API will run but / will return 404"
        );
    }

    let core =
        merge_compatibility_routers(torrentng_api_router, transmission_router, deluge_router);
    let select = daemon_routes(
        core,
        qbit_router_factory(qbit_state),
        static_dir,
        DaemonAuthGate {
            grants,
            api_tokens: Arc::new(config.auth.api_tokens.clone()),
            local_webui_session_token: local_webui_session_token.map(Arc::from),
        },
        Arc::new(Semaphore::new(MAX_CONCURRENT_DAEMON_REQUESTS)),
        std::env::var("TNG_DAEMON_LAZY_QBIT").as_deref() == Ok("1"),
    );
    let app = tower::service_fn(move |request: Request<Body>| {
        let mut router = select(request.uri().path());
        tower::Service::call(&mut router, request)
    });
    // One optional reclaim at the end of route construction. Never trim
    // on a request, a transfer or a timer. Other allocators are untouched.
    #[cfg(all(target_os = "linux", target_env = "gnu", feature = "system-allocator"))]
    if std::env::var("TNG_DAEMON_TRIM_STARTUP").as_deref() == Ok("1") {
        // SAFETY: glibc's thread-safe malloc_trim takes no pointers and
        // can only release unused pages. Failure is harmless.
        unsafe { libc::malloc_trim(0) };
    }

    // Only before the API starts serving. No timer or per-transfer reclaim.
    #[cfg(target_os = "linux")]
    if std::env::var("TNG_DAEMON_TEXT_RECLAIM").as_deref() == Ok("1") {
        let released = startup_pages::release().unwrap_or(false);
        info!(component = "startup", released, "executable text reclaim");
    }

    let listener = match tokio::net::TcpListener::bind(api_addr)
        .await
        .with_context(|| format!("binding API to {api_addr}"))
    {
        Ok(listener) => listener,
        Err(error) => {
            engine_handle.shutdown().await;
            return Err(error);
        }
    };

    let bound = listener.local_addr()?;
    if api_addr.port() == 0 && api_addr.ip().is_loopback() {
        if let Some(ready) = std::env::var_os("TORRENTNGD_DESKTOP_READY") {
            use std::io::Write;
            let report = || -> std::io::Result<()> {
                let mut file = rt_storage::create_new_file_no_follow(std::path::Path::new(&ready))?;
                writeln!(file, "{}", bound.port())
            };
            if let Err(e) = report() {
                engine_handle.shutdown().await;
                return Err(e).context("reporting bound Desktop port");
            }
        }
    }
    info!(component="http",operation="listen",addr=%bound,"API listening");

    let scheduler = if let Some((plan, state)) = jobs {
        match plan.launch(state, &config.daemon.session_dir) {
            Ok(sender) => Some(sender),
            Err(err) => {
                engine_handle.shutdown().await;
                return Err(err.context("starting automation"));
            }
        }
    } else {
        None
    };
    let (shutdown_started_tx, shutdown_started_rx) = oneshot::channel();
    let api_shutdown_started = Arc::new(Notify::new());
    let shutdown_started_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    // A bundled Desktop owns the write end of an anonymous pipe. EOF also
    // covers a hard-killed parent, including Windows without a console.
    if std::env::var_os("TORRENTNGD_DESKTOP_PARENT_PIPE").as_deref()
        == Some(std::ffi::OsStr::new("1"))
    {
        let closed = Arc::clone(&shutdown_notify);
        std::thread::Builder::new()
            .name("desktop-parent".into())
            .spawn(move || {
                use std::io::Read;
                let mut byte = [0u8; 1];
                loop {
                    match std::io::stdin().read(&mut byte) {
                        Ok(0) => break,
                        Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
                        Err(_) => break,
                        _ => {}
                    }
                }
                closed.notify_one();
            })?;
    }
    let shutdown_task = tokio::spawn(shutdown_signal(
        engine_handle.clone(),
        shutdown_notify,
        shutdown_started_tx,
        Arc::clone(&api_shutdown_started),
        Arc::clone(&shutdown_started_flag),
    ));
    let api_shutdown_grace =
        std::time::Duration::from_secs(config.daemon.shutdown_timeout_secs.max(1));
    let mut serve = Box::pin(async move {
        axum::serve(
            listener,
            axum::ServiceExt::into_make_service_with_connect_info::<SocketAddr>(app),
        )
        .with_graceful_shutdown(async move {
            let _ = shutdown_started_rx.await;
        })
        .await
    });
    let serve_result = tokio::select! {
        result = &mut serve => result,
        _ = async {
            api_shutdown_started.notified().await;
            tokio::time::sleep(api_shutdown_grace).await;
        } => {
            tracing::warn!(
                component = "http",
                operation = "shutdown",
                result = "timeout",
                timeout_secs = api_shutdown_grace.as_secs(),
                "API connections did not drain before the shutdown deadline"
            );
            Err(std::io::Error::new(
                std::io::ErrorKind::TimedOut,
                "API graceful shutdown timed out",
            ))
        }
    };
    // A timed-out server future owns the active connection tasks. Drop it
    // before waiting on the engine so long-lived SSE/WebSocket clients cannot
    // keep the daemon process alive after the API deadline.
    drop(serve);
    drop(scheduler);
    if serve_result.is_err() && !shutdown_started_flag.load(Ordering::Acquire) {
        // A server failure can occur without a signal. Do not leave the
        // signal waiter detached while the main task performs the fallback
        // engine shutdown below.
        shutdown_task.abort();
    }
    // The signal task starts engine shutdown before Axum drains existing
    // connections, then this idempotent call ensures the main task joins the
    // same bounded shutdown operation on both normal and error exits.
    engine_handle.shutdown().await;
    let _ = shutdown_task.await;
    if resource_failure.load(Ordering::Acquire) {
        anyhow::bail!("required resources lost, restore the volume or network and restart");
    }
    if let Err(error) = serve_result {
        return Err(anyhow::Error::new(error).context("API server error"));
    }

    Ok(())
}

#[cfg(any(unix, windows))]
fn write_auth_credentials_to_terminal(credentials: &AuthCredentials) -> anyhow::Result<()> {
    use std::io::Write as _;

    #[cfg(unix)]
    let mut terminal = std::fs::OpenOptions::new()
        .write(true)
        .open("/dev/tty")
        .context(
            "auth-token requires an interactive terminal; credentials were not written to stdout",
        )?;

    #[cfg(windows)]
    let mut terminal = std::fs::OpenOptions::new()
        .write(true)
        .open("CONOUT$")
        .context(
            "auth-token requires an interactive terminal; credentials were not written to stdout",
        )?;

    writeln!(terminal, "WebUI username: {}", credentials.username)?;
    writeln!(terminal, "WebUI password: {}", credentials.password)?;
    writeln!(
        terminal,
        "Configured API tokens can also be used in either login field."
    )?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
fn write_auth_credentials_to_terminal(_credentials: &AuthCredentials) -> anyhow::Result<()> {
    anyhow::bail!("auth-token requires an interactive terminal on this platform")
}

async fn shutdown_signal(
    engine: rt_engine::EngineHandle,
    shutdown_notify: Arc<Notify>,
    shutdown_started: oneshot::Sender<()>,
    api_shutdown_started: Arc<Notify>,
    shutdown_started_flag: Arc<std::sync::atomic::AtomicBool>,
) {
    #[cfg(unix)]
    {
        use tokio::signal::unix::{signal, SignalKind};
        let mut sigterm = signal(SignalKind::terminate()).ok();
        tokio::select! {
            result = tokio::signal::ctrl_c() => {
                if result.is_ok() {
                    info!(
                        component = "daemon",
                        operation = "shutdown_signal",
                        signal = "ctrl-c",
                        "received shutdown signal"
                    );
                }
            }
            _ = async {
                if let Some(signal) = sigterm.as_mut() {
                    signal.recv().await;
                } else {
                    std::future::pending::<()>().await;
                }
            } => {
                info!(
                    component = "daemon",
                    operation = "shutdown_signal",
                    signal = "sigterm",
                    "received shutdown signal"
                );
            }
            _ = shutdown_notify.notified() => {
                info!(
                    component = "daemon",
                    operation = "shutdown_signal",
                    signal = "service-shutdown",
                    "received service shutdown request"
                );
            }
        }
    }
    #[cfg(not(unix))]
    {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {
                info!(
                    component = "daemon",
                    operation = "shutdown_signal",
                    signal = "ctrl-c",
                    "received shutdown signal"
                );
            }
            _ = shutdown_notify.notified() => {
                info!(
                    component = "daemon",
                    operation = "shutdown_signal",
                    signal = "service-shutdown",
                    "received service shutdown request"
                );
            }
        }
    }
    shutdown_started_flag.store(true, Ordering::Release);
    api_shutdown_started.notify_one();
    let _ = shutdown_started.send(());
    engine.shutdown().await;
}

fn print_help() {
    println!(
        "torrentngd {}\n\nUSAGE:\n    torrentngd [migrate|export|automation] [OPTIONS]\n\nENV:\n    TORRENTNGD_CONFIG  Path to TorrentNG client config\n    TNG_STATIC_DIR     Built WebUI directory to serve, default /usr/share/torrentng/webui\n\nCOMMANDS:\n    automation         Inspect scheduled jobs or retry a receipt\n    migrate            Import existing client state into the TorrentNG client\n    export             Export TorrentNG client state for another client\n    help               Print this help\n    version            Print version",
        rt_api_model::BUILD_VERSION
    );
}

fn static_dir() -> PathBuf {
    std::env::var_os("TNG_STATIC_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("/usr/share/torrentng/webui"))
}

static REQUEST_ID: AtomicU64 = AtomicU64::new(1);

async fn daemon_auth_guard(
    State(auth): State<DaemonAuthGate>,
    req: Request<Body>,
    next: Next,
) -> Response {
    let path = req.uri().path();
    // Exchange is independently authenticated by an expiring, high-entropy
    // bearer. Never pass it on to a compatibility router or a cookie session.
    if path == remote::CLAIM
        && req.method() == axum::http::Method::POST
        && !auth.api_tokens.is_empty()
        && bearer_token(req.headers()).is_some_and(|s| s.starts_with("tng-invite-"))
    {
        return next.run(req).await;
    }
    if let Some(permitted) =
        bearer_token(req.headers()).and_then(|t| auth.grants.permits(&t, req.method(), path))
    {
        if !permitted {
            return (StatusCode::FORBIDDEN, "action outside token scope").into_response();
        }
        return next.run(req).await;
    }
    if bearer_token(req.headers())
        .is_some_and(|t| t.starts_with("tng-device-") && !api_token_allowed(&auth.api_tokens, &t))
    {
        return daemon_unauthorized();
    }
    if auth.api_tokens.is_empty() {
        if daemon_public_path(path) {
            if daemon_public_auth_path(path)
                && daemon_is_mutating(&req)
                && has_browser_request_headers(req.headers())
                && !csrf_request_allowed(req.headers())
            {
                return (
                    StatusCode::FORBIDDEN,
                    "cross-origin browser authentication request rejected",
                )
                    .into_response();
            }
            return next.run(req).await;
        }

        let local_session_valid = auth
            .local_webui_session_token
            .as_ref()
            .is_some_and(|expected| daemon_local_session_valid(req.headers(), expected));
        if path == "/api/v1/auth/settings" && !local_session_valid {
            return daemon_unauthorized();
        }
        if has_browser_request_headers(req.headers()) {
            if !local_session_valid {
                return daemon_unauthorized();
            }
            if daemon_is_mutating(&req) && !csrf_request_allowed(req.headers()) {
                return (StatusCode::FORBIDDEN, "cross-site cookie mutation rejected")
                    .into_response();
            }
        }
        if daemon_is_mutating(&req)
            && has_browser_request_headers(req.headers())
            && !csrf_request_allowed(req.headers())
        {
            return (
                StatusCode::FORBIDDEN,
                "cross-origin browser request rejected",
            )
                .into_response();
        }
        return next.run(req).await;
    }

    if bearer_token(req.headers()).is_some_and(|token| api_token_allowed(&auth.api_tokens, &token))
    {
        return next.run(req).await;
    }
    if daemon_public_path(path) {
        if daemon_public_auth_path(path)
            && daemon_is_mutating(&req)
            && has_browser_request_headers(req.headers())
            && !csrf_request_allowed(req.headers())
        {
            return (
                StatusCode::FORBIDDEN,
                "cross-origin browser authentication request rejected",
            )
                .into_response();
        }
        return next.run(req).await;
    }
    if session_cookie_value(req.headers(), &["tng_session", "SID"])
        .is_some_and(|token| api_token_allowed(&auth.api_tokens, &token))
    {
        if daemon_is_mutating(&req) && !csrf_request_allowed(req.headers()) {
            return (StatusCode::FORBIDDEN, "cross-site cookie mutation rejected").into_response();
        }
        return next.run(req).await;
    }

    daemon_unauthorized()
}

fn daemon_local_session_valid(headers: &HeaderMap, expected: &str) -> bool {
    session_cookie_value(headers, &["tng_session"])
        .is_some_and(|token| api_token_allowed(std::slice::from_ref(&expected.to_owned()), &token))
}

fn daemon_unauthorized() -> Response {
    (
        StatusCode::UNAUTHORIZED,
        [(header::CONTENT_TYPE, "application/json")],
        r#"{"code":"UNAUTHORIZED","message":"missing or invalid API token"}"#,
    )
        .into_response()
}

/// Keep request-driven engine fan-out bounded across all API facades. A
/// `try_acquire` is intentional: when the daemon is saturated, reject new
/// work immediately instead of creating another unbounded queue of HTTP
/// futures waiting for the same engine/database resources.
async fn request_concurrency_guard(
    State(limiter): State<Arc<Semaphore>>,
    req: Request<Body>,
    next: Next,
) -> Response {
    if request_concurrency_bypass(req.uri().path()) {
        return next.run(req).await;
    }

    let Ok(_permit) = limiter.try_acquire() else {
        return (
            StatusCode::SERVICE_UNAVAILABLE,
            "daemon request capacity exhausted; retry later",
        )
            .into_response();
    };
    next.run(req).await
}

fn request_concurrency_bypass(path: &str) -> bool {
    // These responses intentionally outlive ordinary request work. The SSE
    // handler has its own client accounting, and `/ws` is reserved for the
    // websocket compatibility surface.
    path == "/api/v1/events" || path == "/ws"
}

fn daemon_public_path(path: &str) -> bool {
    matches!(
        path,
        "/health"
            | "/api/v1/auth/login"
            | "/api/v1/auth/logout"
            | "/api/qb/v2/auth/login"
            | "/api/qb/v2/auth/logout"
            | "/api/qb/v2/app/version"
            | "/api/qb/v2/app/webapiVersion"
            | "/api/v2/auth/login"
            | "/api/v2/auth/logout"
            | "/api/v2/app/version"
            | "/api/v2/app/webapiVersion"
    ) || is_webui_path(path)
}

fn daemon_public_auth_path(path: &str) -> bool {
    matches!(
        path,
        "/api/v1/auth/login"
            | "/api/v1/auth/logout"
            | "/api/qb/v2/auth/login"
            | "/api/qb/v2/auth/logout"
            | "/api/v2/auth/login"
            | "/api/v2/auth/logout"
    )
}

fn bearer_token(headers: &HeaderMap) -> Option<String> {
    model_bearer_token(headers)
}

fn daemon_is_mutating(req: &Request<Body>) -> bool {
    matches!(
        *req.method(),
        axum::http::Method::POST
            | axum::http::Method::PUT
            | axum::http::Method::PATCH
            | axum::http::Method::DELETE
    )
}

async fn request_log(req: Request<Body>, next: Next) -> Response {
    let method = req.method().clone();
    let path = req.uri().path().to_owned();
    if skip_request_log(&path) {
        return next.run(req).await;
    }
    let route = req
        .extensions()
        .get::<MatchedPath>()
        .map(|matched| matched.as_str().to_owned());
    let remote_addr = req
        .extensions()
        .get::<ConnectInfo<SocketAddr>>()
        .map(|ConnectInfo(addr)| *addr);
    let request_id = request_id(req.headers());
    let started = Instant::now();
    let mut response = next.run(req).await;
    if let Ok(value) = HeaderValue::from_str(&request_id) {
        response
            .headers_mut()
            .insert(HeaderName::from_static("x-request-id"), value);
    }
    let status = response.status();
    let duration_ms = started.elapsed().as_secs_f64() * 1000.0;
    let response_size = response
        .headers()
        .get(header::CONTENT_LENGTH)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok());
    tracing::info!(
        component = "http",
        operation = "request",
        request_id = %request_id,
        method = %method,
        path = %path,
        route = route.as_deref(),
        remote_addr = remote_addr.map(|addr| addr.to_string()).as_deref(),
        status = status.as_u16(),
        duration_ms,
        response_size,
        result = if status.is_server_error() { "error" } else { "ok" },
        "http request completed"
    );
    response
}

async fn request_uri_guard(req: Request<Body>, next: Next) -> Response {
    if !request_uri_is_bounded(req.uri()) {
        return (
            StatusCode::URI_TOO_LONG,
            "request URI exceeds the maximum length",
        )
            .into_response();
    }
    next.run(req).await
}

fn request_uri_is_bounded(uri: &axum::http::Uri) -> bool {
    let uri_bytes = uri
        .path()
        .len()
        .saturating_add(uri.query().map_or(0, |query| query.len().saturating_add(1)));
    uri_bytes <= MAX_REQUEST_URI_BYTES
}

fn request_id(headers: &HeaderMap) -> String {
    rt_logging::correlation_id(
        headers
            .get("x-request-id")
            .and_then(|value| value.to_str().ok()),
        || format!("tng-{}", REQUEST_ID.fetch_add(1, Ordering::Relaxed)),
    )
}

fn skip_request_log(path: &str) -> bool {
    path == "/health"
        || path == "/metrics"
        || path == "/ws"
        || path == "/favicon.ico"
        || path.starts_with("/assets/")
        || path.starts_with("/static/")
        || is_static_asset_path(path)
}

fn is_webui_path(path: &str) -> bool {
    !path.starts_with("/api/") && path != "/metrics" && path != "/ws"
}

fn is_static_asset_path(path: &str) -> bool {
    matches!(
        path.rsplit_once('.').map(|(_, ext)| ext),
        Some("css" | "js" | "map" | "png" | "jpg" | "jpeg" | "gif" | "webp" | "svg" | "ico")
    )
}

mod ownership;

fn load_config() -> anyhow::Result<Config> {
    let mut config = load_base_config()?;
    ownership::select(&mut config)?;
    Ok(config)
}

fn load_base_config() -> anyhow::Result<Config> {
    if let Ok(path) = std::env::var("TORRENTNGD_CONFIG") {
        return Config::load(std::path::Path::new(&path))
            .with_context(|| format!("loading explicit config from {path}"));
    }
    Config::load_default().context("loading default config")
}

fn resolve_auth_credentials(
    config: &Config,
) -> anyhow::Result<(AuthCredentials, AuthCredentials, PathBuf)> {
    rt_storage::create_dir_all_no_follow(&config.daemon.session_dir).with_context(|| {
        format!(
            "creating auth state directory {:?}",
            config.daemon.session_dir
        )
    })?;
    let auth_settings_path = config.daemon.session_dir.join("auth-settings.json");
    let password = if config.auth.password.is_empty() {
        load_or_create_bootstrap_password(&config.daemon.session_dir.join("bootstrap-password"))?
    } else {
        config.auth.password.clone()
    };
    let configured = AuthCredentials {
        username: config.auth.username.clone(),
        password,
    };
    let active = load_auth_credentials(&auth_settings_path, &configured)?;
    Ok((configured, active, auth_settings_path))
}

const MAX_BOOTSTRAP_PASSWORD_BYTES: usize = 128;

fn load_or_create_bootstrap_password(path: &std::path::Path) -> anyhow::Result<String> {
    match rt_storage::read_file_no_follow_limited(path, MAX_BOOTSTRAP_PASSWORD_BYTES) {
        Ok(bytes) => return validate_bootstrap_password(bytes),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => {
            return Err(error)
                .with_context(|| format!("reading bootstrap password from {}", path.display()))
        }
    }

    let password = uuid::Uuid::new_v4().simple().to_string();
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
    }
    match options.open(path) {
        Ok(mut file) => {
            use std::io::Write as _;
            file.write_all(password.as_bytes())?;
            file.write_all(b"\n")?;
            file.sync_all()?;
            Ok(password)
        }
        Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
            validate_bootstrap_password(rt_storage::read_file_no_follow_limited(
                path,
                MAX_BOOTSTRAP_PASSWORD_BYTES,
            )?)
        }
        Err(error) => {
            Err(error).with_context(|| format!("creating bootstrap password at {}", path.display()))
        }
    }
}

fn validate_bootstrap_password(bytes: Vec<u8>) -> anyhow::Result<String> {
    let password = String::from_utf8(bytes).context("bootstrap password is not UTF-8")?;
    let password = password.trim().to_owned();
    anyhow::ensure!(
        (16..=MAX_BOOTSTRAP_PASSWORD_BYTES).contains(&password.len()),
        "bootstrap password file has an invalid length"
    );
    Ok(password)
}

fn load_auth_credentials(
    path: &std::path::Path,
    configured: &AuthCredentials,
) -> anyhow::Result<AuthCredentials> {
    const MAX_AUTH_SETTINGS_BYTES: usize = 4096;
    let credentials = match rt_storage::read_file_no_follow_limited(path, MAX_AUTH_SETTINGS_BYTES) {
        Ok(bytes) => serde_json::from_slice(&bytes)
            .with_context(|| format!("parsing WebUI auth settings from {}", path.display()))?,
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => configured.clone(),
        Err(error) => Err(error)
            .with_context(|| format!("reading WebUI auth settings from {}", path.display()))?,
    };
    anyhow::ensure!(
        !credentials.username.trim().is_empty() && credentials.username.len() <= 256,
        "WebUI username in {} must contain 1-256 bytes",
        path.display()
    );
    anyhow::ensure!(
        credentials.password.trim().len() >= 8 && credentials.password.len() <= 1024,
        "WebUI password in {} must contain at least 8 and at most 1024 bytes",
        path.display()
    );
    Ok(credentials)
}

#[cfg(test)]
mod tests {
    use super::{
        bearer_token, daemon_auth_guard, daemon_public_auth_path, daemon_public_path,
        install_panic_payload_redacting_hook, load_or_create_bootstrap_password,
        merge_compatibility_routers, request_id, request_uri_is_bounded, skip_request_log,
        static_dir, tokio_worker_threads_for, DaemonAuthGate, MAX_REQUEST_URI_BYTES,
    };
    use axum::{
        body::Body,
        http::{header, HeaderMap, HeaderValue, Request, StatusCode, Uri},
        middleware,
        routing::get,
        Router,
    };
    use std::process::Command;
    use std::sync::Arc;
    use tower::ServiceExt;

    #[test]
    fn tokio_worker_default_is_capped_but_scales_down_for_small_hosts() {
        assert_eq!(tokio_worker_threads_for(None, Some(64)).unwrap(), 1);
        assert_eq!(tokio_worker_threads_for(None, Some(2)).unwrap(), 1);
        assert_eq!(tokio_worker_threads_for(None, None).unwrap(), 1);
    }

    #[test]
    fn tokio_worker_environment_override_is_respected_and_validated() {
        assert_eq!(tokio_worker_threads_for(Some("2"), Some(64)).unwrap(), 2);
        assert_eq!(tokio_worker_threads_for(Some("4"), Some(64)).unwrap(), 4);
        assert!(tokio_worker_threads_for(Some("0"), Some(64)).is_err());
        assert!(tokio_worker_threads_for(Some("many"), Some(64)).is_err());
    }

    #[tokio::test]
    async fn compatibility_router_mounts_optional_api_surfaces_by_feature() {
        async fn probe() -> &'static str {
            "ok"
        }

        let core = Router::new()
            .route("/api/v1/probe", get(probe))
            .route("/api/qb/v2/probe", get(probe));
        let transmission = Router::new().route("/transmission/rpc", get(probe));
        let deluge = Router::new().route("/json", get(probe));
        let app = merge_compatibility_routers(core, Some(transmission), Some(deluge));

        for path in ["/api/v1/probe", "/api/qb/v2/probe"] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(response.status(), StatusCode::OK, "{path}");
        }

        for (path, enabled) in [
            ("/transmission/rpc", cfg!(feature = "compat-transmission")),
            ("/json", cfg!(feature = "compat-deluge")),
        ] {
            let response = app
                .clone()
                .oneshot(Request::builder().uri(path).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                if enabled {
                    StatusCode::OK
                } else {
                    StatusCode::NOT_FOUND
                },
                "{path}"
            );
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn transparent_huge_pages_are_disabled_by_default_with_explicit_opt_out() {
        assert_eq!(super::parse_thp_disable_setting(None), Some(true));
        assert_eq!(super::parse_thp_disable_setting(Some(b"yes")), Some(true));
        assert_eq!(super::parse_thp_disable_setting(Some(b"OFF")), Some(false));
        assert_eq!(super::parse_thp_disable_setting(Some(b"0")), Some(false));
        assert_eq!(super::parse_thp_disable_setting(Some(b"unexpected")), None);
    }

    #[test]
    fn bootstrap_password_is_unique_persistent_and_private() {
        let dir = tempfile::tempdir().unwrap();
        let first_path = dir.path().join("first").join("bootstrap-password");
        let second_path = dir.path().join("second").join("bootstrap-password");
        std::fs::create_dir_all(first_path.parent().unwrap()).unwrap();
        std::fs::create_dir_all(second_path.parent().unwrap()).unwrap();

        let first = load_or_create_bootstrap_password(&first_path).unwrap();
        assert_eq!(first.len(), 32);
        assert!(first.bytes().all(|byte| byte.is_ascii_hexdigit()));
        assert_eq!(
            load_or_create_bootstrap_password(&first_path).unwrap(),
            first
        );

        let second = load_or_create_bootstrap_password(&second_path).unwrap();
        assert_ne!(first, second);

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&first_path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn request_log_skips_health_metrics_ws_and_static_assets() {
        for path in [
            "/health",
            "/metrics",
            "/ws",
            "/favicon.ico",
            "/assets/app.js",
            "/static/theme.css",
            "/index.css",
            "/logo.svg",
        ] {
            assert!(skip_request_log(path), "{path}");
        }
        assert!(!skip_request_log("/api/v1/torrents"));
        assert!(!skip_request_log("/api/qb/v2/log/main"));
    }

    #[test]
    fn request_uri_limit_counts_path_and_query_bytes() {
        let short = Uri::from_static("/api/v1/torrents?limit=50");
        assert!(request_uri_is_bounded(&short));

        let oversized = format!(
            "/api/v1/torrents?filter={}",
            "x".repeat(MAX_REQUEST_URI_BYTES)
        );
        let oversized = oversized.parse::<Uri>().unwrap();
        assert!(!request_uri_is_bounded(&oversized));
    }

    #[test]
    fn daemon_auth_allows_webui_but_keeps_api_private() {
        for path in [
            "/",
            "/index.html",
            "/assets/app.js",
            "/favicon.ico",
            "/torrents/abc123",
            "/health",
            "/api/v1/auth/login",
            "/api/v1/auth/logout",
            "/api/qb/v2/app/version",
            "/api/qb/v2/app/webapiVersion",
            "/api/v2/app/version",
            "/api/v2/app/webapiVersion",
        ] {
            assert!(daemon_public_path(path), "{path}");
        }

        for path in [
            "/api/v1/torrents",
            "/api/qb/v2/torrents/info",
            "/metrics",
            "/ws",
        ] {
            assert!(!daemon_public_path(path), "{path}");
        }
    }

    #[tokio::test]
    async fn qbit_routes_share_guards_and_build_once_per_requested_alias() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        for lazy in [true, false] {
            let limiter = Arc::new(tokio::sync::Semaphore::new(1));
            let builds = Arc::new(AtomicUsize::new(0));
            let track = Arc::clone(&builds);
            let dir = tempfile::tempdir().unwrap();
            std::fs::write(dir.path().join("index.html"), "index").unwrap();
            let factory = super::qbit_router_factory(super::QbitState::new());
            let select = super::daemon_routes(
                Router::new().route("/api/v1/local", get(|| async { "local" })),
                move |mount| {
                    track.fetch_add(1, Ordering::SeqCst);
                    factory(mount)
                },
                dir.path().to_owned(),
                DaemonAuthGate {
                    grants: Arc::default(),
                    api_tokens: Arc::new(vec!["test-token".into()]),
                    local_webui_session_token: None,
                },
                Arc::clone(&limiter),
                lazy,
            );
            let request = |path: &str, auth: bool| {
                let mut r = Request::get(path);
                if auth {
                    r = r.header(header::AUTHORIZATION, "Bearer test-token");
                }
                select(path).oneshot(r.body(Body::empty()).unwrap())
            };
            assert_eq!(
                request("/api/v1/local", true).await.unwrap().status(),
                StatusCode::OK
            );
            for path in ["/api/v20/status", "/api/qb/v2x/status", "/missing"] {
                assert_eq!(
                    request(path, true).await.unwrap().status(),
                    StatusCode::NOT_FOUND
                );
            }
            assert_eq!(builds.load(Ordering::SeqCst), usize::from(!lazy));
            let aliases = ["/api/v2/app/version", "/api/qb/v2/app/version"];
            std::thread::scope(|scope| {
                for path in [aliases[0]; 4] {
                    let f = &select;
                    scope.spawn(move || f(path));
                }
            });
            assert_eq!(builds.load(Ordering::SeqCst), 1);
            for path in aliases {
                let response = request(path, false).await.unwrap();
                assert_eq!(response.status(), StatusCode::OK);
                assert!(response.headers().contains_key("x-request-id"));
                let permit = limiter.acquire().await.unwrap();
                assert_eq!(
                    request(path, false).await.unwrap().status(),
                    StatusCode::SERVICE_UNAVAILABLE
                );
                drop(permit);
                let bad_method = Request::delete(path).body(Body::empty()).unwrap();
                assert_eq!(
                    select(path).oneshot(bad_method).await.unwrap().status(),
                    StatusCode::METHOD_NOT_ALLOWED
                );
            }
            for prefix in ["/api/v2", "/api/qb/v2"] {
                let private = format!("{prefix}/torrents/info");
                assert_eq!(
                    request(&private, false).await.unwrap().status(),
                    StatusCode::UNAUTHORIZED
                );
                assert_eq!(
                    request(&private, true).await.unwrap().status(),
                    StatusCode::OK
                );
                let missing = request(&format!("{prefix}/unknown"), true).await.unwrap();
                assert_eq!(missing.status(), StatusCode::NOT_FOUND);
                assert_eq!(
                    axum::body::to_bytes(missing.into_body(), 128)
                        .await
                        .unwrap(),
                    "index"
                );
            }
            assert_eq!(builds.load(Ordering::SeqCst), if lazy { 2 } else { 1 });
        }
    }

    #[tokio::test]
    async fn combined_guards_keep_dispatch_order_and_cover_fallbacks() {
        let limiter = Arc::new(tokio::sync::Semaphore::new(1));
        let router = Router::new()
            .route(
                "/api/v1/items/:id",
                get(|path: axum::extract::MatchedPath| async move { path.as_str().to_owned() }),
            )
            .fallback(|| async { "static" });
        let app = super::apply_daemon_guards(
            router,
            DaemonAuthGate {
                grants: Arc::default(),
                api_tokens: Arc::new(vec!["test-token".into()]),
                local_webui_session_token: None,
            },
            Arc::clone(&limiter),
        );
        let request = |path: &str, authenticated: bool| {
            let mut r = Request::builder()
                .uri(path)
                .header("x-request-id", "outer-check");
            if authenticated {
                r = r.header(header::AUTHORIZATION, "Bearer test-token");
            }
            app.clone().oneshot(r.body(Body::empty()).unwrap())
        };
        let permit = limiter.acquire().await.unwrap();
        let denied = request("/api/v1/items/2", false).await.unwrap();
        assert_eq!(denied.status(), StatusCode::SERVICE_UNAVAILABLE);
        drop(permit);
        for path in ["/api/v1/items/2", "/api/v1/missing"] {
            let denied = request(path, false).await.unwrap();
            assert_eq!(denied.status(), StatusCode::UNAUTHORIZED);
            assert!(!denied.headers().contains_key("x-request-id"));
        }
        let ok = request("/api/v1/items/2", true).await.unwrap();
        assert_eq!(ok.status(), StatusCode::OK);
        assert_eq!(ok.headers()["x-request-id"], "outer-check");
        assert_eq!(
            axum::body::to_bytes(ok.into_body(), 128).await.unwrap(),
            "/api/v1/items/:id"
        );
        let long = format!("/api/v1/items/2?q={}", "x".repeat(MAX_REQUEST_URI_BYTES));
        let over = request(&long, true).await.unwrap();
        assert_eq!(over.status(), StatusCode::URI_TOO_LONG);
        assert_eq!(over.headers()["x-request-id"], "outer-check");
        assert_eq!(limiter.available_permits(), 1);
    }

    #[tokio::test]
    async fn loopback_default_auth_gates_browser_requests_and_preserves_machine_api_access() {
        let app = Router::new()
            .route("/", get(|| async { "webui" }))
            .route("/api/v1/torrents", get(|| async { "torrents" }))
            .route("/api/v1/auth/settings", get(|| async { "settings" }))
            .layer(middleware::from_fn_with_state(
                DaemonAuthGate {
                    grants: Arc::default(),
                    api_tokens: Arc::new(Vec::new()),
                    local_webui_session_token: Some(Arc::from("local-session")),
                },
                daemon_auth_guard,
            ));

        let webui = app
            .clone()
            .oneshot(Request::builder().uri("/").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(webui.status(), StatusCode::OK);

        let machine = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/torrents")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(machine.status(), StatusCode::OK);

        let unauthenticated_browser = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/torrents")
                    .header("sec-fetch-site", "same-origin")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(unauthenticated_browser.status(), StatusCode::UNAUTHORIZED);

        let settings_without_session = app
            .clone()
            .oneshot(
                Request::builder()
                    .uri("/api/v1/auth/settings")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(settings_without_session.status(), StatusCode::UNAUTHORIZED);

        let authenticated_browser = app
            .oneshot(
                Request::builder()
                    .uri("/api/v1/torrents")
                    .header("sec-fetch-site", "same-origin")
                    .header("cookie", "tng_session=local-session")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(authenticated_browser.status(), StatusCode::OK);
    }

    #[test]
    fn daemon_public_auth_paths_are_exact() {
        for path in [
            "/api/v1/auth/login",
            "/api/v1/auth/logout",
            "/api/qb/v2/auth/login",
            "/api/qb/v2/auth/logout",
            "/api/v2/auth/login",
            "/api/v2/auth/logout",
        ] {
            assert!(daemon_public_auth_path(path), "{path}");
        }
        for path in [
            "/health",
            "/api/v1/auth/refresh",
            "/api/qb/v2/auth/login/extra",
            "/api/v2/torrents/info",
        ] {
            assert!(!daemon_public_auth_path(path), "{path}");
        }
    }

    #[test]
    fn static_dir_defaults_to_packaged_webui_path() {
        assert_eq!(
            static_dir(),
            std::path::PathBuf::from("/usr/share/torrentng/webui")
        );
    }

    #[test]
    fn request_id_accepts_bounded_safe_header_values() {
        let mut headers = HeaderMap::new();
        headers.insert(
            "x-request-id",
            HeaderValue::from_static("client-123.trace/4"),
        );
        assert_eq!(request_id(&headers), "client-123.trace/4");

        headers.insert("x-request-id", HeaderValue::from_static("bad value"));
        assert!(request_id(&headers).starts_with("tng-"));

        headers.insert("x-request-id", HeaderValue::from_static(""));
        assert!(request_id(&headers).starts_with("tng-"));
    }

    #[test]
    fn bearer_token_accepts_case_insensitive_scheme_without_extra_parts() {
        let mut headers = HeaderMap::new();
        headers.insert(header::AUTHORIZATION, "bEaReR secret".parse().unwrap());
        assert_eq!(bearer_token(&headers).as_deref(), Some("secret"));

        headers.insert(header::AUTHORIZATION, "Basic secret".parse().unwrap());
        assert!(bearer_token(&headers).is_none());
        headers.insert(
            header::AUTHORIZATION,
            "Bearer secret extra".parse().unwrap(),
        );
        assert!(bearer_token(&headers).is_none());
    }

    #[test]
    #[ignore = "subprocess entrypoint for the panic-hook regression"]
    fn panic_hook_child_entrypoint() {
        install_panic_payload_redacting_hook();
        panic!("panic-hook-canary");
    }

    #[test]
    fn panic_hook_omits_payload_but_keeps_location_in_stderr() {
        let executable = std::env::current_exe().unwrap();
        let output = Command::new(executable)
            .args([
                "--exact",
                "tests::panic_hook_child_entrypoint",
                "--ignored",
                "--nocapture",
            ])
            .output()
            .unwrap();

        assert!(!output.status.success());
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("panic payload omitted"), "{stderr}");
        assert!(stderr.contains("main.rs:"), "{stderr}");
        assert!(!stderr.contains("panic-hook-canary"), "{stderr}");
    }
}
