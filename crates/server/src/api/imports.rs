//! Moving from another monitoring tool (ADR-0146): the sources, a preview
//! from an upload or a connection, its confirmation and its undo.
//!
//! Administrators of the target site only. Nothing but the run is written
//! until the confirmation; a connection's token is used for the one
//! request and never stored or logged.

use std::collections::{BTreeMap, HashSet};
use std::io::Read;

use axum::extract::rejection::JsonRejection;
use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::Json;
use base64::Engine;
use jiff::{tz::TimeZone, SignedDuration};
use monitorflow_common::time::Timestamp;
use monitorflow_import::source::{self, Connection, File, Input, SourceInfo, MAX_HOSTS};
use monitorflow_import::ReadError;
use serde::{Deserialize, Serialize};
use serde_json::json;
use uuid::Uuid;

use super::audit::{self, Event};
use super::auth::CurrentUser;
use super::notifications::is_global_admin;
use super::roles::Role;
use super::sensors::{body, parse_id};
use super::{ApiError, ApiState};
use crate::import::store::{self, Outcome, Run, StoreError};
use crate::import::{self, Item, List, PREVIEW_HOURS};

/// Longest file name an upload may have, in characters.
const MAX_FILE_NAME: usize = 255;
/// Longest `input` a run keeps, and its audit entry shows, in characters.
const MAX_SHOWN: usize = 1024;

/// `text` cut to `max` characters, never inside one.
fn clip(text: &str, max: usize) -> String {
    match text.char_indices().nth(max) {
        Some((end, _)) => text[..end].to_owned(),
        None => text.to_owned(),
    }
}

/// Largest request body of a preview. The web interface compresses files,
/// so this carries PRTG's largest, which shrinks more than ten times.
pub const MAX_BODY: usize = 96 * 1024 * 1024;

/// One upload is decompressed and read at a time: a few kilobytes of gzip
/// can stand for hundreds of megabytes, and several at once would take the
/// server's memory.
static READING: tokio::sync::Semaphore = tokio::sync::Semaphore::const_new(1);

/// A reader the server offers.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ImportSource)]
pub struct SourceView {
    /// What `source` takes: `zabbix`, `prometheus`, …
    pub id: String,
    /// The product's name.
    pub name: String,
    /// File extensions an upload accepts, without the dot; empty when it
    /// reads no files.
    pub extensions: Vec<String>,
    /// Whether an upload takes several files at once.
    pub many_files: bool,
    /// Most bytes an upload's files may have together, decompressed.
    pub max_bytes: u64,
    /// The fields of `connection`; empty when it cannot connect.
    pub connect: Vec<FieldView>,
}

/// One field of a connection.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ImportField)]
pub struct FieldView {
    pub key: String,
    /// A token or password: never stored, never shown back.
    pub secret: bool,
    pub optional: bool,
    pub placeholder: String,
}

impl From<SourceInfo> for SourceView {
    fn from(info: SourceInfo) -> Self {
        Self {
            id: info.id.into(),
            name: info.name.into(),
            extensions: info.extensions.iter().map(|e| (*e).to_owned()).collect(),
            many_files: info.many_files,
            max_bytes: info.max_bytes as u64,
            connect: info
                .connect
                .into_iter()
                .map(|f| FieldView {
                    key: f.key.into(),
                    secret: f.secret,
                    optional: f.optional,
                    placeholder: f.placeholder.into(),
                })
                .collect(),
        }
    }
}

/// Body of `GET /api/imports/sources`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ImportSourceList)]
pub struct SourceList {
    pub sources: Vec<SourceView>,
}

/// An uploaded file.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = ImportFile)]
#[serde(deny_unknown_fields)]
pub struct FileRequest {
    /// Its name; readers use the extension and match names a
    /// configuration refers to.
    pub name: String,
    /// Its content: text, or base64 with `base64`.
    pub content: String,
    #[serde(default)]
    pub base64: bool,
    /// Whether the content is compressed with gzip, for a large file; it
    /// is then in `base64` too.
    #[serde(default)]
    pub gzip: bool,
}

/// Body of `POST /api/imports`: files or a connection.
#[derive(Debug, Deserialize, utoipa::ToSchema)]
#[schema(as = ImportRequest)]
#[serde(deny_unknown_fields)]
pub struct PreviewRequest {
    /// The reader, from `GET /api/imports/sources`.
    pub source: String,
    /// The site servers go to; may be left out when the user administers
    /// one site only.
    #[serde(default)]
    pub site_id: Option<Uuid>,
    /// Files to read.
    #[serde(default)]
    pub files: Vec<FileRequest>,
    /// The connection's fields by key, as the source lists them. Used for
    /// this request only: never stored, never logged.
    #[serde(default)]
    pub connection: Option<BTreeMap<String, String>>,
    /// The IANA time zone of maintenance windows whose source does not say
    /// it, like Zabbix's and PRTG's, which keep their server's local time
    /// (ADR-0151); UTC when absent.
    #[serde(default)]
    pub time_zone: Option<String>,
}

/// Body of `POST /api/imports/{id}/confirm`.
#[derive(Debug, Default, Deserialize, utoipa::ToSchema)]
#[schema(as = ImportConfirm)]
#[serde(deny_unknown_fields)]
pub struct ConfirmRequest {
    /// IDs of items left out. Items that need one of them are left out
    /// too.
    #[serde(default)]
    pub skip: Vec<String>,
}

/// How many items fall in each list.
#[derive(Debug, Default, Serialize, utoipa::ToSchema)]
#[schema(as = ImportCounts)]
pub struct Counts {
    pub exact: u32,
    pub approximated: u32,
    pub not_movable: u32,
    /// Items MonitorFlow has already.
    pub present: u32,
    /// Items a confirmation with nothing left out would create.
    pub to_create: u32,
}

/// One import.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = Import)]
pub struct RunView {
    pub id: Uuid,
    pub source: String,
    /// The source's product name.
    pub source_name: String,
    pub site_id: Uuid,
    pub site_name: String,
    /// What was read: file names, or the address connected to.
    pub input: String,
    /// `preview`, `confirmed` or `undone`.
    pub state: String,
    pub created_at: Timestamp,
    /// Who read the source; `null` once the account is removed.
    pub created_by: Option<String>,
    /// Until when a preview can be confirmed.
    pub expires_at: Option<Timestamp>,
    pub confirmed_at: Option<Timestamp>,
    pub undone_at: Option<Timestamp>,
    pub counts: Counts,
    /// The items, in the order they are created; absent in lists.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Vec<Item>>,
    /// What the confirmation and the undo did.
    pub result: Option<Outcome>,
}

/// Body of `GET /api/imports`.
#[derive(Debug, Serialize, utoipa::ToSchema)]
#[schema(as = ImportList)]
pub struct RunList {
    /// The latest 50, newest first, without their items.
    pub imports: Vec<RunView>,
}

impl From<StoreError> for ApiError {
    fn from(error: StoreError) -> Self {
        match error {
            StoreError::Database(e) => e.into(),
            StoreError::State(s) => ApiError::Conflict(s),
            StoreError::Secrets(s) => ApiError::Internal(s),
        }
    }
}

fn counts(items: &[Item]) -> Counts {
    let mut counts = Counts::default();
    for item in items {
        match item.list {
            List::Exact => counts.exact += 1,
            List::Approximated => counts.approximated += 1,
            List::NotMovable => counts.not_movable += 1,
        }
        if item.present {
            counts.present += 1;
        }
        if item.creates() {
            counts.to_create += 1;
        }
    }
    counts
}

async fn view(state: &ApiState, run: Run, with_items: bool) -> Result<RunView, ApiError> {
    let (site_name, created_by): (String, Option<String>) = sqlx::query_as(
        "SELECT s.name, (SELECT username FROM users WHERE id = $2) FROM sites s WHERE s.id = $1",
    )
    .bind(run.site_id)
    .bind(run.created_by)
    .fetch_one(&state.pool)
    .await?;
    let source_name = source::source(&run.source)
        .map(|s| s.info().name.to_owned())
        .unwrap_or_else(|| run.source.clone());
    let items = run.items.0;
    Ok(RunView {
        id: run.id,
        source: run.source,
        source_name,
        site_id: run.site_id,
        site_name,
        input: run.input,
        expires_at: (run.state == "preview")
            .then(|| run.created_at + SignedDuration::from_hours(PREVIEW_HOURS)),
        state: run.state,
        created_at: run.created_at,
        created_by,
        confirmed_at: run.confirmed_at,
        undone_at: run.undone_at,
        counts: counts(&items),
        items: with_items.then_some(items),
        result: run.result.map(|r| r.0),
    })
}

/// Refuses who does not administer `site`: 404 when it cannot see it.
fn require_site_admin(user: &CurrentUser, site: Uuid) -> Result<(), ApiError> {
    if user.sites_with(Role::Administrator).contains(site) {
        Ok(())
    } else if user.readable_sites().contains(site) {
        Err(ApiError::Forbidden)
    } else {
        Err(ApiError::NotFound)
    }
}

/// `GET /api/imports/sources`: the readers, for any administrator.
pub async fn sources(user: CurrentUser) -> Result<Json<SourceList>, ApiError> {
    if !user.is_administrator() {
        return Err(ApiError::Forbidden);
    }
    Ok(Json(SourceList {
        sources: source::sources()
            .into_iter()
            .map(|s| s.info().into())
            .collect(),
    }))
}

/// The site of a preview: the one asked, or the user's only one.
async fn site_of(
    state: &ApiState,
    user: &CurrentUser,
    asked: Option<Uuid>,
) -> Result<Uuid, ApiError> {
    let site = match asked {
        Some(site) => site,
        None => {
            let (all, sites) = user.sites_with(Role::Administrator).bind();
            let ids: Vec<Uuid> = sqlx::query_scalar(
                "SELECT id FROM sites WHERE $1 OR id = ANY($2) ORDER BY name LIMIT 2",
            )
            .bind(all)
            .bind(&sites)
            .fetch_all(&state.pool)
            .await?;
            match ids.as_slice() {
                [one] => *one,
                [] => return Err(ApiError::Forbidden),
                _ => {
                    return Err(ApiError::Invalid(
                        "Choose the site the servers go to.".into(),
                    ))
                }
            }
        }
    };
    let exists: bool = sqlx::query_scalar("SELECT EXISTS (SELECT 1 FROM sites WHERE id = $1)")
        .bind(site)
        .fetch_one(&state.pool)
        .await?;
    if !exists {
        return Err(ApiError::NotFound);
    }
    require_site_admin(user, site)?;
    Ok(site)
}

/// The bytes of an uploaded file, at most `room` of them.
fn content_of(file: FileRequest, room: usize, info: &SourceInfo) -> Result<File, ApiError> {
    if file.gzip && !file.base64 {
        return Err(ApiError::Invalid(format!(
            "{}: gzip content is sent in base64.",
            file.name
        )));
    }
    let content = if file.base64 {
        base64::engine::general_purpose::STANDARD
            .decode(file.content.trim())
            .map_err(|_| ApiError::Invalid(format!("{}: not valid base64", file.name)))?
    } else {
        file.content.into_bytes()
    };
    let content = if file.gzip {
        let mut plain = Vec::new();
        // One byte past the room tells a file that fits from one cut.
        flate2::read::MultiGzDecoder::new(content.as_slice())
            .take(room as u64 + 1)
            .read_to_end(&mut plain)
            .map_err(|_| ApiError::Invalid(format!("{}: not valid gzip", file.name)))?;
        plain
    } else {
        content
    };
    if content.len() > room {
        return Err(read_error(source::too_large(info)));
    }
    Ok(File {
        name: file.name,
        content,
    })
}

/// What a request reads, and how the run names it.
fn input_of(request: PreviewRequest, info: &SourceInfo) -> Result<(Input, String), ApiError> {
    match (request.files.is_empty(), request.connection) {
        (false, None) => {
            if request
                .files
                .iter()
                .any(|f| f.name.chars().count() > MAX_FILE_NAME)
            {
                return Err(ApiError::Invalid(format!(
                    "A file name is longer than {MAX_FILE_NAME} characters."
                )));
            }
            let names = request
                .files
                .iter()
                .map(|f| f.name.as_str())
                .collect::<Vec<_>>()
                .join(", ");
            let names = clip(&names, MAX_SHOWN);
            let mut files = Vec::with_capacity(request.files.len());
            let mut room = info.max_bytes;
            for file in request.files {
                let file = content_of(file, room, info)?;
                room -= file.content.len();
                files.push(file);
            }
            Ok((Input::Files(files), names))
        }
        (true, Some(fields)) => {
            // Only the address is kept, never a token.
            let shown = fields
                .get("url")
                .map(|u| {
                    clip(
                        u.trim().split(['?', '#']).next().unwrap_or_default(),
                        MAX_SHOWN,
                    )
                })
                .unwrap_or_default();
            Ok((Input::Connect(Connection(fields)), shown))
        }
        _ => Err(ApiError::Invalid(
            "Give either files or a connection.".into(),
        )),
    }
}

/// `POST /api/imports`: reads the source and stores a preview; 201 with
/// it. Creates nothing else.
pub async fn preview(
    State(state): State<ApiState>,
    user: CurrentUser,
    request: Result<Json<PreviewRequest>, JsonRejection>,
) -> Result<(StatusCode, Json<RunView>), ApiError> {
    if matches!(&request, Err(r) if r.status() == StatusCode::PAYLOAD_TOO_LARGE) {
        return Err(ApiError::Invalid(format!(
            "The files are too large to send: at most {} MB. Compress them with gzip.",
            MAX_BODY / (1024 * 1024)
        )));
    }
    let request = body(request)?;
    let site = site_of(&state, &user, request.site_id).await?;
    let zone: TimeZone = match request.time_zone.as_deref() {
        None | Some("") => TimeZone::UTC,
        Some(name) => monitorflow_common::time::time_zone(name).ok_or_else(|| {
            ApiError::Invalid(format!("{name} is not a time zone, like Europe/Paris."))
        })?,
    };
    let reader = source::source(&request.source)
        .ok_or_else(|| ApiError::Invalid(format!("Unknown source {}.", request.source)))?;
    let info = reader.info();
    let source_id = info.id;
    let turn = if request.files.is_empty() {
        None
    } else {
        READING.acquire().await.ok()
    };
    let (input, shown) = tokio::task::spawn_blocking(move || {
        let (input, shown) = input_of(request, &info)?;
        source::check_input(&info, &input).map_err(read_error)?;
        Ok::<_, ApiError>((input, shown))
    })
    .await
    .map_err(|_| ApiError::Internal("The import stopped unexpectedly: try again.".into()))??;
    let now = Timestamp::now();
    let inventory = reader
        .read(input, &import::reach::context(now, is_global_admin(&user)))
        .await
        .map_err(read_error)?;
    drop(turn);
    if inventory.hosts.len() > MAX_HOSTS {
        return Err(ApiError::Invalid(format!(
            "More than {MAX_HOSTS} hosts: import them in parts."
        )));
    }
    let administered = user.sites_with(Role::Administrator);
    let modifiable = user.modifiable_customers();
    let mut existing = store::existing(
        &state.pool,
        &inventory,
        site,
        |s| administered.contains(s),
        |c| modifiable.contains(c),
    )
    .await?;
    existing.make_tags = makes_tags(&state, &user, site).await?;
    let hosts = inventory.hosts.len();
    let everywhere = is_global_admin(&user);
    // Seconds of work for a large file: not on the server's runtime.
    let planned = tokio::task::spawn_blocking(move || {
        import::plan_in(&inventory, site, everywhere, &existing, now, zone)
    })
    .await
    .map_err(|_| ApiError::Internal("The import stopped unexpectedly: try again.".into()))?;
    let id = store::create(
        &state.pool,
        source_id,
        site,
        &shown,
        &planned.items,
        &planned.secrets,
        user.id,
    )
    .await?;
    let counts = counts(&planned.items);
    audit::record(
        &state.pool,
        Event {
            actor_kind: "user",
            actor_id: &user.id.to_string(),
            action: "import.preview",
            target: Some(("import", &id.to_string())),
            details: json!({
                "source": source_id,
                "site_id": site,
                "input": shown,
                "hosts": hosts,
                "exact": counts.exact,
                "approximated": counts.approximated,
                "not_movable": counts.not_movable,
            }),
        },
    )
    .await?;
    tracing::info!(user = %user.id, import = %id, source = source_id, items = planned.items.len(), "import previewed");
    let mut conn = state.pool.acquire().await?;
    let run = store::get(&mut conn, id, false)
        .await?
        .ok_or(ApiError::NotFound)?;
    Ok((StatusCode::CREATED, Json(view(&state, run, true).await?)))
}

/// Whether `user` manages the tags of the customer of `site`, and so may
/// make the tags an import brings (ADR-0240).
async fn makes_tags(state: &ApiState, user: &CurrentUser, site: Uuid) -> Result<bool, ApiError> {
    let customer: Option<Uuid> = sqlx::query_scalar("SELECT customer_id FROM sites WHERE id = $1")
        .bind(site)
        .fetch_optional(&state.pool)
        .await?;
    Ok(customer.is_some_and(|c| super::tags::manages(user, Some(c))))
}

fn read_error(error: ReadError) -> ApiError {
    ApiError::Invalid(error.to_string())
}

/// The run `id`, if the user administers its site.
async fn run_for(state: &ApiState, user: &CurrentUser, id: &str) -> Result<Run, ApiError> {
    let id = parse_id(id)?;
    let mut conn = state.pool.acquire().await?;
    let run = store::get(&mut conn, id, false)
        .await?
        .ok_or(ApiError::NotFound)?;
    if !user.sites_with(Role::Administrator).contains(run.site_id) {
        return Err(ApiError::NotFound);
    }
    Ok(run)
}

/// `GET /api/imports`: the latest imports of the sites the user
/// administers.
pub async fn list(
    State(state): State<ApiState>,
    user: CurrentUser,
) -> Result<Json<RunList>, ApiError> {
    if !user.is_administrator() {
        return Err(ApiError::Forbidden);
    }
    let (all, sites) = user.sites_with(Role::Administrator).bind();
    let runs = store::list(&state.pool, all, &sites).await?;
    let mut imports = Vec::with_capacity(runs.len());
    for run in runs {
        imports.push(view(&state, run, false).await?);
    }
    Ok(Json(RunList { imports }))
}

/// `GET /api/imports/{id}`: one import with its items.
pub async fn detail(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<RunView>, ApiError> {
    let run = run_for(&state, &user, &id).await?;
    Ok(Json(view(&state, run, true).await?))
}

/// `POST /api/imports/{id}/confirm`: creates what the preview planned,
/// but what `skip` names.
pub async fn confirm(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
    request: axum::body::Bytes,
) -> Result<Json<RunView>, ApiError> {
    let run = run_for(&state, &user, &id).await?;
    // The body may be left out: nothing is skipped.
    let request: ConfirmRequest = if request.iter().all(u8::is_ascii_whitespace) {
        ConfirmRequest::default()
    } else {
        serde_json::from_slice(&request).map_err(|e| ApiError::Invalid(e.to_string()))?
    };
    let skip: HashSet<String> = request.skip.into_iter().collect();
    let administered = user.sites_with(Role::Administrator);
    let make_tags = makes_tags(&state, &user, run.site_id).await?;
    let modifiable = user.modifiable_customers();
    let (run, outcome) = store::confirm(
        &state.pool,
        run.id,
        &skip,
        user.id,
        !is_global_admin(&user),
        make_tags,
        Timestamp::now(),
        |site| administered.contains(site),
        |customer| modifiable.contains(customer),
    )
    .await?;
    tracing::info!(user = %user.id, import = %run.id, created = ?outcome.created, failed = outcome.failed.len(), "import confirmed");
    Ok(Json(view(&state, run, true).await?))
}

/// `POST /api/imports/{id}/undo`: removes what the import created.
pub async fn undo(
    State(state): State<ApiState>,
    user: CurrentUser,
    Path(id): Path<String>,
) -> Result<Json<RunView>, ApiError> {
    let run = run_for(&state, &user, &id).await?;
    let (all, sites) = user.sites_with(Role::Administrator).bind();
    let customers = user.modifiable_customers();
    let (run, outcome) = store::undo(&state.pool, run.id, user.id, all, &sites, &customers).await?;
    tracing::info!(user = %user.id, import = %run.id, removed = ?outcome.removed, "import undone");
    Ok(Json(view(&state, run, true).await?))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info() -> SourceInfo {
        source::source("zabbix").unwrap().info()
    }

    fn request(
        files: Vec<FileRequest>,
        connection: Option<BTreeMap<String, String>>,
    ) -> PreviewRequest {
        PreviewRequest {
            source: "zabbix".into(),
            site_id: None,
            files,
            connection,
            time_zone: None,
        }
    }

    fn file(name: &str) -> FileRequest {
        FileRequest {
            name: name.into(),
            content: "x".into(),
            base64: false,
            gzip: false,
        }
    }

    #[test]
    fn clip_cuts_between_characters() {
        assert_eq!(clip("abc", 3), "abc");
        assert_eq!(clip("abcd", 3), "abc");
        // Two-byte characters: a cut by bytes would split one.
        assert_eq!(clip("ééééé", 3), "ééé");
        assert_eq!(clip("", 3), "");
    }

    #[test]
    fn a_long_file_name_is_refused() {
        let long = "a".repeat(MAX_FILE_NAME + 1);
        assert!(input_of(request(vec![file(&long)], None), &info()).is_err());
        let fits = "é".repeat(MAX_FILE_NAME);
        assert!(input_of(request(vec![file(&fits)], None), &info()).is_ok());
    }

    #[test]
    fn what_a_run_shows_of_its_input_is_bounded() {
        let files: Vec<FileRequest> = (0..64)
            .map(|i| file(&format!("{i}{}", "n".repeat(MAX_FILE_NAME - 2))))
            .collect();
        let (_, shown) = input_of(request(files, None), &info()).unwrap();
        assert_eq!(shown.chars().count(), MAX_SHOWN);
        let url = format!(
            "https://zabbix.example.com/{}?token=secret",
            "p".repeat(5000)
        );
        let fields = BTreeMap::from([("url".to_owned(), url)]);
        let (_, shown) = input_of(request(vec![], Some(fields)), &info()).unwrap();
        assert_eq!(shown.chars().count(), MAX_SHOWN);
        assert!(!shown.contains("secret"));
    }

    /// `bytes` as the web interface sends a large file.
    fn compressed(bytes: &[u8]) -> FileRequest {
        use std::io::Write;
        let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        gzip.write_all(bytes).unwrap();
        FileRequest {
            name: "a.dat".into(),
            content: base64::engine::general_purpose::STANDARD.encode(gzip.finish().unwrap()),
            base64: true,
            gzip: true,
        }
    }

    #[test]
    fn a_compressed_file_is_read_up_to_the_limit() {
        let info = SourceInfo {
            max_bytes: 1000,
            ..info()
        };
        let read = |files| input_of(request(files, None), &info);
        let (input, _) = read(vec![compressed(&[b'x'; 1000])]).unwrap();
        let Input::Files(files) = input else {
            panic!("files were sent")
        };
        assert_eq!(files[0].content, [b'x'; 1000]);
        // Past the limit, alone or together with another file.
        assert!(read(vec![compressed(&[b'x'; 1001])]).is_err());
        assert!(read(vec![compressed(&[b'x'; 600]), compressed(&[b'x'; 600])]).is_err());
    }

    #[test]
    fn gzip_content_must_be_gzip_in_base64() {
        let read = |file| input_of(request(vec![file], None), &info());
        let mut cut = compressed(b"some text");
        cut.content.truncate(12);
        assert!(read(cut).is_err());
        let mut raw = compressed(b"some text");
        raw.base64 = false;
        assert!(read(raw).is_err());
    }
}
