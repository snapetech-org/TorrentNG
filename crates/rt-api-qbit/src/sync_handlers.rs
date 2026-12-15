use super::*;
use crate::model::QbServerState;
use rt_api_model::ChunkedVec;
use rt_session::REGISTRY_DELTA_PAGE_MAX;
use serde::ser::{SerializeMap, Serializer};
#[derive(Debug, Deserialize)]
pub struct MaindataQuery {
    pub rid: Option<i64>,
}

#[derive(Debug, Serialize)]
pub(super) struct SyncMaindataResponse {
    rid: i64,
    full_update: bool,
    torrents: SyncTorrentMap,
    torrents_removed: Vec<String>,
    server_state: QbServerState,
}

#[derive(Debug)]
struct SyncTorrentMap {
    infos: Vec<QbTorrentInfo>,
}

impl Serialize for SyncTorrentMap {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: Serializer,
    {
        let mut map = serializer.serialize_map(Some(self.infos.len()))?;
        for info in &self.infos {
            map.serialize_entry(&info.hash, info)?;
        }
        map.end()
    }
}

pub async fn handle_sync_maindata(
    State(state): State<AppState>,
    Query(q): Query<MaindataQuery>,
) -> impl IntoResponse {
    let (current_revision, requested_revision) = {
        let registry = state.registry.read().await;
        (
            registry.revision(),
            q.rid
                .filter(|rid| *rid > 0)
                .map(|rid| (rid as u64).saturating_sub(1)),
        )
    };
    let empty_entries = Arc::new(ChunkedVec::from_vec(Vec::<rt_session::TorrentEntry>::new()));
    let (revision, full_update, entries, torrents_removed) =
        if requested_revision.is_some_and(|requested| requested == current_revision) {
            (current_revision, false, empty_entries, Vec::new())
        } else {
            let delta = if let Some(requested_revision) =
                requested_revision.filter(|requested| *requested <= current_revision)
            {
                let registry = state.registry.read().await;
                // qBittorrent's RID is the continuation cursor. Returning the
                // page cursor lets the next sync request drain a large backlog
                // without constructing one oversized delta response.
                registry
                    .delta_since_page(requested_revision, REGISTRY_DELTA_PAGE_MAX)
                    .map(|page| {
                        let entries = page
                            .changed
                            .into_iter()
                            .filter_map(|hash| registry.get(&hash))
                            .collect::<Vec<_>>();
                        let removed = page
                            .removed
                            .into_iter()
                            .filter(|hash| registry.get(hash).is_none())
                            .collect::<Vec<_>>();
                        (
                            page.through_revision,
                            Arc::new(ChunkedVec::from_vec(entries)),
                            removed,
                        )
                    })
            } else {
                None
            };
            if let Some((revision, entries, removed)) = delta {
                (revision, false, entries, removed)
            } else {
                // Full updates use the shared snapshot cache. This remains
                // O(N) when the registry changes, but repeated qBit polling
                // no longer clones every TorrentEntry independently of the
                // TorrentNG/SSE snapshot consumers.
                let snapshot = match state.torrent_snapshot(None).await {
                    Ok(snapshot) => snapshot,
                    Err(TorrentSnapshotError::Expired { revision }) => {
                        return (
                            StatusCode::SERVICE_UNAVAILABLE,
                            format!("failed to build torrent snapshot at revision {revision}"),
                        )
                            .into_response();
                    }
                };
                (snapshot.revision, true, snapshot.entries, Vec::new())
            }
        };
    let torrent_count = entries.len();
    let include_live = torrent_count <= QBIT_LIVE_PROJECTION_MAX_ENTRIES;
    let estimate = estimate_qbit_torrent_info_page_bytes(entries.iter(), include_live);
    let _lease = if include_live && state.engine.is_some() {
        match reserve_qbit_api_snapshot(&state, estimate).await {
            Ok(Some(lease)) => Some(lease),
            Ok(None) => return qbit_api_snapshot_budget_exhausted(),
            Err(e) => return (StatusCode::SERVICE_UNAVAILABLE, e).into_response(),
        }
    } else {
        None
    };
    let active_rechecks = if entries.is_empty() {
        Arc::new(HashSet::new())
    } else {
        active_recheck_hashes(&state).await
    };
    let infos = if include_live {
        let live_entries = entries.iter().cloned().collect();
        match load_qbit_live_projections(&state, live_entries, Arc::clone(&active_rechecks)).await {
            Ok(infos) => infos,
            Err(error) => return qbit_backend_unavailable(&error),
        }
    } else {
        Vec::new()
    };
    state.api_metrics.record_estimated_response_bytes(estimate);
    let rid = qbit_registry_rid(revision);
    let (alltime_dl, alltime_ul, session_rates, connected_peers, queued_io_jobs) =
        if let Some(engine) = &state.engine {
            match engine.stats().await {
                Ok(stats) => (
                    qbit_i64(stats.bytes_downloaded),
                    qbit_i64(stats.bytes_uploaded),
                    QbitSwarmProjection {
                        download_rate: stats.download_rate,
                        upload_rate: stats.upload_rate,
                        ..Default::default()
                    },
                    qbit_i64(stats.connected_peers),
                    qbit_i64(stats.storage_jobs_queue_depth),
                ),
                Err(error) => return qbit_backend_unavailable(&error),
            }
        } else {
            let (alltime_dl, alltime_ul) = entries.iter().fold((0_i64, 0_i64), |(dl, ul), info| {
                (
                    dl.saturating_add(qbit_i64(info.stats.downloaded)),
                    ul.saturating_add(qbit_i64(info.stats.uploaded)),
                )
            });
            (
                alltime_dl,
                alltime_ul,
                qbit_session_rates_from_infos(&infos),
                qbit_i64(
                    infos
                        .iter()
                        .map(|info| info.num_leechs as u64 + info.num_seeds as u64)
                        .sum(),
                ),
                0,
            )
        };
    let global_ratio = if alltime_dl > 0 {
        alltime_ul as f64 / alltime_dl as f64
    } else {
        0.0
    };
    let limits = match global_limits_result(&state).await {
        Ok(limits) => limits,
        Err(error) => return qbit_backend_unavailable(&error),
    };
    let free_space_on_disk = if let Some(engine) = &state.engine {
        match engine.list_storage_roots().await {
            Ok(roots) => roots
                .into_iter()
                .filter(|root| root.ok)
                .map(|root| root.available_bytes)
                .max()
                .map(qbit_i64)
                .unwrap_or(0),
            Err(error) => return qbit_backend_unavailable(&error),
        }
    } else {
        0
    };
    let resp = SyncMaindataResponse {
        rid,
        full_update,
        torrents: SyncTorrentMap { infos },
        torrents_removed,
        server_state: QbServerState {
            dl_info_speed: session_rates.download_rate,
            dl_info_data: alltime_dl,
            up_info_speed: session_rates.upload_rate,
            up_info_data: alltime_ul,
            alltime_dl,
            alltime_ul,
            average_time_queue: 0,
            connection_status: "connected".into(),
            free_space_on_disk,
            global_ratio,
            queued_io_jobs,
            queueing: false,
            read_cache_hits: "0".into(),
            read_cache_overload: "0".into(),
            refresh_interval: 1500,
            total_buffers_size: 0,
            total_peer_connections: connected_peers,
            total_queued_size: 0,
            total_wasted_session: 0,
            dl_rate_limit: limits.download_limit,
            up_rate_limit: limits.upload_limit,
            use_alt_speed_limits: limits.speed_limits_mode,
            write_cache_overload: "0".into(),
        },
    };
    if !include_live {
        return stream_catalogue(state, entries, active_rechecks, None, Some(resp)).await;
    }
    (StatusCode::OK, Json(resp)).into_response()
}

// Large catalogues never need live per-torrent RPCs. Serialize directly from
// the immutable snapshot, keeping one bounded output batch and the reservation
// alive until the body is consumed or the HTTP client goes away.
pub(super) async fn stream_catalogue(
    state: AppState,
    entries: Arc<ChunkedVec<rt_session::TorrentEntry>>,
    rechecks: Arc<HashSet<String>>,
    order: Option<Vec<usize>>,
    envelope: Option<SyncMaindataResponse>,
) -> Response {
    let count = order.as_ref().map_or(entries.len(), Vec::len);
    let at = |pos: usize| {
        entries
            .get(order.as_ref().map_or(pos, |v| v[pos]))
            .expect("immutable snapshot index")
    };
    let mut peak = 0u64;
    let batch = 32;
    for start in (0..count).step_by(batch) {
        let end = count.min(start + batch);
        peak = peak.max(estimate_qbit_torrent_info_page_bytes(
            (start..end).map(at),
            false,
        ));
    }
    let index_bytes = order.as_ref().map_or(0, |v| {
        v.capacity().saturating_mul(std::mem::size_of::<usize>())
    }) as u64;
    let budget = peak
        .saturating_mul(2)
        .saturating_add(index_bytes)
        .saturating_add(64 * 1024);
    let lease = match reserve_qbit_api_snapshot(&state, budget).await {
        Ok(None) if state.engine.is_some() => return qbit_api_snapshot_budget_exhausted(),
        Ok(value) => value,
        Err(error) => return qbit_backend_unavailable(&error),
    };
    let keyed = envelope.is_some();
    let mut prefix = if let Some(resp) = envelope {
        let Ok(serde_json::Value::Object(mut fields)) = serde_json::to_value(resp) else {
            return StatusCode::INTERNAL_SERVER_ERROR.into_response();
        };
        fields.remove("torrents");
        let mut out = serde_json::to_vec(&fields).expect("server state is JSON");
        out.pop();
        out.extend_from_slice(br#","torrents":{"#);
        out
    } else {
        vec![b'[']
    };
    let body = futures::stream::try_unfold((0usize, lease), move |(pos, lease)| {
        let entries = Arc::clone(&entries);
        let state = state.clone();
        let rechecks = Arc::clone(&rechecks);
        let mut buf = std::mem::take(&mut prefix);
        let end = count.min(pos + batch);
        let mut indices = [0usize; 32];
        for i in pos..end {
            indices[i - pos] = order.as_ref().map_or(i, |v| v[i]);
        }
        async move {
            if pos >= count {
                return Ok::<_, std::io::Error>(None);
            }
            for (offset, index) in indices.iter().take(end - pos).enumerate() {
                let entry = entries.get(*index).expect("immutable snapshot index");
                let info = qbit_torrent_info(&state, entry, &rechecks, false, None)
                    .await
                    .map_err(std::io::Error::other)?;
                if pos + offset != 0 {
                    buf.push(b',');
                }
                if keyed {
                    serde_json::to_writer(&mut buf, &info.hash)?;
                    buf.push(b':');
                }
                serde_json::to_writer(&mut buf, &info)?;
            }
            if end == count {
                if keyed {
                    buf.extend_from_slice(b"}}");
                } else {
                    buf.push(b']');
                }
            }
            Ok(Some((buf, (end, lease))))
        }
    });
    (
        [(header::CONTENT_TYPE, "application/json")],
        axum::body::Body::from_stream(body),
    )
        .into_response()
}
