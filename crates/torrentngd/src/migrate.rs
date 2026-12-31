//! `torrentngd migrate` — import existing client state into the TorrentNG client.
//!
//! Dry-run is the default and is read-only against the source directory.
//! `--apply` writes TorrentNG-client DB rows plus compatible fast-resume state so that
//! complete torrents resume seeding without a full recheck. The source client
//! state is never modified.

use std::fs::File;
use std::io::{self, BufRead, Read, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{anyhow, bail, Context};
use rt_config::Config;
use rt_fastresume::ImportPolicy;
use rt_migrate::{
    dry_run_biglybt_config_with_options, dry_run_deluge_state_with_options,
    dry_run_generic_torrent_directory_with_options, dry_run_qbittorrent_backup_with_options,
    dry_run_rtorrent_session_with_options, dry_run_tixati_config_with_options,
    dry_run_transmission_session_with_options, dry_run_utorrent_config_with_options, ImportOptions,
    MigrationPlan, MigrationSource, MigrationTorrent, PathRemap, ResumeConfidence,
};
use serde::Serialize;

const MAX_TORRENT_BLOB_BYTES: u64 = 64 * 1024 * 1024;

const USAGE: &str = "\
torrentngd migrate — import existing client state into the TorrentNG client

USAGE:
    torrentngd migrate --source <SRC> --from <DIR> [OPTIONS]

REQUIRED:
    --source <SRC>     rtorrent | qbittorrent | transmission | deluge |
                       utorrent | biglybt | tixati | generic
    --from <DIR>       source client state directory (read only)

OPTIONS:
    --stage <DIR>      with --apply, build a new paused session in a fresh absolute directory
    --storage-root <DIR>
                       authorize an existing download directory for --stage
                       (repeat for each independent download tree)
    --apply            perform the import (default: dry-run report only)
    --policy <P>       fast-resume trust policy: verify | trust-hints |
                       trust-all (default: trust-hints). If the source
                       client did not shut down cleanly (see below) the
                       policy is lowered to `verify` automatically.
    --trust-unclean-source
                       keep --policy even when the source looks crashed
    --allow-running-source
                       import even though the source client appears to be
                       running (its state may be mid-write)
    --source-lock <FILE>
                       lock or pid file the source client keeps while it runs
                       (for example transmission-daemon --pid-file); used for
                       crash detection when the client has no built-in
                       detection. A missing file means the client exited
                       cleanly
    --remap <OLD=NEW>  rewrite a save-path prefix; repeatable
                       (e.g. --remap /downloads=/data)
    --default-save-path <DIR>
                       fallback save path for torrents with none recorded
    --only-trusted     import only torrents with Trusted resume confidence
    --only-complete    import only torrents marked completed by source state
    --report <FILE>    also write the markdown dry-run report to FILE
    --report-json <FILE>
                       also write a machine-readable dry-run report to FILE
    --config <FILE>    config file (else TORRENTNGD_CONFIG / defaults)
    --yes              skip the confirmation prompt with --apply
    -h, --help         show this help

Dry-run is read-only. With --apply, TorrentNG-client DB rows and compatible
fast-resume state are written together; complete torrents whose data is
present resume without a full recheck.

Crash detection: a resume bitfield written just before a crash can claim data
that never reached disk. For rTorrent, a leftover rtorrent.lock whose process
is gone marks the session as crashed. qBittorrent (lockfile) and Deluge
(deluged.pid) are searched for near the state directory, best effort. For any
other client pass --source-lock; without a signal, after any crash of that
client pass --policy verify.";

#[derive(Debug, PartialEq, Eq)]
pub enum Command {
    Help,
    Migrate(Box<MigrateArgs>),
}

#[derive(Debug, PartialEq, Eq)]
pub struct MigrateArgs {
    pub source: MigrationSource,
    pub from: PathBuf,
    pub apply: bool,
    pub stage: Option<PathBuf>,
    pub storage_roots: Vec<PathBuf>,
    pub policy: ImportPolicy,
    pub remaps: Vec<PathRemap>,
    pub default_save_path: Option<PathBuf>,
    pub only_trusted: bool,
    pub only_complete: bool,
    pub report: Option<PathBuf>,
    pub report_json: Option<PathBuf>,
    pub config: Option<PathBuf>,
    pub assume_yes: bool,
    pub trust_unclean_source: bool,
    pub allow_running_source: bool,
    pub source_lock: Option<PathBuf>,
}

pub fn parse_source(value: &str) -> Option<MigrationSource> {
    Some(match value.to_ascii_lowercase().as_str() {
        "rtorrent" => MigrationSource::RTorrent,
        "qbittorrent" | "qbit" | "qb" => MigrationSource::QBittorrent,
        "transmission" => MigrationSource::Transmission,
        "deluge" => MigrationSource::Deluge,
        "utorrent" | "bittorrent" => MigrationSource::UTorrent,
        "biglybt" | "vuze" => MigrationSource::BiglyBT,
        "tixati" => MigrationSource::Tixati,
        "generic" => MigrationSource::Generic,
        _ => return None,
    })
}

pub fn parse_policy(value: &str) -> Option<ImportPolicy> {
    Some(match value.to_ascii_lowercase().as_str() {
        "verify" | "require-verification" => ImportPolicy::RequireVerification,
        "trust-hints" | "hints" => ImportPolicy::TrustHints,
        "trust-all" | "all" => ImportPolicy::TrustAll,
        _ => return None,
    })
}

pub fn parse_remap(value: &str) -> Result<PathRemap, String> {
    let (from, to) = value
        .split_once('=')
        .ok_or_else(|| format!("invalid --remap `{value}`; expected OLD=NEW"))?;
    if from.is_empty() || to.is_empty() {
        return Err(format!(
            "invalid --remap `{value}`; OLD and NEW must be set"
        ));
    }
    Ok(PathRemap::new(from, to))
}

pub fn parse_args(args: &[String]) -> Result<Command, String> {
    let mut source: Option<MigrationSource> = None;
    let mut from: Option<PathBuf> = None;
    let mut apply = false;
    let mut stage = None;
    let mut storage_roots = Vec::new();
    let mut policy = ImportPolicy::TrustHints;
    let mut remaps = Vec::new();
    let mut default_save_path = None;
    let mut only_trusted = false;
    let mut only_complete = false;
    let mut report = None;
    let mut report_json = None;
    let mut config = None;
    let mut assume_yes = false;
    let mut trust_unclean_source = false;
    let mut allow_running_source = false;
    let mut source_lock = None;

    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let mut value = |flag: &str| {
            iter.next()
                .cloned()
                .ok_or_else(|| format!("{flag} requires a value"))
        };
        match arg.as_str() {
            "-h" | "--help" => return Ok(Command::Help),
            "--source" => {
                let raw = value("--source")?;
                source =
                    Some(parse_source(&raw).ok_or_else(|| format!("unknown --source `{raw}`"))?);
            }
            "--from" => from = Some(PathBuf::from(value("--from")?)),
            "--storage-root" => storage_roots.push(PathBuf::from(value("--storage-root")?)),
            "--stage" => stage = Some(PathBuf::from(value("--stage")?)),
            "--apply" => apply = true,
            "--yes" | "-y" => assume_yes = true,
            "--trust-unclean-source" => trust_unclean_source = true,
            "--allow-running-source" => allow_running_source = true,
            "--source-lock" => source_lock = Some(PathBuf::from(value("--source-lock")?)),
            "--policy" => {
                let raw = value("--policy")?;
                policy = parse_policy(&raw).ok_or_else(|| format!("unknown --policy `{raw}`"))?;
            }
            "--remap" => remaps.push(parse_remap(&value("--remap")?)?),
            "--default-save-path" => {
                default_save_path = Some(PathBuf::from(value("--default-save-path")?))
            }
            "--only-trusted" => only_trusted = true,
            "--only-complete" => only_complete = true,
            "--report" => report = Some(PathBuf::from(value("--report")?)),
            "--report-json" => report_json = Some(PathBuf::from(value("--report-json")?)),
            "--config" => config = Some(PathBuf::from(value("--config")?)),
            other => return Err(format!("unknown argument `{other}` (try --help)")),
        }
    }

    let source = source.ok_or_else(|| "--source is required (try --help)".to_owned())?;
    let from = from.ok_or_else(|| "--from is required (try --help)".to_owned())?;
    if stage
        .as_ref()
        .is_some_and(|p| !p.is_absolute() || config.is_some() || !apply || allow_running_source)
    {
        return Err("--stage requires --apply and an absolute new directory without --config or --allow-running-source".into());
    }
    if stage.is_none() && !storage_roots.is_empty() {
        return Err("--storage-root requires --stage".into());
    }
    Ok(Command::Migrate(Box::new(MigrateArgs {
        source,
        from,
        apply,
        stage,
        storage_roots,
        policy,
        remaps,
        default_save_path,
        only_trusted,
        only_complete,
        report,
        report_json,
        config,
        assume_yes,
        trust_unclean_source,
        allow_running_source,
        source_lock,
    })))
}

/// What to do about the source client's shutdown state.
#[derive(Debug, PartialEq, Eq)]
pub struct SourceSafety {
    /// Policy to apply for this import.
    pub policy: ImportPolicy,
    /// Lines to show the operator.
    pub notices: Vec<String>,
    /// The import must not proceed.
    pub refuse: Option<String>,
}

/// Turn the source's shutdown state and the operator's flags into the policy
/// actually used. A crashed source never keeps a trusting policy unless the
/// operator explicitly says so, and a running source is refused outright.
pub fn plan_source_safety(
    shutdown: &rt_migrate::SourceShutdown,
    requested: ImportPolicy,
    trust_unclean_source: bool,
    allow_running_source: bool,
) -> SourceSafety {
    use rt_migrate::SourceShutdown as S;
    match shutdown {
        S::Clean | S::Unknown => SourceSafety {
            policy: requested,
            notices: Vec::new(),
            refuse: None,
        },
        S::Running { pid } => SourceSafety {
            policy: requested,
            notices: vec![format!(
                "warning: the source client appears to be running (pid {pid}); its state may be mid-write"
            )],
            refuse: (!allow_running_source).then(|| {
                format!(
                    "the source client is running (pid {pid}); stop it first, or pass \
                     --allow-running-source to import anyway"
                )
            }),
        },
        S::Crashed { reason } => {
            let downgrade = requested != ImportPolicy::RequireVerification && !trust_unclean_source;
            let mut notices = vec![format!(
                "warning: the source client did not shut down cleanly: {reason}"
            )];
            if downgrade {
                notices.push(
                    "the fast-resume policy is lowered to `verify`, so every imported torrent is \
                     hash-checked before it is trusted (override with --trust-unclean-source)"
                        .to_owned(),
                );
            } else if trust_unclean_source && requested != ImportPolicy::RequireVerification {
                notices.push(
                    "--trust-unclean-source: keeping the requested policy; data written just \
                     before the crash may be missing"
                        .to_owned(),
                );
            }
            SourceSafety {
                policy: if downgrade {
                    ImportPolicy::RequireVerification
                } else {
                    requested
                },
                notices,
                refuse: None,
            }
        }
    }
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

pub fn dry_run(
    source: MigrationSource,
    root: &Path,
    options: &ImportOptions,
) -> anyhow::Result<MigrationPlan> {
    let plan = match source {
        MigrationSource::RTorrent => dry_run_rtorrent_session_with_options(root, options),
        MigrationSource::QBittorrent => dry_run_qbittorrent_backup_with_options(root, options),
        MigrationSource::Transmission => dry_run_transmission_session_with_options(root, options),
        MigrationSource::Deluge => dry_run_deluge_state_with_options(root, options),
        MigrationSource::UTorrent => dry_run_utorrent_config_with_options(root, options),
        MigrationSource::BiglyBT => dry_run_biglybt_config_with_options(root, options),
        MigrationSource::Tixati => dry_run_tixati_config_with_options(root, options),
        MigrationSource::Generic => dry_run_generic_torrent_directory_with_options(root, options),
    }
    .with_context(|| format!("scanning {source:?} state at {}", root.display()))?;
    Ok(plan)
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct MigrationFilter {
    pub only_trusted: bool,
    pub only_complete: bool,
}

impl MigrationFilter {
    fn enabled(self) -> bool {
        self.only_trusted || self.only_complete
    }
}

pub fn filter_plan(mut plan: MigrationPlan, filter: MigrationFilter) -> MigrationPlan {
    if !filter.enabled() {
        return plan;
    }
    plan.torrents.retain(|torrent| {
        (!filter.only_trusted || torrent.resume_confidence == ResumeConfidence::Trusted)
            && (!filter.only_complete || torrent.completed == Some(true))
    });
    plan
}

#[derive(Debug, Serialize)]
struct JsonMigrationReport<'a> {
    source: MigrationSource,
    root: &'a Path,
    torrent_count: usize,
    confidence: rt_migrate::ResumeConfidenceSummary,
    torrents: Vec<JsonMigrationTorrent<'a>>,
}

#[derive(Debug, Serialize)]
struct JsonMigrationTorrent<'a> {
    info_hash: &'a str,
    name: &'a str,
    torrent_path: &'a Path,
    resume_path: Option<&'a Path>,
    save_path: Option<&'a Path>,
    completed: Option<bool>,
    resume_confidence: ResumeConfidence,
    warnings: &'a [String],
    category: Option<&'a str>,
    tags: &'a [String],
    uploaded: Option<u64>,
    downloaded: Option<u64>,
    added_at: Option<i64>,
    completed_at: Option<i64>,
    paused: Option<bool>,
    policy: &'a rt_migrate::TransferPolicy,
    files: &'a [rt_migrate::MigrationFile],
    target_path: String,
    target_state: String,
}

impl<'a> JsonMigrationTorrent<'a> {
    fn project(torrent: &'a MigrationTorrent, options: &ImportOptions, _stage: bool) -> Self {
        let target = torrent.to_db_rows(options).torrent;
        Self {
            info_hash: &torrent.info_hash,
            name: &torrent.name,
            torrent_path: &torrent.torrent_path,
            resume_path: torrent.resume_path.as_deref(),
            save_path: torrent.save_path.as_deref(),
            completed: torrent.completed,
            resume_confidence: torrent.resume_confidence,
            warnings: &torrent.warnings,
            category: torrent.category.as_deref(),
            tags: &torrent.tags,
            uploaded: torrent.uploaded,
            downloaded: torrent.downloaded,
            added_at: torrent.added_at,
            completed_at: torrent.completed_at,
            paused: torrent.paused,
            policy: &torrent.policy,
            files: &torrent.files,
            target_path: target.save_path,
            target_state: "stopped".into(),
        }
    }
}

fn json_report<'a>(
    plan: &'a MigrationPlan,
    options: &ImportOptions,
    stage: bool,
) -> JsonMigrationReport<'a> {
    JsonMigrationReport {
        source: plan.source,
        root: &plan.root,
        torrent_count: plan.torrent_count(),
        confidence: plan.resume_confidence_summary(),
        torrents: plan
            .torrents
            .iter()
            .map(|t| JsonMigrationTorrent::project(t, options, stage))
            .collect(),
    }
}

pub(crate) fn load_config(path: Option<&Path>) -> anyhow::Result<Config> {
    if let Some(path) = path {
        return Config::load(path)
            .map_err(anyhow::Error::from)
            .with_context(|| format!("loading config from {}", path.display()));
    }
    Config::load_default()
        .map_err(anyhow::Error::from)
        .context("loading default config")
}

pub(crate) fn confirm<R: BufRead, W: Write>(
    mut reader: R,
    mut writer: W,
    prompt: &str,
) -> io::Result<bool> {
    write!(writer, "{prompt}")?;
    writer.flush()?;
    let mut line = String::new();
    if reader.read_line(&mut line)? == 0 {
        return Ok(false);
    }
    Ok(matches!(
        line.trim().to_ascii_lowercase().as_str(),
        "yes" | "y"
    ))
}

fn read_torrent_blob(path: &Path) -> anyhow::Result<Vec<u8>> {
    let file =
        File::open(path).with_context(|| format!("opening .torrent source {}", path.display()))?;
    if file.metadata()?.len() > MAX_TORRENT_BLOB_BYTES {
        bail!(
            ".torrent source {} exceeds {} bytes",
            path.display(),
            MAX_TORRENT_BLOB_BYTES
        );
    }
    let mut raw = Vec::new();
    file.take(MAX_TORRENT_BLOB_BYTES.saturating_add(1))
        .read_to_end(&mut raw)
        .with_context(|| format!("reading .torrent source {}", path.display()))?;
    if raw.len() as u64 > MAX_TORRENT_BLOB_BYTES {
        bail!(
            ".torrent source {} grew beyond {} bytes while it was being read",
            path.display(),
            MAX_TORRENT_BLOB_BYTES
        );
    }
    Ok(raw)
}

fn persist_torrent_blobs(plan: &MigrationPlan, blob_dir: &Path) -> anyhow::Result<usize> {
    rt_storage::create_dir_all_no_follow(blob_dir)
        .with_context(|| format!("creating {}", blob_dir.display()))?;
    let mut blobs = 0usize;
    for torrent in &plan.torrents {
        let raw = read_torrent_blob(&torrent.torrent_path)?;
        if !torrent.matches_metainfo(&raw) {
            bail!("source torrent changed after scanning, re-run migration");
        }
        let destination = blob_dir.join(format!("{}.torrent", torrent.info_hash));
        // Never replace another registration. An identical orphan can
        // be reused after a failed pre-commit import.
        if destination.try_exists()? && read_torrent_blob(&destination)? == raw {
            blobs += 1;
            continue;
        }
        rt_storage::create_new_file_no_follow(&destination)
            .and_then(|mut file| {
                file.write_all(&raw)?;
                file.sync_all()
            })
            .with_context(|| {
                format!(
                    "writing imported .torrent blob {} from {}",
                    destination.display(),
                    torrent.torrent_path.display()
                )
            })?;
        blobs += 1;
    }
    if blobs > 0 {
        rt_storage::sync_dir_no_follow(blob_dir).with_context(|| {
            format!("syncing imported .torrent blobs in {}", blob_dir.display())
        })?;
    }
    Ok(blobs)
}

/// A staged import must be visible to the daemon's normal storage checks.
/// The only implicit destination is the stage's own fresh downloads folder.
fn stage_roots(
    stage: &Path,
    requested: &[PathBuf],
    plan: &MigrationPlan,
    options: &ImportOptions,
) -> anyhow::Result<Vec<PathBuf>> {
    let mut roots = Vec::new();
    for path in requested {
        if !path.is_absolute() || !path.is_dir() {
            bail!(
                "--storage-root requires an existing absolute directory: {}",
                path.display()
            );
        }
        let root = path.canonicalize()?;
        if root.parent().is_none() || stage.starts_with(&root) || root.to_str().is_none() {
            bail!(
                "choose a specific download folder outside the private stage with --storage-root"
            );
        }
        roots.push(root);
    }
    let authority = if roots.is_empty() {
        None
    } else {
        Some(rt_engine::ServerStorageRoots::from_configured_paths(roots)?)
    };
    let downloads = stage.join("downloads");
    let mut checked = std::collections::HashSet::new();
    for torrent in &plan.torrents {
        let target = PathBuf::from(torrent.to_db_rows(options).torrent.save_path);
        if target == downloads || !checked.insert(target.clone()) {
            continue;
        }
        let hint = || {
            format!("{} requires an approved download directory. Supply --storage-root for each download tree or --remap to move the target.", target.display())
        };
        authority
            .as_ref()
            .with_context(hint)?
            .authorize_path(&target)
            .with_context(hint)?;
    }
    Ok(authority
        .map(rt_engine::ServerStorageRoots::into_roots)
        .unwrap_or_default())
}

/// Entry point for `torrentngd migrate <args>`.
pub fn run(args: &[String]) -> anyhow::Result<()> {
    let command = match parse_args(args) {
        Ok(command) => command,
        Err(message) => {
            eprintln!("error: {message}");
            bail!("invalid migrate arguments");
        }
    };

    let args = match command {
        Command::Help => {
            println!("{USAGE}");
            return Ok(());
        }
        Command::Migrate(args) => args,
    };

    if !args.from.is_dir() {
        bail!("--from {} is not a directory", args.from.display());
    }

    let options = ImportOptions {
        default_save_path: args
            .default_save_path
            .clone()
            .or_else(|| args.stage.as_ref().map(|root| root.join("downloads"))),
        path_remaps: args.remaps.clone(),
        added_at: now_unix(),
    };

    let mut plan = filter_plan(
        dry_run(args.source, &args.from, &options)?,
        MigrationFilter {
            only_trusted: args.only_trusted,
            only_complete: args.only_complete,
        },
    );
    let report = plan.to_markdown();
    println!("{report}");

    if let Some(path) = &args.report {
        std::fs::write(path, &report)
            .with_context(|| format!("writing report to {}", path.display()))?;
        println!("Report written to {}", path.display());
    }
    if let Some(path) = &args.report_json {
        let json =
            serde_json::to_string_pretty(&json_report(&plan, &options, args.stage.is_some()))
                .context("serializing JSON migration report")?;
        std::fs::write(path, json)
            .with_context(|| format!("writing JSON report to {}", path.display()))?;
        println!("JSON report written to {}", path.display());
    }

    println!(
        "\n{} torrent(s); {} warning(s)/skipped.",
        plan.torrent_count(),
        plan.warning_count(),
    );

    let safety = plan_source_safety(
        &rt_migrate::detect_source_shutdown_with(
            args.source,
            &args.from,
            args.source_lock.as_deref(),
        ),
        args.policy,
        args.trust_unclean_source,
        args.allow_running_source,
    );
    for notice in &safety.notices {
        println!("\n{notice}");
    }

    if !args.apply {
        println!("\nDry-run only. Re-run with --apply to write TorrentNG-client state.");
        return Ok(());
    }

    if let Some(reason) = &safety.refuse {
        bail!("{reason}");
    }
    if plan.torrent_count() == 0 {
        println!("\nNothing to import.");
        return Ok(());
    }

    let mut storage_roots = Vec::new();
    let mut config = if let Some(root) = &args.stage {
        if root.try_exists()? {
            bail!("stage directory already exists, choose a new path");
        }
        storage_roots = stage_roots(root, &args.storage_roots, &plan, &options)?;
        for directory in &storage_roots {
            println!("Approved storage root: {}", directory.display());
        }
        let mut cfg = Config::default();
        cfg.daemon.session_dir = root.join("session");
        cfg.db.path = PathBuf::from("state.db");
        cfg
    } else {
        load_config(args.config.as_deref())?
    };
    // The source may be complete, but an imported row has no local write grant.
    for torrent in &mut plan.torrents {
        torrent.paused = Some(true);
        // Keep cumulative counters, selection and labels. Neither the source
        // bitmap nor a partial block proves what is at the translated path.
        torrent.completed = Some(false);
        for file in &mut torrent.files {
            file.completed_bytes = None;
        }
        if let Some(resume) = &mut torrent.fastresume {
            resume.pieces.fill(rt_fastresume::PieceState::Unknown);
            resume.partial_pieces.clear();
        }
    }
    let db_path = config.db_path();
    let fastresume_dir = config.daemon.session_dir.join("fastresume");

    println!(
        "\nApply target:\n  database:   {}\n  fastresume: {}\n  policy:     {:?}",
        db_path.display(),
        fastresume_dir.display(),
        safety.policy,
    );

    if !args.assume_yes {
        let stdin = io::stdin();
        if !confirm(
            stdin.lock(),
            io::stdout(),
            "Type 'yes' to apply this import: ",
        )
        .context("reading confirmation")?
        {
            println!("Aborted. No TorrentNG-client state was written.");
            return Ok(());
        }
    }

    // Reserve a private, empty destination exclusively. The configuration
    // is the commit point and stays absent after a crash or storage failure.
    if let Some(root) = &args.stage {
        let parent = root.parent().context("stage needs a parent")?;
        rt_storage::create_dir_all_no_follow(parent)?;
        let mut builder = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(root)?;
        rt_storage::sync_dir_no_follow(parent)?;
    }
    let _owners = crate::ownership::acquire(&mut config)?;
    if db_path != config.db_path() || fastresume_dir != config.daemon.session_dir.join("fastresume")
    {
        bail!("session selection changed the destination. Use the selected configuration or a fresh --stage");
    }
    if config
        .daemon
        .session_dir
        .join(".seed-catalog.json")
        .try_exists()?
    {
        bail!("protected seed catalog present. Use a separate --stage for ordinary imports");
    }
    if let Some(parent) = db_path.parent() {
        rt_storage::create_dir_all_no_follow(parent)
            .with_context(|| format!("creating {}", parent.display()))?;
    }
    rt_storage::create_dir_all_no_follow(&fastresume_dir)
        .with_context(|| format!("creating {}", fastresume_dir.display()))?;

    let mut conn = rusqlite::Connection::open(&db_path)
        .with_context(|| format!("opening database {}", db_path.display()))?;
    rt_db::migrate(&conn).context("migrating database schema")?;

    rt_migrate::require_fresh_hashes(&conn, plan.torrents.iter().map(|t| t.info_hash.as_str()))?;
    for directory in storage_roots {
        rt_engine::engine::register_storage_directory(&conn, &directory)?;
    }

    // Blob persistence must succeed before any import row is committed. A
    // missing blob makes the row unusable on restart, so reporting a
    // successful DB/fast-resume import while silently dropping the blob is
    // worse than failing the apply operation.
    let blob_dir = config.daemon.session_dir.join("torrents");
    for torrent in &plan.torrents {
        let old = config
            .daemon
            .session_dir
            .join("payload-ownership")
            .join(format!("{}.json", torrent.info_hash));
        if old.try_exists()? {
            rt_storage::remove_file_no_follow(&old)?;
            rt_storage::sync_dir_no_follow(old.parent().context("invalid authority path")?)?;
        }
    }
    let blobs = persist_torrent_blobs(&plan, &blob_dir)?;

    let result = plan
        .apply_native_import(&mut conn, &fastresume_dir, &options, safety.policy)
        .map_err(|e| anyhow!("TorrentNG-client import failed: {e}"))?;

    println!(
        "\nImported {} torrent(s), {} file(s), {} tracker(s); {blobs} .torrent blob(s) persisted.",
        result.db.torrents, result.db.files, result.db.trackers,
    );
    println!(
        "Fast-resume: {} state(s) written, {} skipped.",
        result.fastresume.states, result.fastresume.skipped,
    );
    if let Some(root) = &args.stage {
        let count: i64 = conn.query_row(
            "SELECT count(*) FROM torrents WHERE state='stopped'",
            [],
            |row| row.get(0),
        )?;
        let integrity: String = conn.query_row("PRAGMA quick_check", [], |row| row.get(0))?;
        if count as usize != plan.torrents.len() || integrity != "ok" {
            bail!("stage failed integrity or paused-count check");
        }
        conn.close().map_err(|(_, err)| err)?;
        let path = |p: &Path| -> anyhow::Result<String> {
            Ok(serde_json::to_string(
                p.to_str().context("stage paths must be UTF-8")?,
            )?)
        };
        let text=format!("[daemon]\nsession_dir={}\napi_bind=\"127.0.0.1:8080\"\n[storage]\nverify_only=true\ndownload_dir={}\n[db]\npath=\"state.db\"\n[dht]\nenabled=false\n[auth]\napi_tokens=[\"{}{}\"]\n",path(&config.daemon.session_dir)?,path(&root.join("downloads"))?,uuid::Uuid::new_v4().simple(),uuid::Uuid::new_v4().simple());
        let tmp = root.join("config.pending");
        let ready = root.join("torrentng.toml");
        rt_storage::write_file_no_follow_sync(&tmp, text.as_bytes())?;
        let check = load_config(Some(&tmp))?;
        if check.db_path() != db_path {
            bail!("stage configuration points outside the new database");
        }
        rt_storage::sync_dir_no_follow(&config.daemon.session_dir)?;
        rt_storage::rename_no_follow(&tmp, &ready)?;
        rt_storage::sync_dir_no_follow(root)?;
        println!("Staged paused. Set TORRENTNGD_CONFIG to {} with the old client stopped. Verify paths and recheck before starting. To roll back, stop this daemon and use the old configuration.",ready.display());
    } else {
        println!("Review imported settings and verify payloads before resuming.");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn parses_minimal_dry_run() {
        let cmd = parse_args(&args(&["--source", "rtorrent", "--from", "/sess"])).unwrap();
        let Command::Migrate(a) = cmd else {
            panic!("expected migrate command");
        };
        assert_eq!(a.source, MigrationSource::RTorrent);
        assert_eq!(a.from, PathBuf::from("/sess"));
        assert!(!a.apply);
        assert!(!a.assume_yes);
        assert_eq!(a.policy, ImportPolicy::TrustHints);
    }

    #[test]
    fn parses_full_apply_invocation() {
        let cmd = parse_args(&args(&[
            "--source",
            "qbittorrent",
            "--from",
            "/bt",
            "--apply",
            "--yes",
            "--policy",
            "trust-all",
            "--remap",
            "/downloads=/data",
            "--remap",
            "/old=/new",
            "--default-save-path",
            "/data",
            "--only-trusted",
            "--only-complete",
            "--report",
            "/tmp/r.md",
            "--report-json",
            "/tmp/r.json",
            "--config",
            "/etc/torrentngd/config.toml",
        ]))
        .unwrap();
        let Command::Migrate(a) = cmd else {
            panic!("expected migrate command");
        };
        assert_eq!(a.source, MigrationSource::QBittorrent);
        assert!(a.apply);
        assert!(a.assume_yes);
        assert_eq!(a.policy, ImportPolicy::TrustAll);
        assert_eq!(a.remaps.len(), 2);
        assert_eq!(a.remaps[0], PathRemap::new("/downloads", "/data"));
        assert_eq!(a.default_save_path, Some(PathBuf::from("/data")));
        assert!(a.only_trusted);
        assert!(a.only_complete);
        assert_eq!(a.report, Some(PathBuf::from("/tmp/r.md")));
        assert_eq!(a.report_json, Some(PathBuf::from("/tmp/r.json")));
        assert_eq!(a.config, Some(PathBuf::from("/etc/torrentngd/config.toml")));
    }

    #[test]
    fn help_short_circuits() {
        assert_eq!(parse_args(&args(&["--help"])).unwrap(), Command::Help);
        assert_eq!(
            parse_args(&args(&["--source", "rtorrent", "-h"])).unwrap(),
            Command::Help
        );
    }

    #[test]
    fn rejects_missing_required_and_unknowns() {
        assert!(parse_args(&args(&["--from", "/x"])).is_err());
        assert!(parse_args(&args(&["--source", "rtorrent"])).is_err());
        assert!(parse_args(&args(&["--source", "nope", "--from", "/x"])).is_err());
        assert!(parse_args(&args(&["--bogus"])).is_err());
        assert!(parse_args(&args(&["--source"])).is_err());
    }

    #[test]
    fn crash_related_flags_parse_and_default_off() {
        let Command::Migrate(a) =
            parse_args(&args(&["--source", "rtorrent", "--from", "/s"])).unwrap()
        else {
            panic!("expected migrate");
        };
        assert!(!a.trust_unclean_source);
        assert!(!a.allow_running_source);
        assert_eq!(a.source_lock, None);

        let Command::Migrate(a) = parse_args(&args(&[
            "--source",
            "transmission",
            "--from",
            "/s",
            "--trust-unclean-source",
            "--allow-running-source",
            "--source-lock",
            "/run/transmission.pid",
        ]))
        .unwrap() else {
            panic!("expected migrate");
        };
        assert!(a.trust_unclean_source);
        assert!(a.allow_running_source);
        assert_eq!(a.source_lock, Some(PathBuf::from("/run/transmission.pid")));
    }

    #[test]
    fn a_crashed_source_lowers_trusting_policies_to_verify() {
        use rt_migrate::SourceShutdown as S;
        let crashed = S::Crashed {
            reason: "stale lock".to_owned(),
        };
        for requested in [ImportPolicy::TrustHints, ImportPolicy::TrustAll] {
            let safety = plan_source_safety(&crashed, requested, false, false);
            assert_eq!(
                safety.policy,
                ImportPolicy::RequireVerification,
                "{requested:?}"
            );
            assert!(safety.refuse.is_none());
            assert!(safety
                .notices
                .iter()
                .any(|n| n.contains("lowered to `verify`")));
        }
        // Already the strictest: nothing to lower, but still reported.
        let safety = plan_source_safety(&crashed, ImportPolicy::RequireVerification, false, false);
        assert_eq!(safety.policy, ImportPolicy::RequireVerification);
        assert!(!safety.notices.is_empty());
    }

    #[test]
    fn the_operator_can_explicitly_keep_a_trusting_policy_for_a_crashed_source() {
        use rt_migrate::SourceShutdown as S;
        let crashed = S::Crashed {
            reason: "stale lock".to_owned(),
        };
        let safety = plan_source_safety(&crashed, ImportPolicy::TrustHints, true, false);
        assert_eq!(safety.policy, ImportPolicy::TrustHints);
        assert!(safety
            .notices
            .iter()
            .any(|n| n.contains("--trust-unclean-source")));
    }

    #[test]
    fn a_running_source_is_refused_unless_explicitly_allowed() {
        use rt_migrate::SourceShutdown as S;
        let running = S::Running { pid: 77 };
        let refused = plan_source_safety(&running, ImportPolicy::TrustHints, false, false);
        assert!(refused.refuse.as_deref().unwrap().contains("77"));
        let allowed = plan_source_safety(&running, ImportPolicy::TrustHints, false, true);
        assert!(allowed.refuse.is_none());
        assert_eq!(allowed.policy, ImportPolicy::TrustHints);
    }

    #[test]
    fn clean_and_unknown_sources_keep_the_requested_policy_silently() {
        use rt_migrate::SourceShutdown as S;
        for shutdown in [S::Clean, S::Unknown] {
            let safety = plan_source_safety(&shutdown, ImportPolicy::TrustAll, false, false);
            assert_eq!(safety.policy, ImportPolicy::TrustAll);
            assert!(safety.notices.is_empty());
            assert!(safety.refuse.is_none());
        }
    }

    #[test]
    fn source_and_policy_aliases() {
        assert_eq!(parse_source("QB"), Some(MigrationSource::QBittorrent));
        assert_eq!(parse_source("vuze"), Some(MigrationSource::BiglyBT));
        assert_eq!(parse_source("weird"), None);
        assert_eq!(
            parse_policy("verify"),
            Some(ImportPolicy::RequireVerification)
        );
        assert_eq!(parse_policy("hints"), Some(ImportPolicy::TrustHints));
        assert_eq!(parse_policy("nope"), None);
    }

    #[test]
    fn remap_parsing_validates_format() {
        assert_eq!(parse_remap("/a=/b").unwrap(), PathRemap::new("/a", "/b"));
        assert!(parse_remap("/a").is_err());
        assert!(parse_remap("=/b").is_err());
        assert!(parse_remap("/a=").is_err());
    }

    #[test]
    fn confirm_accepts_yes_only() {
        let mut out = Vec::new();
        let p = "Type 'yes' to apply this import: ";
        assert!(confirm(io::Cursor::new(b"yes\n"), &mut out, p).unwrap());
        assert!(confirm(io::Cursor::new(b"  Y \n"), &mut io::sink(), p).unwrap());
        assert!(!confirm(io::Cursor::new(b"no\n"), &mut io::sink(), p).unwrap());
        assert!(!confirm(io::Cursor::new(b""), &mut io::sink(), p).unwrap());
        assert!(String::from_utf8(out).unwrap().contains("Type 'yes'"));
    }

    #[test]
    fn blob_conflict_keeps_existing_bytes() {
        let source = tempfile::tempdir().unwrap();
        let target = tempfile::tempdir().unwrap();
        let raw =
            b"d4:infod6:lengthi1e4:name1:x12:piece lengthi16384e6:pieces20:01234567890123456789ee";
        std::fs::write(source.path().join("x.torrent"), raw).unwrap();
        let plan = rt_migrate::dry_run_generic_torrent_directory(source.path()).unwrap();
        let path = target
            .path()
            .join(format!("{}.torrent", plan.torrents[0].info_hash));
        std::fs::write(&path, b"existing private metadata").unwrap();
        assert!(persist_torrent_blobs(&plan, target.path()).is_err());
        assert_eq!(std::fs::read(path).unwrap(), b"existing private metadata");
    }

    #[test]
    fn blob_persistence_reports_source_errors_before_import() {
        let target = tempfile::tempdir().unwrap();
        let source = target.path().join("missing.torrent");
        let info_hash = "a".repeat(40);
        let plan = MigrationPlan {
            source: MigrationSource::Generic,
            root: target.path().to_path_buf(),
            torrents: vec![MigrationTorrent {
                info_hash: info_hash.clone(),
                name: "missing".to_owned(),
                total_length: 1,
                piece_length: 1,
                piece_count: 1,
                is_private: false,
                files: Vec::new(),
                torrent_path: source,
                resume_path: None,
                save_path: None,
                policy: Default::default(),
                category: None,
                tags: Vec::new(),
                uploaded: None,
                downloaded: None,
                completed: None,
                added_at: None,
                completed_at: None,
                paused: None,
                tracker_activity: rt_migrate::TrackerActivity::default(),
                resume_confidence: ResumeConfidence::None,
                fastresume: None,
                trackers: Vec::new(),
                warnings: Vec::new(),
            }],
            auxiliary_artifacts: Vec::new(),
            skipped: Vec::new(),
        };

        let error = persist_torrent_blobs(&plan, &target.path().join("torrents")).unwrap_err();
        assert!(error.to_string().contains("opening .torrent source"));
        assert!(!target
            .path()
            .join("torrents")
            .join(format!("{info_hash}.torrent"))
            .exists());
    }

    #[test]
    fn dry_run_and_apply_wire_to_native_db() {
        let src = tempfile::tempdir().unwrap();
        // Empty source: exercises the full scan + apply wiring with a zero plan.
        let options = ImportOptions::default();
        let plan = dry_run(MigrationSource::Generic, src.path(), &options).unwrap();
        assert_eq!(plan.torrent_count(), 0);
        assert!(plan.to_markdown().contains("Migration Dry Run"));

        let db_dir = tempfile::tempdir().unwrap();
        let db_path = db_dir.path().join("state.db");
        let mut conn = rusqlite::Connection::open(&db_path).unwrap();
        rt_db::migrate(&conn).unwrap();
        let summary = plan
            .apply_native_import(
                &mut conn,
                db_dir.path().join("fastresume"),
                &options,
                ImportPolicy::TrustHints,
            )
            .unwrap();
        assert_eq!(summary.db.torrents, 0);
        assert!(db_path.exists());
    }

    #[test]
    fn filter_plan_keeps_only_trusted_complete_when_requested() {
        fn torrent(
            hash: &str,
            completed: Option<bool>,
            confidence: ResumeConfidence,
        ) -> MigrationTorrent {
            MigrationTorrent {
                info_hash: hash.to_owned(),
                name: hash.to_owned(),
                total_length: 1,
                piece_length: 1,
                piece_count: 1,
                is_private: false,
                files: Vec::new(),
                torrent_path: PathBuf::from(format!("{hash}.torrent")),
                resume_path: Some(PathBuf::from(format!("{hash}.rtorrent"))),
                save_path: Some(PathBuf::from("/data")),
                policy: Default::default(),
                category: None,
                tags: Vec::new(),
                uploaded: None,
                downloaded: None,
                completed,
                added_at: None,
                completed_at: None,
                paused: None,
                tracker_activity: rt_migrate::TrackerActivity::default(),
                resume_confidence: confidence,
                fastresume: None,
                trackers: Vec::new(),
                warnings: Vec::new(),
            }
        }

        let plan = MigrationPlan {
            source: MigrationSource::RTorrent,
            root: PathBuf::from("/session"),
            torrents: vec![
                torrent("trusted-complete", Some(true), ResumeConfidence::Trusted),
                torrent("trusted-partial", Some(false), ResumeConfidence::Trusted),
                torrent(
                    "metadata-complete",
                    Some(true),
                    ResumeConfidence::MetadataOnly,
                ),
                torrent("unknown-complete", None, ResumeConfidence::Trusted),
            ],
            auxiliary_artifacts: Vec::new(),
            skipped: Vec::new(),
        };

        let filtered = filter_plan(
            plan,
            MigrationFilter {
                only_trusted: true,
                only_complete: true,
            },
        );

        assert_eq!(filtered.torrents.len(), 1);
        assert_eq!(filtered.torrents[0].info_hash, "trusted-complete");
    }
}
