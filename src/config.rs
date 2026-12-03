use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Config {
    pub limits: Limits,
    pub server: Server,
    pub cache: Cache,
    pub performance: Performance,
    pub security: Security,
    #[serde(default)]
    pub code_blocks: CodeBlocks,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Limits {
    pub title_max_length: usize,
    pub alias_max_length: usize,
    pub content_max_length: usize,
    pub form_data_limit_kb: u32,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Server {
    pub port: u16,
    pub address: String,
    pub onion_url: String,
    pub onion_hostname_file: String,
}

fn default_onion_hostname_file() -> String {
    "/var/lib/tor/hidden_service/hostname".to_string()
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cache {
    pub max_cache_size_mb: usize,
    pub stream_buffer_size: usize,
    pub cache_purge_interval_mins: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Performance {
    pub large_content_threshold: usize,
    pub streaming_threshold: usize,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Security {
    pub max_url_length: usize,
    pub external_link_security: bool,
    pub csrf_protection_enabled: bool,
    #[serde(default)]
    pub captcha_on_links: bool,
    #[serde(default)]
    pub tarpit_enabled: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CodeBlocks {
    #[serde(default = "default_syntax_highlighting")]
    pub syntax_highlighting: String,
    #[serde(default = "default_collapse_min_lines")]
    pub collapse_min_lines: u32,
    #[serde(default = "default_collapse_default_lines")]
    pub collapse_default_lines: u32,
    #[serde(default = "default_wrap_min_line_chars")]
    pub wrap_min_line_chars: usize,
}

fn default_syntax_highlighting() -> String {
    "base16-ocean.dark".to_string()
}

fn default_collapse_min_lines() -> u32 {
    10
}

fn default_collapse_default_lines() -> u32 {
    256
}

fn default_wrap_min_line_chars() -> usize {
    20
}

impl Default for CodeBlocks {
    fn default() -> Self {
        CodeBlocks {
            syntax_highlighting: default_syntax_highlighting(),
            collapse_min_lines: default_collapse_min_lines(),
            collapse_default_lines: default_collapse_default_lines(),
            wrap_min_line_chars: default_wrap_min_line_chars(),
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Config {
            limits: Limits {
                title_max_length: 128,
                alias_max_length: 32,
                content_max_length: 256000,
                form_data_limit_kb: 512,
            },
            server: Server {
                port: 8000,
                address: "127.0.0.1".to_string(),
                onion_url: String::new(),
                onion_hostname_file: default_onion_hostname_file(),
            },
            cache: Cache {
                max_cache_size_mb: 128,
                stream_buffer_size: 8192,
                cache_purge_interval_mins: 60,
            },
            performance: Performance {
                large_content_threshold: 30000,
                streaming_threshold: 50000,
            },
            security: Security {
                max_url_length: 4096,
                external_link_security: true,
                csrf_protection_enabled: true,
                captcha_on_links: false,
                tarpit_enabled: false,
            },
            code_blocks: CodeBlocks::default(),
        }
    }
}

fn normalize_onion_url(input: &str) -> Option<String> {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        return None;
    }

    if trimmed.chars().any(|c| c.is_control()) {
        return None;
    }

    let (scheme, rest) = match trimmed.split_once("://") {
        Some((s, r)) => (s.to_ascii_lowercase(), r),
        None => ("http".to_string(), trimmed),
    };

    if scheme != "http" && scheme != "https" {
        return None;
    }

    let host_end = rest
        .find(|c| c == '/' || c == '?' || c == '#')
        .unwrap_or(rest.len());
    let host = &rest[..host_end];
    let path = &rest[host_end..];

    let host_lower = host.to_ascii_lowercase();
    if !host_lower.ends_with(".onion") {
        return None;
    }

    if !host_lower
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-')
    {
        return None;
    }

    Some(format!("{}://{}{}", scheme, host_lower, path))
}

impl Config {
    pub fn load() -> Result<Self, String> {
        let config_path = Path::new("Config.toml");

        if config_path.exists() {
            let content = fs::read_to_string(config_path)
                .map_err(|e| format!("Failed to read Config.toml: {}", e))?;

            let mut config: Config = toml::from_str(&content)
                .map_err(|e| format!("Failed to parse Config.toml: {}", e))?;
            config.normalize();
            Ok(config)
        } else {
            Ok(Config::default())
        }
    }

    /// Replace semantically invalid values with their defaults. This keeps a
    /// single bad field from disabling an otherwise valid configuration.
    fn normalize(&mut self) {
        // Prevent Nonograph from becoming microblogging slop, always allow long-form
        // Short-form is destroying attention spans and the internet. Fuck u Mastodon!
        if self.limits.content_max_length < 16_000 {
            self.limits.content_max_length = 16_000;
        }

        let defaults = CodeBlocks::default();
        if self.code_blocks.syntax_highlighting.trim().is_empty() {
            self.code_blocks.syntax_highlighting = defaults.syntax_highlighting.clone();
        }
        if self.code_blocks.collapse_min_lines == 0 {
            self.code_blocks.collapse_min_lines = defaults.collapse_min_lines;
        }
        if self.code_blocks.collapse_default_lines == 0 {
            self.code_blocks.collapse_default_lines = defaults.collapse_default_lines;
        }
        if self.code_blocks.wrap_min_line_chars == 0 {
            self.code_blocks.wrap_min_line_chars = defaults.wrap_min_line_chars;
        }
    }

    pub fn load_with_logging() -> Self {
        match Self::load() {
            Ok(config) => {
                println!("Nonograph: Configuration loaded successfully");
                println!("   Title limit: {} chars", config.limits.title_max_length);
                println!("   Alias limit: {} chars", config.limits.alias_max_length);
                println!(
                    "   Content limit: {} chars",
                    config.limits.content_max_length
                );
                println!("   Cache size: {} MB", config.cache.max_cache_size_mb);
                config
            }
            Err(e) => {
                eprintln!("Nonograph: Configuration error: {}", e);
                eprintln!("Nonograph: Using default configuration");
                Config::default()
            }
        }
    }

    pub fn form_data_limit_bytes(&self) -> u32 {
        self.limits.form_data_limit_kb * 1024
    }

    pub fn captcha_required(&self) -> bool {
        self.captcha_required_in_dir(".")
    }

    pub fn captcha_required_in_dir(&self, base_dir: &str) -> bool {
        if self.security.captcha_on_links {
            return true;
        }
        Path::new(base_dir)
            .join("content")
            .join("enable-captcha.txt")
            .exists()
    }

    pub fn tarpit_enabled(&self) -> bool {
        self.tarpit_enabled_in_dir(".")
    }

    pub fn tarpit_enabled_in_dir(&self, base_dir: &str) -> bool {
        if self.security.tarpit_enabled {
            return true;
        }
        Path::new(base_dir)
            .join("content")
            .join("tarpit.txt")
            .exists()
    }

    pub fn resolve_onion_url(&self) -> Option<String> {
        let candidate = if !self.server.onion_url.trim().is_empty() {
            self.server.onion_url.trim().to_string()
        } else if let Ok(env_url) = std::env::var("ONION_URL") {
            if env_url.trim().is_empty() {
                return None;
            }
            env_url.trim().to_string()
        } else {
            let host = fs::read_to_string(&self.server.onion_hostname_file).ok()?;
            host.trim().to_string()
        };

        normalize_onion_url(&candidate)
    }

    pub fn validate_post(
        &self,
        title: &str,
        content: &str,
        alias: Option<&str>,
    ) -> Result<(), String> {
        if title.trim().is_empty() {
            return Err("title_required".to_string());
        }

        if content.trim().is_empty() {
            return Err("content_required".to_string());
        }

        if title.len() > self.limits.title_max_length {
            return Err("title_too_long".to_string());
        }

        if content.len() > self.limits.content_max_length {
            return Err("content_too_long".to_string());
        }

        if let Some(alias) = alias {
            if alias.len() > self.limits.alias_max_length {
                return Err("alias_too_long".to_string());
            }
        }

        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_default_config() {
        let config = Config::default();
        assert_eq!(config.limits.title_max_length, 128);
        assert_eq!(config.limits.alias_max_length, 32);
        assert_eq!(config.limits.content_max_length, 256000);
        assert_eq!(config.server.port, 8000);
    }

    #[test]
    fn test_content_max_length_hard_minimum() {
        let mut too_small = Config::default();
        too_small.limits.content_max_length = 5_000;
        too_small.normalize();
        assert_eq!(too_small.limits.content_max_length, 16_000);

        let mut at_floor = Config::default();
        at_floor.limits.content_max_length = 16_000;
        at_floor.normalize();
        assert_eq!(at_floor.limits.content_max_length, 16_000);

        let mut above_floor = Config::default();
        above_floor.limits.content_max_length = 256_000;
        above_floor.normalize();
        assert_eq!(above_floor.limits.content_max_length, 256_000);
    }

    #[test]
    fn test_form_data_limit_bytes() {
        let config = Config::default();
        assert_eq!(config.form_data_limit_bytes(), 512 * 1024);
    }

    #[test]
    fn test_post_validation() {
        let config = Config::default();

        // Valid post
        assert!(config
            .validate_post("Test Title", "Test content", Some("Author"))
            .is_ok());

        // Empty title
        assert_eq!(
            config.validate_post("", "Test content", None).unwrap_err(),
            "title_required"
        );

        // Empty content
        assert_eq!(
            config.validate_post("Title", "", None).unwrap_err(),
            "content_required"
        );

        // Title too long
        let long_title = "x".repeat(200);
        assert_eq!(
            config
                .validate_post(&long_title, "Content", None)
                .unwrap_err(),
            "title_too_long"
        );

        // Content too long
        let long_content = "x".repeat(260000);
        assert_eq!(
            config
                .validate_post("Title", &long_content, None)
                .unwrap_err(),
            "content_too_long"
        );

        // Alias too long
        let long_alias = "x".repeat(50);
        assert_eq!(
            config
                .validate_post("Title", "Content", Some(&long_alias))
                .unwrap_err(),
            "alias_too_long"
        );
    }

    #[test]
    fn test_normalize_onion_url() {
        assert_eq!(
            normalize_onion_url("abcd1234.onion"),
            Some("http://abcd1234.onion".to_string())
        );
        assert_eq!(
            normalize_onion_url("http://abcd1234.onion/index.html"),
            Some("http://abcd1234.onion/index.html".to_string())
        );
        assert_eq!(
            normalize_onion_url("https://abcd1234.onion"),
            Some("https://abcd1234.onion".to_string())
        );
        assert_eq!(
            normalize_onion_url("  abcd1234.onion\n"),
            Some("http://abcd1234.onion".to_string())
        );
        assert_eq!(normalize_onion_url("example.com"), None);
        assert_eq!(normalize_onion_url("http://example.com"), None);
        assert_eq!(normalize_onion_url(""), None);
        assert_eq!(normalize_onion_url("   "), None);
        assert_eq!(normalize_onion_url("abcd.onion\r\nSet-Cookie: x=1"), None);
        assert_eq!(normalize_onion_url("ftp://abcd.onion"), None);
    }

    #[test]
    fn test_code_blocks_defaults() {
        let config = Config::default();
        assert_eq!(config.code_blocks.syntax_highlighting, "base16-ocean.dark");
        assert_eq!(config.code_blocks.collapse_min_lines, 10);
        assert_eq!(config.code_blocks.collapse_default_lines, 256);
        assert_eq!(config.code_blocks.wrap_min_line_chars, 20);
    }

    #[test]
    fn test_code_blocks_section_missing_falls_back_to_defaults() {
        // A config without a [code_blocks] section should still parse, using
        // the default thresholds.
        let toml = r#"
[limits]
title_max_length = 128
alias_max_length = 32
content_max_length = 256000
form_data_limit_kb = 512

[server]
port = 8009
address = "127.0.0.1"
onion_url = ""
onion_hostname_file = "/var/lib/tor/hidden_service/hostname"

[cache]
max_cache_size_mb = 128
stream_buffer_size = 8192
cache_purge_interval_mins = 60

[performance]
large_content_threshold = 30000
streaming_threshold = 50000

[security]
max_url_length = 4096
external_link_security = true
csrf_protection_enabled = true
"#;

        let config: Config = toml::from_str(toml).expect("config should parse");
        assert_eq!(config.code_blocks.syntax_highlighting, "base16-ocean.dark");
        assert_eq!(config.code_blocks.collapse_min_lines, 10);
        assert_eq!(config.code_blocks.collapse_default_lines, 256);
        assert_eq!(config.code_blocks.wrap_min_line_chars, 20);
    }

    #[test]
    fn test_code_blocks_partial_section_fills_missing_fields() {
        // Only one field provided; the rest fall back to defaults.
        let toml = r#"
[limits]
title_max_length = 128
alias_max_length = 32
content_max_length = 256000
form_data_limit_kb = 512

[server]
port = 8009
address = "127.0.0.1"
onion_url = ""
onion_hostname_file = "/var/lib/tor/hidden_service/hostname"

[cache]
max_cache_size_mb = 128
stream_buffer_size = 8192
cache_purge_interval_mins = 60

[performance]
large_content_threshold = 30000
streaming_threshold = 50000

[security]
max_url_length = 4096
external_link_security = true
csrf_protection_enabled = true

[code_blocks]
syntax_highlighting = "InspiredGitHub"
collapse_default_lines = 250
"#;

        let config: Config = toml::from_str(toml).expect("config should parse");
        assert_eq!(config.code_blocks.syntax_highlighting, "InspiredGitHub");
        assert_eq!(config.code_blocks.collapse_default_lines, 250);
        // Unspecified fields keep their defaults.
        assert_eq!(config.code_blocks.collapse_min_lines, 10);
        assert_eq!(config.code_blocks.wrap_min_line_chars, 20);
    }

    #[test]
    fn test_code_blocks_invalid_zero_values_normalized() {
        // Zero is semantically invalid for these thresholds; normalize() should
        // restore the defaults without discarding the rest of the config.
        let mut config = Config::default();
        config.code_blocks.syntax_highlighting = "  ".to_string();
        config.code_blocks.collapse_min_lines = 0;
        config.code_blocks.collapse_default_lines = 0;
        config.code_blocks.wrap_min_line_chars = 0;

        config.normalize();

        assert_eq!(config.code_blocks.syntax_highlighting, "base16-ocean.dark");
        assert_eq!(config.code_blocks.collapse_min_lines, 10);
        assert_eq!(config.code_blocks.collapse_default_lines, 256);
        assert_eq!(config.code_blocks.wrap_min_line_chars, 20);
    }

    #[test]
    fn test_csrf_configuration() {
        let default_config = Config::default();

        // Default should have CSRF protection enabled
        assert!(default_config.security.csrf_protection_enabled);

        // Test that all security settings have expected defaults
        assert_eq!(default_config.security.max_url_length, 4096);
        assert!(default_config.security.external_link_security);
        assert!(default_config.security.csrf_protection_enabled);
    }

    #[test]
    fn test_captcha_default_disabled() {
        let config = Config::default();
        assert!(!config.security.captcha_on_links);
    }

    #[test]
    fn test_captcha_required_via_config_flag() {
        let mut config = Config::default();
        config.security.captcha_on_links = true;
        assert!(config.captcha_required_in_dir("."));
    }

    #[test]
    fn test_captcha_required_via_toggle_file() {
        use tempfile::tempdir;

        let temp_dir = tempdir().unwrap();
        let base = temp_dir.path().to_str().unwrap();
        let content_dir = temp_dir.path().join("content");
        std::fs::create_dir_all(&content_dir).unwrap();

        let config = Config::default();
        assert!(!config.security.captcha_on_links);
        assert!(!config.captcha_required_in_dir(base));

        std::fs::write(content_dir.join("enable-captcha.txt"), b"").unwrap();
        assert!(config.captcha_required_in_dir(base));

        std::fs::remove_file(content_dir.join("enable-captcha.txt")).unwrap();
        assert!(!config.captcha_required_in_dir(base));
    }

    #[test]
    fn test_tarpit_default_disabled() {
        let config = Config::default();
        assert!(!config.security.tarpit_enabled);
    }

    #[test]
    fn test_tarpit_enabled_via_config_flag() {
        let mut config = Config::default();
        config.security.tarpit_enabled = true;
        assert!(config.tarpit_enabled_in_dir("."));
    }

    #[test]
    fn test_tarpit_enabled_via_toggle_file() {
        use tempfile::tempdir;

        let temp_dir = tempdir().unwrap();
        let base = temp_dir.path().to_str().unwrap();
        let content_dir = temp_dir.path().join("content");
        std::fs::create_dir_all(&content_dir).unwrap();

        let config = Config::default();
        assert!(!config.security.tarpit_enabled);
        assert!(!config.tarpit_enabled_in_dir(base));

        std::fs::write(content_dir.join("tarpit.txt"), b"").unwrap();
        assert!(config.tarpit_enabled_in_dir(base));

        std::fs::remove_file(content_dir.join("tarpit.txt")).unwrap();
        assert!(!config.tarpit_enabled_in_dir(base));
    }
}
