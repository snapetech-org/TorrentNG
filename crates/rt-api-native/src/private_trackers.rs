//! Two-step exact URL rotation. A receipt binds the full selection, current
//! tracker lists, tiers and replacement. Secrets never appear in a response.
use crate::{handlers::require_mutation_auth, AppState};
use axum::{
    extract::State,
    http::{HeaderMap, StatusCode as Code},
    response::{IntoResponse, Response},
    Json,
};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine as _};
use serde::Deserialize;
use serde_json::json;
use sha2::{Digest, Sha256};
use std::collections::HashSet;

static ROTATIONS: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Rotation {
    hashes: Vec<String>,
    from: String,
    to: String,
    confirm: Option<String>,
}

fn site(raw: &str) -> Option<(String, u16)> {
    if raw.len() > 4096 || !raw.bytes().all(|c| c.is_ascii_graphic() && c != b'\\') {
        return None;
    }
    let url = url::Url::parse(raw).ok()?;
    if url.scheme() != "https"
        || !url.username().is_empty()
        || url.password().is_some()
        || url.fragment().is_some()
        || url.path() == "/"
    {
        return None;
    }
    Some((url.host_str()?.to_owned(), url.port_or_known_default()?))
}

pub(super) async fn rotate(
    State(state): State<AppState>,
    headers: HeaderMap,
    Json(mut req): Json<Rotation>,
) -> Response {
    if let Some(response) = require_mutation_auth(&state, &headers) {
        return response;
    }
    let Ok(_permit) = ROTATIONS.try_acquire() else {
        return Code::TOO_MANY_REQUESTS.into_response();
    };
    let Some(engine) = &state.engine else {
        return Code::SERVICE_UNAVAILABLE.into_response();
    };
    let Some(origin) = site(&req.from) else {
        return Code::BAD_REQUEST.into_response();
    };
    if site(&req.to).as_ref() != Some(&origin)
        || req.from == req.to
        || !(1..=256).contains(&req.hashes.len())
    {
        return Code::BAD_REQUEST.into_response();
    }
    let mut seen = HashSet::new();
    for hash in &mut req.hashes {
        hash.make_ascii_lowercase();
        if !matches!(hash.len(), 40 | 64)
            || !hash.bytes().all(|b| b.is_ascii_hexdigit())
            || !seen.insert(hash.clone())
        {
            return Code::BAD_REQUEST.into_response();
        }
    }
    req.hashes.sort();
    let mut reviewed = Vec::new();
    let mut preview = Vec::new();
    let mut budget = 4 * 1024 * 1024usize;
    let mut digest = Sha256::new();
    digest.update(serde_json::to_vec(&(&req.from, &req.to)).expect("string tuple"));
    for hash in req.hashes {
        let Ok(meta) = engine.torrent_metadata(hash.clone()).await else {
            return Code::CONFLICT.into_response();
        };
        if !meta.is_private
            || meta.trackers.contains(&req.to)
            || meta.trackers.iter().filter(|u| **u == req.from).count() != 1
        {
            return Code::CONFLICT.into_response();
        }
        for url in &meta.trackers {
            let Some(left) = budget.checked_sub(url.len() + 32) else {
                return Code::PAYLOAD_TOO_LARGE.into_response();
            };
            budget = left;
        }
        let Ok(rows) = engine.torrent_trackers(hash.clone()).await else {
            return Code::CONFLICT.into_response();
        };
        let Some(target) = rows.iter().find(|t| t.announce == req.from) else {
            return Code::CONFLICT.into_response();
        };
        let tiers: Vec<_> = rows.iter().map(|t| (t.tier, &t.announce)).collect();
        digest.update(serde_json::to_vec(&(&hash, &meta.trackers, tiers)).expect("tracker fields"));
        preview.push(json!({"hash":hash,"tier":target.tier,"trackers":meta.trackers.len()}));
        reviewed.push((hash, meta.trackers));
    }
    let receipt = URL_SAFE_NO_PAD.encode(digest.finalize());
    let Some(confirm) = req.confirm else {
        return Json(
            json!({"site":origin.0,"port":origin.1,"selection":preview,"receipt":receipt}),
        )
        .into_response();
    };
    if receipt != confirm {
        return Code::CONFLICT.into_response();
    }
    let mut applied = Vec::new();
    for (hash, expected) in reviewed {
        let mut replacement = expected.clone();
        for item in &mut replacement {
            if *item == req.from {
                item.clone_from(&req.to);
            }
        }
        if engine
            .replace_reviewed_trackers(hash.clone(), expected, replacement)
            .await
            .is_err()
        {
            // Live announce actors acknowledge independently. Never claim that
            // another torrent was rolled back, and stop at the first conflict.
            return (
                Code::CONFLICT,
                Json(json!({"applied":applied,"inspect":hash})),
            )
                .into_response();
        }
        applied.push(hash);
    }
    Json(json!({"applied":applied})).into_response()
}
