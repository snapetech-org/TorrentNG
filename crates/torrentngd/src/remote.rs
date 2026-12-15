//! Opt-in machine-to-machine control. No admin cookie or public login can
//! issue a credential, read an automation plan, or authorize an exchange.
use crate::automation::{inbox_page, ledger, Plan};
use anyhow::{ensure, Result};
use axum::{
    body::Body,
    extract::{DefaultBodyLimit, Path, State},
    http::{header, HeaderMap, HeaderValue, Request, StatusCode as Code},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use jiff::Timestamp;
use rt_api_model::{api_token_allowed, bearer_token};
use rt_api_native::access::Grants;
use rusqlite::{params, Connection, OpenFlags};
use serde::Deserialize;
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    io::Write,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};
use uuid::Uuid;

pub(super) const CLAIM: &str = "/api/v1/devices/claim";
const MAX_PLAN: usize = 256 * 1024;
type Reply = std::result::Result<Json<Value>, Code>;

struct Control {
    root: PathBuf,
    plan: Option<PathBuf>,
    admins: Vec<String>,
    grants: Arc<Grants>,
    serial: Arc<tokio::sync::Mutex<()>>,
}
type Shared = Arc<Control>;

fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut s, b| {
            use std::fmt::Write;
            let _ = write!(s, "{b:02x}");
            s
        })
}
fn random(kind: &str) -> String {
    format!(
        "tng-{kind}-{}{}",
        Uuid::new_v4().simple(),
        Uuid::new_v4().simple()
    )
}
fn open(root: &FsPath) -> Result<Connection> {
    let db = Connection::open_with_flags(
        root.join("paired-devices.sqlite"),
        OpenFlags::SQLITE_OPEN_READ_WRITE
            | OpenFlags::SQLITE_OPEN_CREATE
            | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?;
    db.execute_batch("PRAGMA synchronous=FULL;
        CREATE TABLE IF NOT EXISTS devices(id TEXT PRIMARY KEY, role TEXT NOT NULL,
        destination TEXT, fingerprint TEXT UNIQUE NOT NULL, expires INTEGER, created INTEGER NOT NULL);")?;
    Ok(db)
}
fn records(db: &Connection, public: bool) -> Result<Vec<Value>> {
    let mut stmt = db.prepare("SELECT id,role,destination,fingerprint,expires,created FROM devices ORDER BY created,id LIMIT 129")?;
    let rows = stmt.query_map([],|r| {
        let actor: String = r.get(0)?;
        let mut record = json!({"actor":actor, "role":r.get::<_,String>(1)?, "destination":r.get::<_,Option<String>>(2)?});
        let expiry = r.get::<_,Option<i64>>(4)?;
        if public {
            record["expires_at"] = json!(expiry);
            record["created_at"] = json!(r.get::<_,i64>(5)?);
            record["paired"] = json!(expiry.is_none());
        } else if expiry.is_some() {
            return Ok(None);
        } else {
            record["token"] = json!(r.get::<_,String>(3)?);
        }
        Ok(Some(record))
    })?;
    let all = rows.collect::<rusqlite::Result<Vec<_>>>()?;
    ensure!(all.len() <= 128, "too many paired devices");
    Ok(all.into_iter().flatten().collect())
}
fn publish(s: &Control, db: &Connection) -> Result<()> {
    let result = (|| {
        let data = serde_json::to_vec(&records(db, false)?)?;
        s.grants.set_devices(&data).map_err(anyhow::Error::msg)
    })();
    if result.is_err() {
        let _ = s.grants.set_devices(b"[]");
    }
    result
}
pub(super) fn router(root: &FsPath, admins: &[String], grants: Arc<Grants>) -> Result<Router> {
    let pairing = std::env::var("TORRENTNG_PAIRING").as_deref() == Ok("1");
    let automation = std::env::var("TORRENTNG_REMOTE_AUTOMATION").as_deref() == Ok("1");
    if !pairing && !automation {
        return Ok(Router::new());
    }
    ensure!(
        !admins.is_empty(),
        "remote control requires administrator API tokens"
    );
    let plan = if automation {
        ensure!(
            std::env::var("TORRENTNG_AUTOMATION_RELOAD").as_deref() == Ok("1"),
            "remote automation requires live reload"
        );
        let path = PathBuf::from(
            std::env::var_os("TORRENTNG_AUTOMATION_FILE")
                .ok_or_else(|| anyhow::anyhow!("configure an automation file"))?,
        );
        ensure!(path.is_absolute(), "use an absolute automation path");
        Some(path)
    } else {
        None
    };
    let state = Arc::new(Control {
        root: root.into(),
        plan,
        admins: admins.to_vec(),
        grants,
        serial: Default::default(),
    });
    let mut app = Router::new();
    if pairing {
        publish(&state, &open(root)?)?;
        app = app
            .route("/api/v1/devices", get(list).post(invite))
            .route("/api/v1/devices/:actor", delete(revoke))
            .route(CLAIM, post(claim));
    }
    if automation {
        app = app
            .route("/api/v1/automation/plan", get(read_plan).put(save_plan))
            .route("/api/v1/automation/inbox", post(inbox))
            .route("/api/v1/automation/status", get(status))
            .route("/api/v1/automation/retry/:key", post(retry));
    }
    Ok(app
        .layer(DefaultBodyLimit::max(MAX_PLAN + 1024))
        .layer(middleware::from_fn_with_state(state.clone(), authorize))
        .with_state(state))
}
async fn authorize(State(s): State<Shared>, req: Request<Body>, next: Next) -> Response {
    let Some(token) = bearer_token(req.headers()) else {
        return Code::UNAUTHORIZED.into_response();
    };
    if req.headers().contains_key(header::COOKIE)
        || req.uri().query().is_some()
        || (req.uri().path() != CLAIM && !api_token_allowed(&s.admins, &token))
    {
        return Code::FORBIDDEN.into_response();
    }
    let mut response = next.run(req).await;
    response.headers_mut().insert(
        header::CACHE_CONTROL,
        HeaderValue::from_static("private, no-store"),
    );
    response
}
async fn blocking(s: Shared, f: impl FnOnce(&Control) -> Reply + Send + 'static) -> Reply {
    let guard = s.serial.clone().lock_owned().await;
    tokio::task::spawn_blocking(move || {
        let _guard = guard;
        f(&s)
    })
    .await
    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
}
fn unavailable<T>(_: T) -> Code {
    Code::SERVICE_UNAVAILABLE
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Invite {
    actor: String,
    role: String,
    destination: Option<String>,
}
async fn invite(State(s): State<Shared>, Json(input): Json<Invite>) -> Reply {
    blocking(s,move|s|{
        let secret=random("invite");
        let digest=hash(secret.as_bytes());
        let probe=json!([{"actor":input.actor,"role":input.role,"destination":input.destination,"token":digest}]);
        Grants::default().set_devices(&serde_json::to_vec(&probe).map_err(unavailable)?).map_err(|_|Code::BAD_REQUEST)?;
        if matches!(input.actor.as_str(),"."|"..") {return Err(Code::BAD_REQUEST)}
        let now=Timestamp::now().as_second();
        let db=open(&s.root).map_err(unavailable)?;
        db.execute("DELETE FROM devices WHERE expires<=?1",[now]).map_err(unavailable)?;
        if db.execute("INSERT OR IGNORE INTO devices SELECT ?1,?2,?3,?4,?5,?6 WHERE (SELECT count(*) FROM devices)<128",
          params![input.actor,input.role,input.destination,digest,now+300,now]).map_err(unavailable)?!=1 {return Err(Code::CONFLICT)}
        Ok(Json(json!({"invitation":secret, "expires_at":now+300,"actor":input.actor,"role":input.role})))
    }).await
}
async fn list(State(s): State<Shared>) -> Reply {
    blocking(s, |s| {
        let db = open(&s.root).map_err(unavailable)?;
        db.execute(
            "DELETE FROM devices WHERE expires<=?1",
            [Timestamp::now().as_second()],
        )
        .map_err(unavailable)?;
        Ok(Json(json!(records(&db, true).map_err(unavailable)?)))
    })
    .await
}
async fn claim(State(s): State<Shared>, headers: HeaderMap) -> Reply {
    let invitation = bearer_token(&headers)
        .filter(|t| t.starts_with("tng-invite-") && t.len() == 75)
        .ok_or(Code::UNAUTHORIZED)?;
    blocking(s, move |s| {
        let db = open(&s.root).map_err(unavailable)?;
        let secret = random("device");
        let info = db
            .query_row(
                "UPDATE devices SET expires=NULL,fingerprint=?1
            WHERE fingerprint=?2 AND expires>?3 RETURNING id,role",
                params![
                    hash(secret.as_bytes()),
                    hash(invitation.as_bytes()),
                    Timestamp::now().as_second()
                ],
                |r| Ok((r.get::<_, String>(0)?, r.get::<_, String>(1)?)),
            )
            .map_err(|e| match e {
                rusqlite::Error::QueryReturnedNoRows => Code::UNAUTHORIZED,
                _ => unavailable(e),
            })?;
        publish(s, &db).map_err(unavailable)?;
        Ok(Json(json!({"token":secret,"actor":info.0,"role":info.1})))
    })
    .await
}
async fn revoke(State(s): State<Shared>, Path(actor): Path<String>) -> Reply {
    blocking(s, move |s| {
        let db = open(&s.root).map_err(unavailable)?;
        if db
            .execute("DELETE FROM devices WHERE id=?1", [&actor])
            .map_err(unavailable)?
            != 1
        {
            return Err(Code::NOT_FOUND);
        }
        publish(s, &db).map_err(unavailable)?;
        Ok(Json(json!({"revoked":actor})))
    })
    .await
}

fn current(s: &Control) -> std::result::Result<(&FsPath, Vec<u8>), Code> {
    let path = s.plan.as_deref().ok_or(Code::NOT_FOUND)?;
    Ok((
        path,
        rt_storage::read_file_no_follow_limited(path, MAX_PLAN).map_err(unavailable)?,
    ))
}
async fn read_plan(State(s): State<Shared>) -> Reply {
    blocking(s,|s|{
        let (_,raw)=current(s)?;
        Ok(Json(json!({"revision":hash(&raw),"plan":serde_json::from_slice::<Value>(&raw).map_err(unavailable)?})))
    }).await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Update {
    revision: String,
    plan: Value,
}
async fn save_plan(State(s): State<Shared>, Json(update): Json<Update>) -> Reply {
    blocking(s, move |s| {
        let raw = serde_json::to_vec(&update.plan).map_err(unavailable)?;
        if raw.len() > MAX_PLAN {
            return Err(Code::PAYLOAD_TOO_LARGE);
        }
        Plan::parse(&raw).map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
        let _lease = rt_storage::acquire_lease(&s.root.join(".automation-plan.lock"))
            .map_err(|_| Code::CONFLICT)?;
        let (path, old) = current(s)?;
        if hash(&old) != update.revision {
            return Err(Code::CONFLICT);
        }
        let temp = path.with_file_name(format!(".plan-{}", Uuid::new_v4()));
        let mut file = rt_storage::create_new_file_no_follow(&temp).map_err(unavailable)?;
        let result = (|| -> Reply {
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt;
                file.set_permissions(std::fs::Permissions::from_mode(0o600))
                    .map_err(unavailable)?;
            }
            file.write_all(&raw).map_err(unavailable)?;
            file.sync_all().map_err(unavailable)?;
            drop(file);
            if current(s)?.1 != old {
                return Err(Code::CONFLICT);
            }
            rt_storage::rename_no_follow(&temp, path).map_err(unavailable)?;
            #[cfg(unix)]
            std::fs::File::open(path.parent().ok_or(Code::BAD_REQUEST)?)
                .and_then(|f| f.sync_all())
                .map_err(unavailable)?;
            Ok(Json(json!({"revision":hash(&raw)})))
        })();
        if result.is_err() {
            let _ = rt_storage::remove_file_no_follow(&temp);
        }
        result
    })
    .await
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Search {
    query: String,
    before: Option<i64>,
}
async fn inbox(State(s): State<Shared>, Json(q): Json<Search>) -> Reply {
    blocking(s, move |s| {
        let db = ledger(&s.root).map_err(unavailable)?;
        Ok(Json(Value::Array(
            inbox_page(&db, &q.query, q.before.unwrap_or(i64::MAX))
                .map_err(|_| Code::BAD_REQUEST)?,
        )))
    })
    .await
}
async fn status(State(s): State<Shared>) -> Reply {
    blocking(s,|s|{
        let db=ledger(&s.root).map_err(unavailable)?;
        let rows=|sql:&str| -> rusqlite::Result<Vec<Value>> {
            let mut stmt=db.prepare(sql)?;
            let rows=stmt.query_map([],|r| Ok(json!({"job":r.get::<_,String>(0)?,"stamp":r.get::<_,i64>(1)?,
                "status":r.get::<_,String>(2)?,"receipt":r.get::<_,Option<String>>(3)?})))?;
            rows.collect()
        };
        Ok(Json(json!({
            "runs":rows("SELECT job,stamp,status,NULL FROM runs ORDER BY stamp DESC LIMIT 128").map_err(unavailable)?,
            "review":rows("SELECT job,stamp,status,key FROM receipts WHERE status IN ('review','unconfirmed') ORDER BY stamp DESC LIMIT 200").map_err(unavailable)?
        })))
    }).await
}
async fn retry(State(s): State<Shared>, Path(key): Path<String>) -> Reply {
    blocking(s,move|s|{
        let db=ledger(&s.root).map_err(unavailable)?;
        let _idle=rt_storage::acquire_lease(&s.root.join(".automation-submit.lock")).map_err(|_|Code::CONFLICT)?;
        if db.execute("DELETE FROM receipts WHERE key=?1 AND kind IN ('feed','watch') AND status IN ('unconfirmed','review')",[&key]).map_err(unavailable)?!=1 {return Err(Code::CONFLICT)}
        Ok(Json(json!({"released":key})))
    }).await
}
