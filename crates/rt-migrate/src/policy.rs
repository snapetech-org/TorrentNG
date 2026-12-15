//! Convert client-specific resume policy without enabling force-start or automation.
use super::{first_bencode_bool, first_bencode_i64, first_bencode_string, BValue};
use serde::{Deserialize, Serialize};

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct TransferPolicy {
    pub download_bytes_per_second: Option<i64>,
    pub upload_bytes_per_second: Option<i64>,
    pub connections: Option<i64>,
    pub ratio: Option<f64>,
    pub idle_minutes: Option<i64>,
    pub seed_minutes: Option<i64>,
    pub seeded_seconds: Option<i64>,
    pub sequential: Option<bool>,
    pub first_last: Option<bool>,
}

fn tr_speed(value: &BValue<'_>, key: &[u8]) -> Option<i64> {
    let limit = value.get(key)?;
    if first_bencode_bool(limit, &[b"use-speed-limit"]) != Some(true) {
        return None;
    }
    first_bencode_i64(limit, &[b"speed-Bps"]).filter(|n| *n > 0)
}

impl TransferPolicy {
    pub(super) fn read(value: &BValue<'_>, warnings: &mut Vec<String>) -> Self {
        let int = |key: &[u8]| first_bencode_i64(value, &[key]);
        let positive = |key: &[u8]| int(key).filter(|n| *n > 0);
        let qbt = |key: &[u8]| int(key).filter(|n| *n >= 0 || *n == -2);
        let ratio = value.get(b"ratio-limit").and_then(|v| {
            (first_bencode_i64(v, &[b"ratio-mode"]) == Some(1)).then_some(())?;
            first_bencode_string(v, &[b"ratio-limit"])?
                .parse::<f64>()
                .ok()
                .filter(|r| r.is_finite() && *r >= 0.)
        });
        let idle = value.get(b"idle-limit").and_then(|v| {
            (first_bencode_i64(v, &[b"idle-mode"]) == Some(1)).then_some(())?;
            first_bencode_i64(v, &[b"idle-limit"]).filter(|m| *m >= 0)
        });
        let result = Self {
            download_bytes_per_second: positive(b"download_rate_limit")
                .or_else(|| tr_speed(value, b"speed-limit-down")),
            upload_bytes_per_second: positive(b"upload_rate_limit")
                .or_else(|| tr_speed(value, b"speed-limit-up")),
            connections: positive(b"max_connections").or_else(|| positive(b"max-peers")),
            ratio: qbt(b"qBt-ratioLimit")
                .map(|n| if n == -2 { -2. } else { n as f64 / 1000. })
                .or(ratio),
            idle_minutes: qbt(b"qBt-inactiveSeedingTimeLimit").or(idle),
            seed_minutes: qbt(b"qBt-seedingTimeLimit"),
            seeded_seconds: first_bencode_i64(value, &[b"seeding_time", b"seeding-time-seconds"])
                .filter(|t| *t >= 0 && *t <= i64::MAX / 1000),
            sequential: first_bencode_bool(value, &[b"sequential_download"]),
            first_last: first_bencode_bool(value, &[b"qBt-firstLastPiecePriority"]),
        };
        if result.ratio == Some(-2.)
            || result.idle_minutes == Some(-2)
            || result.seed_minutes == Some(-2)
        {
            warnings.push("Inherited share limits use the destination defaults. Check the source global limits.".into());
        }
        if first_bencode_string(value, &[b"qBt-shareLimitAction"]).is_some_and(|a| a != "Default") {
            warnings.push(
                "Custom share-limit action omitted. TorrentNG stops at its configured limit."
                    .into(),
            );
        }
        if first_bencode_string(value, &[b"qBt-contentLayout"]).is_some_and(|a| a != "Original")
            || value.get(b"mapped_files").is_some()
        {
            warnings.push("Custom file layout detected. Check the mapped paths and recheck files before starting.".into());
        }
        result
    }

    pub(super) fn persist(
        &self,
        tx: &rusqlite::Transaction<'_>,
        hash: &str,
    ) -> Result<(), super::MigrationError> {
        if self == &Self::default() {
            return Ok(());
        }
        let mut row = match rt_db::get_torrent_limits(tx, hash) {
            Ok(existing) => existing,
            Err(rt_db::DbError::NotFound(_)) => rt_db::TorrentLimitRow {
                info_hash: hash.to_owned(),
                download_limit: None,
                upload_limit: None,
                max_connections: None,
                seed_ratio_limit: None,
                seed_idle_limit: None,
                seed_time_limit: None,
                sequential_download: false,
                sequential_download_from_piece: None,
                first_last_piece_prio: false,
                force_start: false,
                super_seeding: false,
                auto_tmm: false,
                auto_management: false,
            },
            Err(err) => return Err(err.into()),
        };
        row.download_limit = self.download_bytes_per_second.or(row.download_limit);
        row.upload_limit = self.upload_bytes_per_second.or(row.upload_limit);
        row.max_connections = self.connections.or(row.max_connections);
        row.seed_ratio_limit = self.ratio.or(row.seed_ratio_limit);
        row.seed_idle_limit = self.idle_minutes.or(row.seed_idle_limit);
        row.seed_time_limit = self.seed_minutes.or(row.seed_time_limit);
        row.sequential_download = self.sequential.unwrap_or(row.sequential_download);
        row.first_last_piece_prio = self.first_last.unwrap_or(row.first_last_piece_prio);
        rt_db::upsert_torrent_limits_in_tx(tx, &row)?;
        if let Some(ms) = self.seeded_seconds.and_then(|n| n.checked_mul(1000)) {
            tx.execute(
                "UPDATE torrent_seed_clock SET active_ms=max(active_ms,?2) WHERE info_hash=?1",
                rusqlite::params![hash, ms],
            )?;
        }
        Ok(())
    }
}
