use regex::Regex;
use reqwest::Client;
use scraper::{Html, Selector};
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScrapedManga {
    pub source_id: i64,
    pub key: String,
    pub title: String,
    pub cover: String,
    pub authors: Vec<String>,
    pub description: String,
    pub status: String,
    pub tags: Vec<String>,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct ScrapedChapter {
    pub key: String,
    pub title: Option<String>,
    pub chapter_number: f64,
    pub date_uploaded: i64,
    pub url: String,
}

pub fn all_sources() -> Vec<Value> {
    vec![
        json!({"id": 7, "key": "en.weebcentral", "name": "Weeb Central", "baseUrl": "https://weebcentral.com", "contentRating": 1, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 2, "key": "en.asurascans", "name": "Asura Scans", "baseUrl": "https://asuracomic.net", "contentRating": 0, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 3, "key": "en.flamecomics", "name": "Flame Comics", "baseUrl": "https://flamecomics.xyz", "contentRating": 0, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 6, "key": "en.tcbscans", "name": "TCB Scans", "baseUrl": "https://tcbonepiecechapters.com", "contentRating": 0, "enabled": true, "hasHome": false, "languages": ["en"]}),
        json!({"id": 5, "key": "en.mangakakalot", "name": "MangaKakalot", "baseUrl": "https://www.nelomanga.com", "contentRating": 1, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 10, "key": "multi.mangafire", "name": "MangaFire", "baseUrl": "https://mangafire.to", "contentRating": 1, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 11, "key": "multi.mangaplus", "name": "MANGA Plus", "baseUrl": "https://mangaplus.shueisha.co.jp", "contentRating": 0, "enabled": true, "hasHome": true, "languages": ["en"]}),
        json!({"id": 13, "key": "multi.webtoon", "name": "WEBTOON", "baseUrl": "https://www.webtoons.com", "contentRating": 0, "enabled": true, "hasHome": false, "languages": ["en"]}),
    ]
}

fn abs_url(base: &str, href: &str) -> String {
    if href.starts_with("http://") || href.starts_with("https://") {
        href.to_string()
    } else if href.starts_with("//") {
        format!("https:{}", href)
    } else if href.starts_with('/') {
        format!("{}{}", base.trim_end_matches('/'), href)
    } else {
        format!("{}/{}", base.trim_end_matches('/'), href)
    }
}

fn to_key(base: &str, href: &str) -> String {
    let full = abs_url(base, href);
    if let Some(rest) = full.strip_prefix(base.trim_end_matches('/')) {
        if rest.is_empty() { "/".to_string() } else { rest.to_string() }
    } else {
        full
    }
}

fn extract_num(s: &str) -> f64 {
    let re = Regex::new(r"(?i)(?:ch(?:apter)?\.?\s*|#)?(\d+(?:\.\d+)?)").unwrap();
    let mut last = 0.0;
    for cap in re.captures_iter(s) {
        if let Ok(v) = cap[1].parse::<f64>() {
            last = v;
        }
    }
    last
}

async fn get_html(client: &Client, url: &str) -> Result<String, String> {
    let resp = client
        .get(url)
        .header("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/126.0.0.0 Safari/537.36")
        .send()
        .await
        .map_err(|e| e.to_string())?;
    if !resp.status().is_success() {
        return Err(format!("HTTP {}", resp.status()));
    }
    resp.text().await.map_err(|e| e.to_string())
}

// ---------------- Weeb Central (source 7) ----------------
fn wc_ulid(key: &str) -> String {
    let parts: Vec<&str> = key.split('/').filter(|s| !s.is_empty()).collect();
    if parts.len() >= 2 && (parts[0] == "series" || parts[0] == "chapters") {
        parts[1].to_string()
    } else {
        parts.last().copied().unwrap_or("").to_string()
    }
}

pub async fn hot_listings(client: &Client, source_id: i64, _page: i64) -> Result<Vec<ScrapedManga>, String> {
    match source_id {
        7 => {
            let html = get_html(client, "https://weebcentral.com/").await?;
            let doc = Html::parse_document(&html);
            let a_sel = Selector::parse("a[href*='/series/']").unwrap();
            let img_sel = Selector::parse("img").unwrap();
            let mut out = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for a in doc.select(&a_sel) {
                let href = a.value().attr("href").unwrap_or("");
                if !href.contains("/series/") || href.contains("/series/random") {
                    continue;
                }
                let key = to_key("https://weebcentral.com", href);
                let ulid = wc_ulid(&key);
                if ulid.is_empty() || !seen.insert(ulid.clone()) {
                    continue;
                }
                let mut title = a.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
                if title.is_empty() {
                    if let Some(img) = a.select(&img_sel).next() {
                        title = img.value().attr("alt").unwrap_or("").trim().to_string();
                    }
                }
                if title.is_empty() {
                    title = key.split('/').last().unwrap_or("Unknown").replace('-', " ");
                }
                let cover = a
                    .select(&img_sel)
                    .next()
                    .and_then(|i| i.value().attr("src"))
                    .map(|s| abs_url("https://weebcentral.com", s))
                    .unwrap_or_else(|| format!("https://temp.compsci88.com/cover/fallback/{}.jpg", ulid));
                out.push(ScrapedManga {
                    source_id: 7,
                    key,
                    title,
                    cover,
                    authors: vec![],
                    description: String::new(),
                    status: "Unknown".to_string(),
                    tags: vec![],
                });
                if out.len() >= 30 {
                    break;
                }
            }
            Ok(out)
        }
        2 => search(client, 2, "", 1).await,
        3 => search(client, 3, "", 1).await,
        5 => search(client, 5, "", 1).await,
        _ => search(client, source_id, "", 1).await,
    }
}

pub async fn search(client: &Client, source_id: i64, query: &str, page: i64) -> Result<Vec<ScrapedManga>, String> {
    let q = urlencoding::encode(query.trim());
    match source_id {
        7 => {
            let url = format!(
                "https://weebcentral.com/search/data?text={}&sort=Best+Match&order=Descending&official=Any&anime=Any&adult=Any&display_mode=Full+Display&offset={}",
                q,
                (page.max(1) - 1) * 32
            );
            let html = get_html(client, &url).await?;
            let doc = Html::parse_document(&html);
            let art_sel = Selector::parse("article").unwrap();
            let a_sel = Selector::parse("a[href*='/series/']").unwrap();
            let img_sel = Selector::parse("img").unwrap();
            let mut out = Vec::new();
            let mut seen = std::collections::HashSet::new();
            for art in doc.select(&art_sel) {
                let mut href = String::new();
                let mut title = String::new();
                for a in art.select(&a_sel) {
                    let h = a.value().attr("href").unwrap_or("");
                    if h.contains("/series/") {
                        if href.is_empty() {
                            href = h.to_string();
                        }
                        let t = a.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
                        if !t.is_empty() && t.len() > title.len() {
                            title = t;
                        }
                    }
                }
                if href.is_empty() {
                    continue;
                }
                let key = to_key("https://weebcentral.com", &href);
                let ulid = wc_ulid(&key);
                if ulid.is_empty() || !seen.insert(ulid.clone()) {
                    continue;
                }
                let cover = art
                    .select(&img_sel)
                    .next()
                    .and_then(|i| i.value().attr("src"))
                    .map(|s| abs_url("https://weebcentral.com", s))
                    .unwrap_or_else(|| format!("https://temp.compsci88.com/cover/fallback/{}.jpg", ulid));
                if title.is_empty() {
                    title = key.split('/').last().unwrap_or("Unknown").replace('-', " ");
                }
                out.push(ScrapedManga {
                    source_id: 7,
                    key,
                    title,
                    cover,
                    authors: vec![],
                    description: String::new(),
                    status: "Unknown".to_string(),
                    tags: vec![],
                });
            }
            Ok(out)
        }
        2 => {
            let url = format!("https://asuracomic.net/series?page={}&name={}", page.max(1), q);
            generic_anchor_search(client, 2, "https://asuracomic.net", &url, "/series/").await
        }
        3 => {
            let url = if query.trim().is_empty() {
                "https://flamecomics.xyz/".to_string()
            } else {
                format!("https://flamecomics.xyz/?s={}", q)
            };
            generic_anchor_search(client, 3, "https://flamecomics.xyz", &url, "/series/").await
        }
        6 => {
            let html = get_html(client, "https://tcbonepiecechapters.com/projects").await?;
            let ql = query.trim().to_lowercase();
            let items = parse_anchor_cards(&html, 6, "https://tcbonepiecechapters.com", "/mangas/");
            Ok(items
                .into_iter()
                .filter(|m| ql.is_empty() || m.title.to_lowercase().contains(&ql))
                .collect())
        }
        5 => {
            let url = if query.trim().is_empty() {
                format!("https://www.nelomanga.com/manga-list/hot-manga?page={}", page.max(1))
            } else {
                format!("https://www.nelomanga.com/search/story/{}", q.replace("%20", "_"))
            };
            generic_anchor_search(client, 5, "https://www.nelomanga.com", &url, "/manga/").await
        }
        10 => {
            let url = format!("https://mangafire.to/filter?keyword={}&page={}", q, page.max(1));
            generic_anchor_search(client, 10, "https://mangafire.to", &url, "/manga/").await
        }
        13 => {
            let url = format!("https://www.webtoons.com/en/search?keyword={}", q);
            generic_anchor_search(client, 13, "https://www.webtoons.com", &url, "title_no=").await
        }
        _ => Ok(vec![]),
    }
}

async fn generic_anchor_search(
    client: &Client,
    source_id: i64,
    base: &str,
    url: &str,
    href_match: &str,
) -> Result<Vec<ScrapedManga>, String> {
    let html = get_html(client, url).await?;
    Ok(parse_anchor_cards(&html, source_id, base, href_match))
}

fn parse_anchor_cards(html: &str, source_id: i64, base: &str, href_match: &str) -> Vec<ScrapedManga> {
    let doc = Html::parse_document(html);
    let a_sel = Selector::parse("a[href]").unwrap();
    let img_sel = Selector::parse("img").unwrap();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in doc.select(&a_sel) {
        let href = a.value().attr("href").unwrap_or("");
        if !href.contains(href_match) {
            continue;
        }
        let key = to_key(base, href);
        if !seen.insert(key.clone()) {
            continue;
        }
        let mut title = a.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        if title.is_empty() {
            if let Some(img) = a.select(&img_sel).next() {
                title = img.value().attr("alt").unwrap_or("").trim().to_string();
            }
        }
        if title.is_empty() {
            title = key.split('/').last().unwrap_or("Unknown").replace('-', " ");
        }
        let cover = a
            .select(&img_sel)
            .next()
            .and_then(|i| i.value().attr("src").or_else(|| i.value().attr("data-src")))
            .map(|s| abs_url(base, s))
            .unwrap_or_default();
        out.push(ScrapedManga {
            source_id,
            key,
            title,
            cover,
            authors: vec![],
            description: String::new(),
            status: "Unknown".to_string(),
            tags: vec![],
        });
        if out.len() >= 30 {
            break;
        }
    }
    out
}

pub async fn fetch_detail(client: &Client, source_id: i64, key: &str) -> Result<ScrapedManga, String> {
    let base = source_base(source_id);
    let url = abs_url(base, key);
    let html = get_html(client, &url).await?;
    let doc = Html::parse_document(&html);
    let h1_sel = Selector::parse("h1").unwrap();
    let title = doc
        .select(&h1_sel)
        .next()
        .map(|e| e.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();

    let mut cover = String::new();
    let meta_img = Selector::parse("meta[property='og:image']").unwrap();
    if let Some(m) = doc.select(&meta_img).next() {
        cover = m.value().attr("content").unwrap_or("").to_string();
    }
    let meta_desc = Selector::parse("meta[name='description'], meta[property='og:description']").unwrap();
    let description = doc
        .select(&meta_desc)
        .next()
        .and_then(|m| m.value().attr("content"))
        .unwrap_or("")
        .to_string();

    let mut authors = Vec::new();
    if source_id == 7 {
        let auth_sel = Selector::parse("a[href*='author=']").unwrap();
        for a in doc.select(&auth_sel) {
            let t = a.text().collect::<Vec<_>>().join(" ").trim().to_string();
            if !t.is_empty() && !authors.contains(&t) {
                authors.push(t);
            }
        }
    }

    let mut status = "Unknown".to_string();
    if source_id == 7 {
        let st_re = Regex::new(r"(?s)Status:.*?<a[^>]*>([^<]+)<").unwrap();
        if let Some(cap) = st_re.captures(&html) {
            let st_txt = cap[1].trim();
            if !st_txt.is_empty() {
                status = st_txt.to_string();
            }
        }
    }

    Ok(ScrapedManga {
        source_id,
        key: key.to_string(),
        title,
        cover: if cover.is_empty() { String::new() } else { abs_url(base, &cover) },
        authors,
        description,
        status,
        tags: vec![],
    })
}

pub async fn fetch_chapters(client: &Client, source_id: i64, key: &str) -> Result<Vec<ScrapedChapter>, String> {
    let base = source_base(source_id);
    let url = if source_id == 7 {
        format!("https://weebcentral.com/series/{}/full-chapter-list", wc_ulid(key))
    } else {
        abs_url(base, key)
    };
    let html = get_html(client, &url).await?;
    let doc = Html::parse_document(&html);
    let a_sel = Selector::parse("a[href]").unwrap();
    let mut out = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for a in doc.select(&a_sel) {
        let href = a.value().attr("href").unwrap_or("");
        let is_chap = match source_id {
            7 => href.contains("/chapters/"),
            2 | 3 => href.contains("/chapter"),
            6 => href.contains("/chapters/"),
            5 => href.contains("/chapter"),
            10 => href.contains("/read/"),
            13 => href.contains("episode_no="),
            _ => href.contains("/chapter"),
        };
        if !is_chap {
            continue;
        }
        let ckey = to_key(base, href);
        if !seen.insert(ckey.clone()) {
            continue;
        }
        let text = a.text().collect::<Vec<_>>().join(" ").split_whitespace().collect::<Vec<_>>().join(" ");
        let num = extract_num(&text);
        let num = if num == 0.0 { extract_num(&ckey) } else { num };
        out.push(ScrapedChapter {
            key: ckey.clone(),
            title: if text.is_empty() { None } else { Some(text) },
            chapter_number: num,
            date_uploaded: 0,
            url: abs_url(base, &ckey),
        });
    }
    Ok(out)
}

pub async fn fetch_pages(client: &Client, source_id: i64, chap_key: &str) -> Result<Vec<String>, String> {
    let base = source_base(source_id);
    let url = if source_id == 7 {
        format!("https://weebcentral.com/chapters/{}/images?is_prev=False&current_page=1&reading_style=long_strip", wc_ulid(chap_key))
    } else {
        abs_url(base, chap_key)
    };
    let html = get_html(client, &url).await?;
    let doc = Html::parse_document(&html);
    let img_sel = Selector::parse("img").unwrap();
    let mut pages = Vec::new();
    for img in doc.select(&img_sel) {
        let src = img.value().attr("src").or_else(|| img.value().attr("data-src")).unwrap_or("");
        if src.is_empty() || src.contains("avatar") || src.contains("logo") || src.contains("icon") {
            continue;
        }
        let full = abs_url(base, src);
        if !pages.contains(&full) {
            pages.push(full);
        }
    }
    Ok(pages)
}

pub fn source_base(source_id: i64) -> &'static str {
    match source_id {
        7 => "https://weebcentral.com",
        2 => "https://asuracomic.net",
        3 => "https://flamecomics.xyz",
        6 => "https://tcbonepiecechapters.com",
        5 => "https://www.nelomanga.com",
        10 => "https://mangafire.to",
        11 => "https://mangaplus.shueisha.co.jp",
        13 => "https://www.webtoons.com",
        _ => "https://weebcentral.com",
    }
}
