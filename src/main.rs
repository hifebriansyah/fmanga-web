mod scrapers;

use axum::{
    extract::{Path, Query, State},
    http::{header, StatusCode},
    response::{Html, IntoResponse, Response},
    routing::{delete, get, post},
    Json, Router,
};
use reqwest::Client;
use scrapers::{all_sources, fetch_chapters, fetch_detail, fetch_pages, hot_listings, search, ScrapedManga};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::{Path as FsPath, PathBuf},
    sync::Arc,
};
use tokio::sync::{Mutex, Notify};

const DATA_DIR: &str = "/home/mf/fmanga/data";
const COVERS_DIR: &str = "/home/mf/fmanga/data/covers";
const PAGES_DIR: &str = "/home/mf/fmanga/data/pages";
const DOWNLOADS_DIR: &str = "/home/mf/fmanga/downloads";
const STATE_PATH: &str = "/home/mf/fmanga/data/state.json";

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Manga {
    id: i64,
    #[serde(rename = "sourceId")]
    source_id: i64,
    key: String,
    title: String,
    #[serde(default)]
    cover: String,
    #[serde(default)]
    authors: Vec<String>,
    #[serde(default)]
    description: String,
    #[serde(default)]
    status: String,
    #[serde(default)]
    tags: Vec<String>,
    #[serde(rename = "inLibrary", default)]
    in_library: bool,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
struct Chapter {
    id: i64,
    #[serde(rename = "mangaId")]
    manga_id: i64,
    key: String,
    title: Option<String>,
    chapter_number: f64,
    #[serde(default)]
    date_uploaded: i64,
    #[serde(default)]
    url: String,
    #[serde(rename = "isDownloaded", default)]
    is_downloaded: bool,
    #[serde(rename = "pageCount", default)]
    page_count: i64,
}

#[derive(Default, Serialize, Deserialize)]
struct DbState {
    #[serde(rename = "nextMangaId")]
    next_manga_id: i64,
    #[serde(rename = "nextChapterId")]
    next_chapter_id: i64,
    mangas: HashMap<String, Manga>,
    chapters: HashMap<String, Chapter>,
    #[serde(rename = "mangaChapters")]
    manga_chapters: HashMap<String, Vec<i64>>,
}

struct AppState {
    db: Mutex<DbState>,
    dl_queue: Mutex<VecDeque<i64>>,
    dl_notify: Notify,
    client: Client,
}

fn load_state() -> DbState {
    if let Ok(raw) = fs::read_to_string(STATE_PATH) {
        if let Ok(st) = serde_json::from_str::<DbState>(&raw) {
            return st;
        }
    }
    DbState {
        next_manga_id: 100,
        next_chapter_id: 20000,
        ..Default::default()
    }
}

fn save_state(st: &DbState) {
    let _ = fs::create_dir_all(DATA_DIR);
    let tmp = format!("{}.tmp", STATE_PATH);
    if let Ok(data) = serde_json::to_vec(st) {
        if fs::write(&tmp, data).is_ok() {
            let _ = fs::rename(&tmp, STATE_PATH);
        }
    }
}

fn hash_key(s: &str) -> String {
    let mut h: u64 = 14695981039346656037;
    for b in s.as_bytes() {
        h ^= *b as u64;
        h = h.wrapping_mul(1099511628211);
    }
    format!("{:016x}", h)
}

fn detect_mime(data: &[u8]) -> &'static str {
    if data.starts_with(&[0x89, 0x50, 0x4E, 0x47]) {
        "image/png"
    } else if data.starts_with(b"RIFF") && data.len() > 12 && &data[8..12] == b"WEBP" {
        "image/webp"
    } else {
        "image/jpeg"
    }
}

fn upsert_manga_locked(st: &mut DbState, sm: &ScrapedManga) -> Manga {
    for m in st.mangas.values_mut() {
        if m.source_id == sm.source_id && m.key == sm.key {
            if !sm.title.is_empty() { m.title = sm.title.clone(); }
            if !sm.cover.is_empty() { m.cover = sm.cover.clone(); }
            if !sm.authors.is_empty() { m.authors = sm.authors.clone(); }
            if !sm.description.is_empty() { m.description = sm.description.clone(); }
            if !sm.status.is_empty() && sm.status != "Unknown" { m.status = sm.status.clone(); }
            if !sm.tags.is_empty() { m.tags = sm.tags.clone(); }
            return m.clone();
        }
    }
    if st.next_manga_id <= 0 { st.next_manga_id = 100; }
    let id = st.next_manga_id;
    st.next_manga_id += 1;
    let m = Manga {
        id,
        source_id: sm.source_id,
        key: sm.key.clone(),
        title: sm.title.clone(),
        cover: sm.cover.clone(),
        authors: sm.authors.clone(),
        description: sm.description.clone(),
        status: if sm.status.is_empty() { "Unknown".to_string() } else { sm.status.clone() },
        tags: sm.tags.clone(),
        in_library: false,
    };
    st.mangas.insert(id.to_string(), m.clone());
    m
}

fn manga_to_json(m: &Manga, ch_count: usize) -> Value {
    json!({
        "id": m.id,
        "sourceId": m.source_id,
        "key": m.key,
        "title": m.title,
        "cover": m.cover,
        "authors": m.authors,
        "description": m.description,
        "status": m.status,
        "tags": m.tags,
        "chapterCount": ch_count,
        "inLibrary": m.in_library,
    })
}

async fn download_and_cache_image(client: &Client, url: &str, dest: &FsPath) -> Result<Vec<u8>, String> {
    if let Ok(bytes) = fs::read(dest) {
        if !bytes.is_empty() {
            return Ok(bytes);
        }
    }
    if url.is_empty() {
        return Err("empty url".to_string());
    }
    let resp = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0")
        .header("Referer", "https://weebcentral.com/")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    let bytes = resp.bytes().await.map_err(|e| e.to_string())?.to_vec();
    if bytes.is_empty() {
        return Err("empty body".to_string());
    }
    if let Some(parent) = dest.parent() {
        let _ = fs::create_dir_all(parent);
    }
    let _ = fs::write(dest, &bytes);
    Ok(bytes)
}

async fn ensure_offline_manga_cached(state: Arc<AppState>, manga_id: i64) {
    let (m, need_detail, has_chapters) = {
        let st = state.db.lock().await;
        let Some(m) = st.mangas.get(&manga_id.to_string()).cloned() else { return; };
        let need_detail = m.description.is_empty() || m.authors.is_empty();
        let has_chapters = st.manga_chapters.get(&manga_id.to_string()).map(|v| !v.is_empty()).unwrap_or(false);
        (m, need_detail, has_chapters)
    };
    let cov_path = PathBuf::from(COVERS_DIR).join(manga_id.to_string());
    if !cov_path.exists() && !m.cover.is_empty() {
        let _ = download_and_cache_image(&state.client, &m.cover, &cov_path).await;
    }
    if need_detail {
        if let Ok(det) = fetch_detail(&state.client, m.source_id, &m.key).await {
            let mut st = state.db.lock().await;
            if let Some(cur) = st.mangas.get_mut(&manga_id.to_string()) {
                if cur.description.is_empty() && !det.description.is_empty() { cur.description = det.description; }
                if cur.authors.is_empty() && !det.authors.is_empty() { cur.authors = det.authors; }
                if cur.cover.is_empty() && !det.cover.is_empty() { cur.cover = det.cover.clone(); }
                save_state(&st);
            }
        }
    }
    if !has_chapters {
        let _ = refresh_chapters_internal(&state, manga_id, true).await;
    }
}

async fn refresh_chapters_internal(state: &Arc<AppState>, manga_id: i64, force_refresh: bool) -> Result<Vec<Chapter>, String> {
    let (m, cached_ids) = {
        let st = state.db.lock().await;
        let m = st.mangas.get(&manga_id.to_string()).cloned().ok_or("manga not found")?;
        let ids = st.manga_chapters.get(&manga_id.to_string()).cloned().unwrap_or_default();
        (m, ids)
    };
    if !force_refresh && !cached_ids.is_empty() {
        let st = state.db.lock().await;
        let mut out: Vec<Chapter> = cached_ids.iter().filter_map(|id| st.chapters.get(&id.to_string()).cloned()).collect();
        out.sort_by(|a, b| b.chapter_number.partial_cmp(&a.chapter_number).unwrap_or(std::cmp::Ordering::Equal));
        return Ok(out);
    }

    match fetch_chapters(&state.client, m.source_id, &m.key).await {
        Ok(scraped) if !scraped.is_empty() => {
            let mut st = state.db.lock().await;
            let mut existing_by_key: HashMap<String, i64> = HashMap::new();
            if let Some(ids) = st.manga_chapters.get(&manga_id.to_string()) {
                for id in ids {
                    if let Some(ch) = st.chapters.get(&id.to_string()) {
                        existing_by_key.insert(ch.key.clone(), *id);
                    }
                }
            }
            let mut new_ids = Vec::new();
            for sc in scraped {
                if let Some(&cid) = existing_by_key.get(&sc.key) {
                    if let Some(ch) = st.chapters.get_mut(&cid.to_string()) {
                        if ch.title.is_none() { ch.title = sc.title; }
                        if ch.chapter_number == 0.0 { ch.chapter_number = sc.chapter_number; }
                        if ch.url.is_empty() { ch.url = sc.url; }
                    }
                    new_ids.push(cid);
                } else {
                    if st.next_chapter_id <= 0 { st.next_chapter_id = 20000; }
                    let cid = st.next_chapter_id;
                    st.next_chapter_id += 1;
                    let ch = Chapter {
                        id: cid,
                        manga_id,
                        key: sc.key,
                        title: sc.title,
                        chapter_number: sc.chapter_number,
                        date_uploaded: sc.date_uploaded,
                        url: sc.url,
                        is_downloaded: false,
                        page_count: 0,
                    };
                    st.chapters.insert(cid.to_string(), ch);
                    new_ids.push(cid);
                }
            }
            st.manga_chapters.insert(manga_id.to_string(), new_ids.clone());
            save_state(&st);
            let mut out: Vec<Chapter> = new_ids.iter().filter_map(|id| st.chapters.get(&id.to_string()).cloned()).collect();
            out.sort_by(|a, b| b.chapter_number.partial_cmp(&a.chapter_number).unwrap_or(std::cmp::Ordering::Equal));
            Ok(out)
        }
        _ => {
            // Offline / upstream failed: return cached chapters
            let st = state.db.lock().await;
            let mut out: Vec<Chapter> = cached_ids.iter().filter_map(|id| st.chapters.get(&id.to_string()).cloned()).collect();
            out.sort_by(|a, b| b.chapter_number.partial_cmp(&a.chapter_number).unwrap_or(std::cmp::Ordering::Equal));
            Ok(out)
        }
    }
}

async fn get_sources() -> Json<Vec<Value>> {
    Json(all_sources())
}

async fn get_library(State(state): State<Arc<AppState>>) -> Json<Value> {
    let entries: Vec<Value> = {
        let st = state.db.lock().await;
        let mut list: Vec<&Manga> = st.mangas.values().filter(|m| m.in_library).collect();
        list.sort_by(|a, b| b.id.cmp(&a.id));
        list.into_iter()
            .map(|m| {
                let cnt = st.manga_chapters.get(&m.id.to_string()).map(|v| v.len()).unwrap_or(0);
                manga_to_json(m, cnt)
            })
            .collect()
    };
    let st_clone = state.clone();
    tokio::spawn(async move {
        let ids: Vec<i64> = {
            let st = st_clone.db.lock().await;
            st.mangas.values().filter(|m| m.in_library).map(|m| m.id).collect()
        };
        for id in ids {
            ensure_offline_manga_cached(st_clone.clone(), id).await;
        }
    });
    Json(json!({ "entries": entries }))
}

#[derive(Deserialize)]
struct AddLibReq {
    #[serde(rename = "mangaId")]
    manga_id: i64,
}

async fn add_library(State(state): State<Arc<AppState>>, Json(req): Json<AddLibReq>) -> StatusCode {
    {
        let mut st = state.db.lock().await;
        if let Some(m) = st.mangas.get_mut(&req.manga_id.to_string()) {
            m.in_library = true;
            save_state(&st);
        } else {
            return StatusCode::NOT_FOUND;
        }
    }
    let st_clone = state.clone();
    tokio::spawn(async move {
        ensure_offline_manga_cached(st_clone, req.manga_id).await;
    });
    StatusCode::OK
}

async fn remove_library(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> StatusCode {
    let mut st = state.db.lock().await;
    if let Some(m) = st.mangas.get_mut(&id.to_string()) {
        m.in_library = false;
        save_state(&st);
    }
    StatusCode::OK
}

#[derive(Deserialize)]
struct HotQuery {
    page: Option<i64>,
}

async fn get_hot(
    State(state): State<Arc<AppState>>,
    Path(source_id): Path<i64>,
    Query(q): Query<HotQuery>,
) -> Json<Value> {
    let page = q.page.unwrap_or(1);
    let cache_file = PathBuf::from(DATA_DIR).join(format!("hot_{}_{}.json", source_id, page));
    match hot_listings(&state.client, source_id, page).await {
        Ok(items) if !items.is_empty() => {
            let mut ids = Vec::new();
            let mut to_enrich = Vec::new();
            {
                let mut st = state.db.lock().await;
                for sm in &items {
                    let mg = upsert_manga_locked(&mut st, sm);
                    ids.push(mg.id);
                    if mg.authors.is_empty() || mg.status == "Unknown" {
                        to_enrich.push((mg.id, mg.source_id, mg.key.clone()));
                    }
                }
                save_state(&st);
            }
            if !to_enrich.is_empty() {
                let mut handles = Vec::new();
                for (mid, sid, key) in to_enrich {
                    let cli = state.client.clone();
                    handles.push(tokio::spawn(async move {
                        let res = tokio::time::timeout(
                            std::time::Duration::from_secs(4),
                            fetch_detail(&cli, sid, &key),
                        ).await;
                        (mid, res.ok().and_then(|r| r.ok()))
                    }));
                }
                let mut enriched = Vec::new();
                for h in handles {
                    if let Ok((mid, Some(det))) = h.await {
                        enriched.push((mid, det));
                    }
                }
                if !enriched.is_empty() {
                    let mut st = state.db.lock().await;
                    for (mid, det) in enriched {
                        if let Some(cur) = st.mangas.get_mut(&mid.to_string()) {
                            if cur.authors.is_empty() && !det.authors.is_empty() { cur.authors = det.authors; }
                            if cur.description.is_empty() && !det.description.is_empty() { cur.description = det.description; }
                            if (cur.status.is_empty() || cur.status == "Unknown") && !det.status.is_empty() && det.status != "Unknown" {
                                cur.status = det.status;
                            }
                        }
                    }
                    save_state(&st);
                }
            }
            let st = state.db.lock().await;
            let entries: Vec<Value> = ids
                .iter()
                .filter_map(|id| st.mangas.get(&id.to_string()))
                .map(|mg| {
                    let cnt = st.manga_chapters.get(&mg.id.to_string()).map(|v| v.len()).unwrap_or(0);
                    manga_to_json(mg, cnt)
                })
                .collect();
            let out = json!({ "entries": entries, "hasNextPage": false });
            if let Ok(bytes) = serde_json::to_vec(&out) {
                let _ = fs::write(&cache_file, bytes);
            }
            Json(out)
        }
        _ => {
            if let Ok(raw) = fs::read_to_string(&cache_file) {
                if let Ok(v) = serde_json::from_str::<Value>(&raw) {
                    return Json(v);
                }
            }
            Json(json!({ "entries": [], "hasNextPage": false }))
        }
    }
}

#[derive(Deserialize)]
struct SearchReq {
    query: Option<String>,
    page: Option<i64>,
}

async fn post_search(
    State(state): State<Arc<AppState>>,
    Path(source_id): Path<i64>,
    Json(req): Json<SearchReq>,
) -> Json<Value> {
    let q = req.query.unwrap_or_default();
    let page = req.page.unwrap_or(1);
    match search(&state.client, source_id, &q, page).await {
        Ok(items) => {
            let mut st = state.db.lock().await;
            let entries: Vec<Value> = items
                .iter()
                .map(|sm| {
                    let m = upsert_manga_locked(&mut st, sm);
                    manga_to_json(&m, 0)
                })
                .collect();
            save_state(&st);
            Json(json!({ "entries": entries, "hasNextPage": entries.len() >= 24 }))
        }
        Err(_) => Json(json!({ "entries": [], "hasNextPage": false })),
    }
}

#[derive(Deserialize)]
struct ImgQuery {
    url: Option<String>,
}

async fn get_source_image(
    State(state): State<Arc<AppState>>,
    Path(_source_id): Path<i64>,
    Query(q): Query<ImgQuery>,
) -> Response {
    let u = q.url.unwrap_or_default();
    if u.is_empty() {
        return StatusCode::NOT_FOUND.into_response();
    }
    let dest = PathBuf::from(COVERS_DIR).join(format!("src_{}", hash_key(&u)));
    match download_and_cache_image(&state.client, &u, &dest).await {
        Ok(bytes) => {
            let mime = detect_mime(&bytes);
            ([(header::CONTENT_TYPE, mime)], bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct UpsertMangaReq {
    #[serde(rename = "sourceId")]
    source_id: i64,
    #[serde(rename = "mangaKey")]
    manga_key: Option<String>,
    key: Option<String>,
    title: Option<String>,
    cover: Option<String>,
}

async fn post_manga(State(state): State<Arc<AppState>>, Json(req): Json<UpsertMangaReq>) -> Response {
    let key = req.manga_key.or(req.key).unwrap_or_default();
    if key.is_empty() {
        return StatusCode::BAD_REQUEST.into_response();
    }
    let sm = ScrapedManga {
        source_id: req.source_id,
        key: key.clone(),
        title: req.title.unwrap_or_default(),
        cover: req.cover.unwrap_or_default(),
        authors: vec![],
        description: String::new(),
        status: "Unknown".to_string(),
        tags: vec![],
    };
    let m = {
        let mut st = state.db.lock().await;
        let m = upsert_manga_locked(&mut st, &sm);
        save_state(&st);
        m
    };
    let st_clone = state.clone();
    let mid = m.id;
    tokio::spawn(async move {
        ensure_offline_manga_cached(st_clone, mid).await;
    });
    Json(manga_to_json(&m, 0)).into_response()
}

async fn get_manga(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let (m, cnt) = {
        let st = state.db.lock().await;
        match st.mangas.get(&id.to_string()) {
            Some(m) => {
                let cnt = st.manga_chapters.get(&id.to_string()).map(|v| v.len()).unwrap_or(0);
                (m.clone(), cnt)
            }
            None => return StatusCode::NOT_FOUND.into_response(),
        }
    };
    if m.description.is_empty() || m.authors.is_empty() {
        if let Ok(det) = fetch_detail(&state.client, m.source_id, &m.key).await {
            let mut st = state.db.lock().await;
            if let Some(cur) = st.mangas.get_mut(&id.to_string()) {
                if cur.description.is_empty() && !det.description.is_empty() { cur.description = det.description; }
                if cur.authors.is_empty() && !det.authors.is_empty() { cur.authors = det.authors; }
                if cur.cover.is_empty() && !det.cover.is_empty() { cur.cover = det.cover; }
                let updated = cur.clone();
                save_state(&st);
                return Json(manga_to_json(&updated, cnt)).into_response();
            }
        }
    }
    Json(manga_to_json(&m, cnt)).into_response()
}

async fn get_manga_cover(State(state): State<Arc<AppState>>, Path(id): Path<i64>) -> Response {
    let dest = PathBuf::from(COVERS_DIR).join(id.to_string());
    if let Ok(bytes) = fs::read(&dest) {
        if !bytes.is_empty() {
            let mime = detect_mime(&bytes);
            return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        }
    }
    let cover_url = {
        let st = state.db.lock().await;
        st.mangas.get(&id.to_string()).map(|m| m.cover.clone()).unwrap_or_default()
    };
    match download_and_cache_image(&state.client, &cover_url, &dest).await {
        Ok(bytes) => {
            let mime = detect_mime(&bytes);
            ([(header::CONTENT_TYPE, mime)], bytes).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct ChapQuery {
    refresh: Option<bool>,
}

async fn get_chapters(
    State(state): State<Arc<AppState>>,
    Path(id): Path<i64>,
    Query(q): Query<ChapQuery>,
) -> Response {
    match refresh_chapters_internal(&state, id, q.refresh.unwrap_or(false)).await {
        Ok(chs) => Json(chs).into_response(),
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

#[derive(Deserialize)]
struct QueueDlReq {
    #[serde(rename = "chapterIds")]
    chapter_ids: Vec<i64>,
}

async fn get_downloads(State(state): State<Arc<AppState>>) -> Json<Value> {
    let q: Vec<i64> = state.dl_queue.lock().await.iter().copied().collect();
    let st = state.db.lock().await;
    let queued: Vec<Value> = q.iter().filter_map(|cid| {
        st.chapters.get(&cid.to_string()).map(|c| {
            let title = st.mangas.get(&c.manga_id.to_string()).map(|m| m.title.clone()).unwrap_or_default();
            json!({"chapterId": c.id, "mangaId": c.manga_id, "mangaTitle": title, "chapterNumber": c.chapter_number})
        })
    }).collect();
    let mut dl_chapters: Vec<&Chapter> = st.chapters.values().filter(|c| c.is_downloaded).collect();
    dl_chapters.sort_by(|a, b| b.id.cmp(&a.id));
    let downloaded: Vec<Value> = dl_chapters.into_iter().take(200).map(|c| {
        let title = st.mangas.get(&c.manga_id.to_string()).map(|m| m.title.clone()).unwrap_or_default();
        json!({"chapterId": c.id, "mangaId": c.manga_id, "mangaTitle": title, "chapterNumber": c.chapter_number, "pageCount": c.page_count})
    }).collect();
    Json(json!({"queued": queued, "downloaded": downloaded}))
}

async fn queue_downloads(State(state): State<Arc<AppState>>, Json(req): Json<QueueDlReq>) -> StatusCode {
    {
        let mut q = state.dl_queue.lock().await;
        for cid in req.chapter_ids {
            if !q.contains(&cid) {
                q.push_back(cid);
            }
        }
    }
    state.dl_notify.notify_one();
    StatusCode::OK
}

async fn start_downloads(State(state): State<Arc<AppState>>) -> StatusCode {
    state.dl_notify.notify_one();
    StatusCode::OK
}

async fn load_or_fetch_pages(state: &Arc<AppState>, chap_id: i64) -> Result<Vec<String>, String> {
    let meta_path = PathBuf::from(PAGES_DIR).join(format!("{}.json", chap_id));
    if let Ok(raw) = fs::read_to_string(&meta_path) {
        if let Ok(urls) = serde_json::from_str::<Vec<String>>(&raw) {
            if !urls.is_empty() {
                return Ok(urls);
            }
        }
    }
    let (source_id, chap_key) = {
        let st = state.db.lock().await;
        let ch = st.chapters.get(&chap_id.to_string()).ok_or("chapter not found")?;
        let m = st.mangas.get(&ch.manga_id.to_string()).ok_or("manga not found")?;
        (m.source_id, ch.key.clone())
    };
    let urls = fetch_pages(&state.client, source_id, &chap_key).await?;
    if !urls.is_empty() {
        let _ = fs::create_dir_all(PAGES_DIR);
        if let Ok(data) = serde_json::to_vec(&urls) {
            let _ = fs::write(&meta_path, data);
        }
    }
    Ok(urls)
}

async fn get_chapter_pages(State(state): State<Arc<AppState>>, Path(chap_id): Path<i64>) -> Response {
    let dl_dir = PathBuf::from(DOWNLOADS_DIR).join(format!("ch_{}", chap_id));
    if dl_dir.is_dir() {
        if let Ok(entries) = fs::read_dir(&dl_dir) {
            let mut count = 0usize;
            for e in entries.flatten() {
                if e.path().is_file() {
                    count += 1;
                }
            }
            if count > 0 {
                let pages: Vec<Value> = (0..count).map(|i| json!({ "index": i })).collect();
                return Json(pages).into_response();
            }
        }
    }
    match load_or_fetch_pages(&state, chap_id).await {
        Ok(urls) => {
            let pages: Vec<Value> = (0..urls.len()).map(|i| json!({ "index": i })).collect();
            Json(pages).into_response()
        }
        Err(_) => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn get_chapter_page(
    State(state): State<Arc<AppState>>,
    Path((chap_id, idx)): Path<(i64, usize)>,
) -> Response {
    let local_file = PathBuf::from(DOWNLOADS_DIR).join(format!("ch_{}", chap_id)).join(format!("{:03}", idx));
    if let Ok(bytes) = fs::read(&local_file) {
        if !bytes.is_empty() {
            let mime = detect_mime(&bytes);
            return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        }
    }
    let cache_file = PathBuf::from(PAGES_DIR).join(format!("img_{}_{}", chap_id, idx));
    if let Ok(bytes) = fs::read(&cache_file) {
        if !bytes.is_empty() {
            let mime = detect_mime(&bytes);
            return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
        }
    }
    if let Ok(urls) = load_or_fetch_pages(&state, chap_id).await {
        if let Some(u) = urls.get(idx) {
            if let Ok(bytes) = download_and_cache_image(&state.client, u, &cache_file).await {
                let mime = detect_mime(&bytes);
                return ([(header::CONTENT_TYPE, mime)], bytes).into_response();
            }
        }
    }
    StatusCode::NOT_FOUND.into_response()
}

async fn download_worker(state: Arc<AppState>) {
    loop {
        let next_cid = {
            let mut q = state.dl_queue.lock().await;
            q.pop_front()
        };
        let Some(cid) = next_cid else {
            state.dl_notify.notified().await;
            continue;
        };
        if let Ok(urls) = load_or_fetch_pages(&state, cid).await {
            if !urls.is_empty() {
                let dl_dir = PathBuf::from(DOWNLOADS_DIR).join(format!("ch_{}", cid));
                let _ = fs::create_dir_all(&dl_dir);
                let mut ok_count = 0usize;
                for (i, u) in urls.iter().enumerate() {
                    let dest = dl_dir.join(format!("{:03}", i));
                    if download_and_cache_image(&state.client, u, &dest).await.is_ok() {
                        ok_count += 1;
                    }
                }
                if ok_count == urls.len() {
                    let mut st = state.db.lock().await;
                    let manga_id = if let Some(ch) = st.chapters.get_mut(&cid.to_string()) {
                        ch.is_downloaded = true;
                        ch.page_count = ok_count as i64;
                        Some(ch.manga_id)
                    } else {
                        None
                    };
                    save_state(&st);
                    drop(st);
                    if let Some(mid) = manga_id {
                        ensure_offline_manga_cached(state.clone(), mid).await;
                    }
                }
            }
        }
    }
}

async fn auto_download_loop(state: Arc<AppState>) {
    tokio::time::sleep(std::time::Duration::from_secs(15)).await;
    loop {
        let lib_ids: Vec<i64> = {
            let st = state.db.lock().await;
            st.mangas.values().filter(|m| m.in_library).map(|m| m.id).collect()
        };
        for mid in lib_ids {
            if let Ok(chs) = refresh_chapters_internal(&state, mid, true).await {
                let mut to_dl = Vec::new();
                for ch in chs.iter().take(5) {
                    if !ch.is_downloaded {
                        to_dl.push(ch.id);
                    }
                }
                if !to_dl.is_empty() {
                    let mut q = state.dl_queue.lock().await;
                    for cid in to_dl {
                        if !q.contains(&cid) {
                            q.push_back(cid);
                        }
                    }
                    state.dl_notify.notify_one();
                }
            }
        }
        tokio::time::sleep(std::time::Duration::from_secs(30 * 60)).await;
    }
}


const INDEX_HTML: &str = include_str!("../index.html");
const LOGO_PNG: &[u8] = include_bytes!("../logo.png");

async fn serve_index() -> Html<&'static str> {
    Html(INDEX_HTML)
}

async fn serve_logo() -> Response {
    ([(header::CONTENT_TYPE, "image/png")], LOGO_PNG).into_response()
}


async fn get_disk() -> Json<Value> {
    let out = std::process::Command::new("df")
        .args(["-B1", "/home/mf/fmanga"])
        .output();
    if let Ok(o) = out {
        let txt = String::from_utf8_lossy(&o.stdout);
        if let Some(line) = txt.lines().nth(1) {
            let cols: Vec<&str> = line.split_whitespace().collect();
            if cols.len() >= 4 {
                let total: u64 = cols[1].parse().unwrap_or(0);
                let avail: u64 = cols[3].parse().unwrap_or(0);
                let pct: u64 = if total > 0 { (avail * 100) / total } else { 0 };
                return Json(json!({
                    "totalBytes": total,
                    "freeBytes": avail,
                    "freePercent": pct
                }));
            }
        }
    }
    Json(json!({"totalBytes": 0, "freeBytes": 0, "freePercent": 0}))
}

#[tokio::main]
async fn main() {
    let _ = fs::create_dir_all(COVERS_DIR);
    let _ = fs::create_dir_all(PAGES_DIR);
    let _ = fs::create_dir_all(DOWNLOADS_DIR);

    let port = std::env::var("FMANGA_PORT").unwrap_or_else(|_| "3000".to_string());
    let client = Client::builder()
        .timeout(std::time::Duration::from_secs(20))
        .build()
        .unwrap();

    let state = Arc::new(AppState {
        db: Mutex::new(load_state()),
        dl_queue: Mutex::new(VecDeque::new()),
        dl_notify: Notify::new(),
        client,
    });

    tokio::spawn(download_worker(state.clone()));
    tokio::spawn(auto_download_loop(state.clone()));

    let app = Router::new()
        .route("/", get(serve_index))
        .route("/search", get(serve_index))
        .route("/downloads", get(serve_index))
        .route("/manga/:id", get(serve_index))
        .route("/read/:id", get(serve_index))
        .route("/logo.png", get(serve_logo))
        .route("/api/disk", get(get_disk))
        .route("/api/v1/sources", get(get_sources))
        .route("/api/v1/sources/:id/listings/hot", get(get_hot))
        .route("/api/v1/sources/:id/search", post(post_search))
        .route("/api/v1/sources/:id/image", get(get_source_image))
        .route("/api/v1/library", get(get_library).post(add_library))
        .route("/api/v1/library/:id", delete(remove_library))
        .route("/api/v1/manga", post(post_manga))
        .route("/api/v1/manga/:id", get(get_manga))
        .route("/api/v1/manga/:id/cover", get(get_manga_cover))
        .route("/api/v1/manga/:id/chapters", get(get_chapters))
        .route("/api/v1/downloads", get(get_downloads).post(queue_downloads))
        .route("/api/v1/downloads/start", post(start_downloads))
        .route("/api/v1/chapter/:id/pages", get(get_chapter_pages))
        .route("/api/v1/chapter/:id/page/:idx", get(get_chapter_page))
        .with_state(state);

    let addr = format!("0.0.0.0:{}", port);
    println!("fmanga listening on {}", addr);
    let listener = tokio::net::TcpListener::bind(&addr).await.unwrap();
    axum::serve(listener, app).await.unwrap();
}
