//! A deliberately offline entry point. No --apply flag and no source credentials.
#[cfg(not(target_os = "linux"))]
fn main() {
    eprintln!("tng-seed requires Linux mount inspection");
    std::process::exit(2)
}

#[cfg(target_os = "linux")]
fn main() -> Result<(), Box<dyn std::error::Error>> {
    use rt_migrate::{
        coordinator::{inventory::Inventory, metainfo, verify, Identity},
        dry_run_generic_torrent_directory, dry_run_qbittorrent_backup_with_options,
        dry_run_rtorrent_session_with_options, ImportOptions, PathRemap,
    };
    use std::{env, io, path::Path};
    let args: Vec<_> = env::args().skip(1).collect();
    const USAGE: &str = "usage: tng-seed inventory QB_BACKUP RT_SESSION TARGET_BLOBS [qb:/old=/seed ...] | verify FILE.torrent /seed/parent";
    match args.as_slice() {
        [cmd, path, root] if cmd == "verify" => {
            let raw = rt_storage::read_file_no_follow_limited(
                Path::new(path),
                rt_metainfo::MAX_TORRENT_BYTES,
            )?;
            let meta = rt_metainfo::parse_torrent(&raw)?;
            let proof = verify(&meta, Path::new(root))?;
            serde_json::to_writer(io::stdout().lock(), &proof)?;
        }
        [cmd, qbit, rtorrent, target, maps @ ..] if cmd == "inventory" => {
            let mut inventory = Inventory::default();
            let dest = dry_run_generic_torrent_directory(target)?;
            if !dest.skipped.is_empty() {
                return Err("incomplete destination metainfo".into());
            }
            for torrent in &dest.torrents {
                inventory.add_target(&Identity::from_meta(&metainfo(torrent)?));
            }
            let mut q = ImportOptions::default();
            let mut r = ImportOptions::default();
            for m in maps {
                let (source, pair) = m
                    .split_once(':')
                    .ok_or("expected qb:FROM=TO or rt:FROM=TO")?;
                let (from, to) = pair.split_once('=').ok_or("missing path mapping")?;
                if !Path::new(from).is_absolute() || !Path::new(to).is_absolute() {
                    return Err("absolute roots required".into());
                }
                let options = match source {
                    "qb" => &mut q,
                    "rt" => &mut r,
                    _ => return Err("unknown client".into()),
                };
                options.path_remaps.push(PathRemap::new(from, to));
            }
            inventory.scan(&dry_run_qbittorrent_backup_with_options(qbit, &q)?, &q)?;
            inventory.scan(&dry_run_rtorrent_session_with_options(rtorrent, &r)?, &r)?;
            serde_json::to_writer(io::stdout().lock(), &inventory.finish())?;
        }
        _ => return Err(USAGE.into()),
    }
    Ok(())
}
