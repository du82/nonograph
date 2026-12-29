use std::net::IpAddr;
use syntect::easy::HighlightLines;
use syntect::highlighting::ThemeSet;
use syntect::html::{styled_line_to_highlighted_html, IncludeBackground};
use syntect::parsing::SyntaxSet;
use syntect::util::LinesWithEndings;
use url::Url;

fn process_images(text: &str) -> String {
    process_images_with_config(text, &crate::config::Config::default())
}

fn is_ip_blocked(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            // Loopback: 127.0.0.0/8
            if o[0] == 127 {
                return true;
            }
            // Unspecified / any: 0.0.0.0/8
            if o[0] == 0 {
                return true;
            }
            // Private: 10.0.0.0/8
            if o[0] == 10 {
                return true;
            }
            // Private: 172.16.0.0/12
            if o[0] == 172 && o[1] >= 16 && o[1] <= 31 {
                return true;
            }
            // Private: 192.168.0.0/16
            if o[0] == 192 && o[1] == 168 {
                return true;
            }
            // Link-local: 169.254.0.0/16
            if o[0] == 169 && o[1] == 254 {
                return true;
            }
            // Broadcast / limited broadcast
            if o == [255, 255, 255, 255] {
                return true;
            }
            false
        }
        IpAddr::V6(v6) => {
            // Loopback: ::1
            if v6.is_loopback() {
                return true;
            }
            // Unspecified: ::
            if v6.is_unspecified() {
                return true;
            }
            // IPv4-mapped IPv6 (::ffff:0:0/96) — check the embedded v4 address
            if let Some(v4) = v6.to_ipv4_mapped() {
                return is_ip_blocked(IpAddr::V4(v4));
            }
            // IPv4-compatible (deprecated but still parseable)
            if let Some(v4) = v6.to_ipv4() {
                return is_ip_blocked(IpAddr::V4(v4));
            }
            // Unique local: fc00::/7
            let first = v6.segments()[0];
            if first & 0xfe00 == 0xfc00 {
                return true;
            }
            // Link-local: fe80::/10
            if first & 0xffc0 == 0xfe80 {
                return true;
            }
            false
        }
    }
}

fn is_safe_url(url: &str) -> bool {
    let trimmed = url.trim();

    let parsed = match Url::parse(trimmed) {
        Ok(u) => u,
        Err(url::ParseError::RelativeUrlWithoutBase) => {
            let base = match Url::parse("https://nonograph.invalid/") {
                Ok(b) => b,
                Err(_) => return false,
            };
            match base.join(trimmed) {
                Ok(u) => u,
                Err(_) => return false,
            }
        }
        Err(_) => return false,
    };

    // Only allow http and https
    match parsed.scheme() {
        "http" | "https" => {}
        _ => return false,
    }

    let host = match parsed.host() {
        Some(h) => h,
        None => return false,
    };

    match host {
        url::Host::Ipv4(v4) => {
            if is_ip_blocked(IpAddr::V4(v4)) {
                return false;
            }
        }
        url::Host::Ipv6(v6) => {
            if is_ip_blocked(IpAddr::V6(v6)) {
                return false;
            }
        }
        url::Host::Domain(domain) => {
            let ascii_domain = deunicode::deunicode(domain)
                .to_lowercase()
                .trim_end_matches('.')
                .to_string();

            if ascii_domain == "localhost" || ascii_domain.ends_with(".localhost") {
                return false;
            }

            if let Ok(ip) = ascii_domain.parse::<IpAddr>() {
                if is_ip_blocked(ip) {
                    return false;
                }
            }
        }
    }

    true
}

#[allow(dead_code)]
pub fn render_markdown(content: &str) -> String {
    render_markdown_with_config(content, &crate::config::Config::default())
}

fn neutralize_placeholder_tokens(content: &str) -> String {
    const TOKENS: [&str; 7] = [
        "FENCEDBLOCK",
        "MEDIASYNTAX",
        "LINKSYNTAX",
        "CODEBLOCK",
        "XFOOTNOTE",
        "XHASHX",
        "XENDX",
    ];
    let mut out = content.to_string();
    for token in TOKENS {
        if out.contains(token) {
            let broken = format!("{}\u{200B}{}", &token[..1], &token[1..]);
            out = out.replace(token, &broken);
        }
    }
    out
}

pub fn render_markdown_with_config(content: &str, config: &crate::config::Config) -> String {
    let content = neutralize_placeholder_tokens(content);
    let cleaned_content = remove_standalone_list_tags(&content);

    let (protected_content, fenced_blocks) = extract_fenced_code_blocks(&cleaned_content);
    let (mut working_content, code_blocks) = extract_code_blocks(&protected_content);

    // Process comments before other formatting to remove them from HTML output
    working_content = process_comments(&working_content);

    // 在提取媒体/链接前，将链接包裹的图片解包为纯图片。
    working_content = unwrap_linked_images(&working_content);

    let (working_content_no_media, media_blocks) = extract_media_syntax(&working_content);
    working_content = working_content_no_media;

    let (working_content_no_links, link_blocks) = extract_link_syntax(&working_content);
    working_content = working_content_no_links;

    // Process footnotes before text formatting to avoid conflicts with ^ and []
    working_content = process_footnotes(&working_content);

    working_content = safe_replace(&working_content, "**", "**", "<strong>", "</strong>");
    working_content = safe_replace(&working_content, "*", "*", "<em>", "</em>");
    working_content = safe_replace(&working_content, "_", "_", "<u>", "</u>");
    working_content = safe_replace(&working_content, "~", "~", "<del>", "</del>");
    working_content = safe_replace(&working_content, "^", "^", "<sup>", "</sup>");
    working_content = safe_replace(&working_content, "==", "==", "<mark>", "</mark>");
    working_content = safe_replace(
        &working_content,
        "#",
        "#",
        "<span class=\"secret\">",
        "</span>",
    );

    working_content = restore_media_syntax(&working_content, &media_blocks);
    working_content = restore_link_syntax(&working_content, &link_blocks);
    working_content = process_images(&working_content);
    working_content = process_links(&working_content);
    working_content = process_tables(&working_content);
    working_content = process_lists(&working_content);
    working_content = process_dividers(&working_content);
    working_content = format_paragraphs_with_headers(&working_content);
    working_content =
        restore_fenced_code_blocks_with_config(&working_content, &fenced_blocks, config);
    working_content = restore_code_blocks(&working_content, &code_blocks);
    working_content = restore_footnotes(&working_content);

    sanitize_html(working_content)
}

fn process_images_with_config(text: &str, config: &crate::config::Config) -> String {
    let mut result = String::with_capacity(text.len() + 1024);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars.len() >= 2 && i < chars.len() - 1 && chars[i] == '!' && chars[i + 1] == '[' {
            // Find closing bracket
            let mut bracket_end = None;
            let mut j = i + 2;
            while j < chars.len() && chars[j] != '\n' {
                if chars[j] == ']' {
                    bracket_end = Some(j);
                    break;
                }
                if chars[j] == '!' && j + 1 < chars.len() && chars[j + 1] == '[' {
                    break;
                }
                j += 1;
            }

            if let Some(bracket_end_idx) = bracket_end {
                // Check for ![alt](url) pattern
                if bracket_end_idx + 1 < chars.len() && chars[bracket_end_idx + 1] == '(' {
                    let paren_scan_limit =
                        (bracket_end_idx + 2).saturating_add(config.security.max_url_length + 1);
                    let mut paren_end = None;
                    let mut k = bracket_end_idx + 2;
                    while k < chars.len() && k < paren_scan_limit && chars[k] != '\n' {
                        if chars[k] == ')' {
                            paren_end = Some(k);
                            break;
                        }
                        if chars[k] == '!' && k + 1 < chars.len() && chars[k + 1] == '[' {
                            break;
                        }
                        k += 1;
                    }

                    if let Some(paren_end_idx) = paren_end {
                        let alt_text: String = chars[(i + 2)..bracket_end_idx].iter().collect();
                        let image_url: String =
                            chars[(bracket_end_idx + 2)..paren_end_idx].iter().collect();

                        if !image_url.is_empty()
                            && image_url.len() <= config.security.max_url_length
                            && is_safe_url(&image_url)
                        {
                            let is_video = is_video_url(&image_url);

                            // Check if alt text is present for caption
                            if !alt_text.trim().is_empty() {
                                result.push_str("<div class=\"media-with-caption\">");
                                if is_video {
                                    result.push_str("<video controls style=\"width: 100%;\">");
                                    result.push_str("<source src=\"");
                                    result.push_str(&html_escape(&image_url));
                                    result.push_str("\" type=\"");
                                    result.push_str(&get_video_mime_type(&image_url));
                                    result.push_str("\">");
                                    result.push_str("Your browser does not support the video tag.");
                                    result.push_str("</video>");
                                } else {
                                    result.push_str("<img src=\"");
                                    result.push_str(&html_escape(&image_url));
                                    result.push_str("\" alt=\"");
                                    result.push_str(&html_escape(&alt_text));
                                    result.push_str("\">");
                                }
                                result.push_str("<div class=\"media-caption\">");
                                result.push_str(&html_escape(&alt_text));
                                result.push_str("</div>");
                                result.push_str("</div>");
                            } else {
                                if is_video {
                                    result.push_str("<video controls style=\"width: 100%;\">");
                                    result.push_str("<source src=\"");
                                    result.push_str(&html_escape(&image_url));
                                    result.push_str("\" type=\"");
                                    result.push_str(&get_video_mime_type(&image_url));
                                    result.push_str("\">");
                                    result.push_str("Your browser does not support the video tag.");
                                    result.push_str("</video>");
                                } else {
                                    result.push_str("<img src=\"");
                                    result.push_str(&html_escape(&image_url));
                                    result.push_str("\" alt=\"");
                                    result.push_str(&html_escape(&alt_text));
                                    result.push_str("\">");
                                }
                            }

                            i = paren_end_idx + 1;
                            continue;
                        }
                    }
                }
            }
        }

        // No pattern matched, add current character
        result.push(chars[i]);
        i += 1;
    }

    result
}

fn is_video_url(url: &str) -> bool {
    let video_extensions = ["mp4", "webm", "ogg", "mov", "avi", "mkv"];
    let lower_url = url.to_lowercase();
    video_extensions
        .iter()
        .any(|ext| lower_url.ends_with(&format!(".{}", ext)))
}

fn get_video_mime_type(url: &str) -> &'static str {
    let lower_url = url.to_lowercase();
    if lower_url.ends_with(".mp4") {
        "video/mp4"
    } else if lower_url.ends_with(".webm") {
        "video/webm"
    } else if lower_url.ends_with(".ogg") {
        "video/ogg"
    } else if lower_url.ends_with(".mov") {
        "video/quicktime"
    } else if lower_url.ends_with(".avi") {
        "video/x-msvideo"
    } else if lower_url.ends_with(".mkv") {
        "video/x-matroska"
    } else {
        "video/mp4" // fallback
    }
}

fn process_links(text: &str) -> String {
    process_links_with_config(text, &crate::config::Config::default())
}

fn safe_replace(
    text: &str,
    start_pattern: &str,
    end_pattern: &str,
    open_tag: &str,
    close_tag: &str,
) -> String {
    let mut result = String::with_capacity(text.len() + 1024);
    let mut remaining = text;

    while let Some(start_pos) = remaining.find(start_pattern) {
        result.push_str(&remaining[..start_pos]);

        let after_start = &remaining[start_pos + start_pattern.len()..];
        if let Some(end_pos) = after_start.find(end_pattern) {
            let content = &after_start[..end_pos];
            if !content.is_empty() && !content.contains('\n') {
                result.push_str(open_tag);
                result.push_str(content);
                result.push_str(close_tag);
                remaining = &after_start[end_pos + end_pattern.len()..];
            } else {
                result.push_str(start_pattern);
                remaining = &remaining[start_pos + start_pattern.len()..];
            }
        } else {
            result.push_str(start_pattern);
            remaining = &remaining[start_pos + start_pattern.len()..];
        }
    }

    result.push_str(remaining);
    result
}

fn is_safe_style(element: &str, value: &str) -> bool {
    match element {
        "video" => value == "width: 100%;",
        "th" | "td" => matches!(value, "text-align: center" | "text-align: right"),
        "span" => {
            let mut declarations = value.split(';').filter(|d| !d.is_empty()).peekable();
            declarations.peek().is_some()
                && declarations.all(|d| match d {
                    "font-style:normal" | "font-style:italic" | "font-weight:normal"
                    | "font-weight:bold" => true,
                    _ => d.strip_prefix("color:#").map_or(false, |hex| {
                        matches!(hex.len(), 6 | 8)
                            && hex.bytes().all(|byte| byte.is_ascii_hexdigit())
                    }),
                })
        }
        _ => false,
    }
}

fn sanitize_html(html: String) -> String {
    let mut builder = ammonia::Builder::default();
    builder
        .add_tags(&[
            "video",
            "source",
            "pre",
            "p",
            "table",
            "thead",
            "tbody",
            "tr",
            "th",
            "td",
            "em",
            "strong",
            "u",
            "del",
            "sup",
            "mark",
            "span",
            "code",
            "a",
            "img",
            "br",
            "hr",
            "h1",
            "h2",
            "h3",
            "h4",
            "blockquote",
            "div",
            "ol",
            "ul",
            "li",
            "input",
            "button",
            "svg",
            "polyline",
            "line",
            "rect",
            "path",
        ])
        .add_tag_attributes("video", &["controls", "style"])
        .add_tag_attributes("source", &["src", "type"])
        .add_tag_attributes("img", &["src", "alt"])
        .add_tag_attributes("code", &["class", "data-line-count"])
        .add_tag_attributes("span", &["class", "style"])
        .add_tag_attributes("th", &["style"])
        .add_tag_attributes("td", &["style"])
        .add_tag_attributes("a", &["href", "target", "id", "class"])
        .add_tag_attributes("div", &["class"])
        .add_tag_attributes("hr", &["class"])
        .add_tag_attributes("ul", &["class"])
        .add_tag_attributes("li", &["id", "class"])
        .add_tag_attributes("input", &["type", "checked", "disabled"])
        .add_tag_attributes("sup", &["id"])
        .add_tag_attributes("h1", &["id"])
        .add_tag_attributes("h2", &["id"])
        .add_tag_attributes("h3", &["id"])
        .add_tag_attributes("h4", &["id"])
        .add_tag_attributes("button", &["class", "data-icon-expand", "data-icon-check"])
        .add_tag_attributes(
            "svg",
            &[
                "class",
                "viewBox",
                "fill",
                "stroke",
                "stroke-width",
                "stroke-linecap",
                "stroke-linejoin",
                "aria-hidden",
            ],
        )
        .add_tag_attributes("polyline", &["points"])
        .add_tag_attributes("line", &["x1", "y1", "x2", "y2"])
        .add_tag_attributes("rect", &["x", "y", "width", "height", "rx"])
        .add_tag_attributes("path", &["d", "fill-rule"])
        .add_tag_attributes("pre", &["class"])
        .attribute_filter(|element, attribute, value| {
            let safe = match attribute {
                "src" | "href" => is_safe_url(value),
                "style" => is_safe_style(element, value),
                _ => true,
            };
            safe.then_some(std::borrow::Cow::Borrowed(value))
        })
        .link_rel(Some("noopener noreferrer"));

    builder.clean(&html).to_string()
}

pub fn sanitize_text(text: &str) -> String {
    let builder = ammonia::Builder::empty();
    let sanitized = builder.clean(text).to_string();
    sanitized
        .replace("&amp;", "&")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&quot;", "\"")
        .replace("&#x27;", "'")
        .replace('\n', " ")
        .replace('\r', "")
}

// Thanks for the code. You know who you are.
pub fn html_attr_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
        .replace('\n', " ") // Replace newlines with space, not entity
        .replace('\r', "") // Remove carriage returns
}

fn sanitize_language(lang: &str) -> String {
    let sanitized = lang
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '-' || *c == '_' || *c == '+' || *c == '#')
        .collect::<String>()
        .to_lowercase();
    if sanitized.chars().count() > 15 {
        sanitized.chars().take(15).collect()
    } else {
        sanitized
    }
}

fn process_single_header(text: &str, header_count: &mut usize) -> Option<String> {
    let trimmed = text.trim();
    if trimmed.starts_with("#### ") {
        let header_text = &trimmed[5..];
        *header_count += 1;
        Some(format!(
            "<h4 id=\"h{}\">{}<a href=\"#h{}\" class=\"header-anchor\">#</a></h4>",
            *header_count, header_text, *header_count
        ))
    } else if trimmed.starts_with("### ") {
        let header_text = &trimmed[4..];
        *header_count += 1;
        Some(format!(
            "<h3 id=\"h{}\">{}<a href=\"#h{}\" class=\"header-anchor\">#</a></h3>",
            *header_count, header_text, *header_count
        ))
    } else if trimmed.starts_with("## ") {
        let header_text = &trimmed[3..];
        *header_count += 1;
        Some(format!(
            "<h2 id=\"h{}\">{}<a href=\"#h{}\" class=\"header-anchor\">#</a></h2>",
            *header_count, header_text, *header_count
        ))
    } else if trimmed.starts_with("# ") {
        let header_text = &trimmed[2..];
        *header_count += 1;
        Some(format!(
            "<h1 id=\"h{}\">{}<a href=\"#h{}\" class=\"header-anchor\">#</a></h1>",
            *header_count, header_text, *header_count
        ))
    } else {
        None
    }
}

fn process_single_blockquote(text: &str) -> String {
    let mut blockquote_content = String::new();

    for line in text.lines() {
        let trimmed = line.trim();
        if trimmed.starts_with("> ") {
            let quote_text = &trimmed[2..];
            if !blockquote_content.is_empty() {
                blockquote_content.push_str("<br>");
            }
            blockquote_content.push_str(quote_text);
        }
    }

    format!("<blockquote>{}</blockquote>", blockquote_content)
}

fn extract_fenced_code_blocks(text: &str) -> (String, Vec<(String, String, u32)>) {
    let mut result = String::new();
    let mut fenced_blocks = Vec::new();

    // If there are no fenced code blocks, return original text
    if !text.contains("```") {
        return (text.to_string(), fenced_blocks);
    }

    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];

        // Check if this line starts a fenced code block
        if line.starts_with("```") {
            // Count the fence length
            let fence_length = line.chars().take_while(|&c| c == '`').count();
            let language = sanitize_language(line[fence_length..].trim());
            let mut code_content = String::new();
            let mut found_end = false;

            // Look for the closing fence with same or greater length
            for j in (i + 1)..lines.len() {
                let closing_line = lines[j];
                if closing_line.starts_with("```") {
                    let closing_fence_length =
                        closing_line.chars().take_while(|&c| c == '`').count();
                    // Closing fence must be at least as long as opening fence
                    if closing_fence_length >= fence_length {
                        // Found closing fence
                        let placeholder = format!("{{{{FENCEDBLOCK{}}}}}", fenced_blocks.len());
                        // Count lines in code content (minimum 1, maximum 999)
                        let line_count = if code_content.is_empty() {
                            1
                        } else {
                            let count = code_content.lines().count() as u32;
                            count.clamp(1, 999)
                        };
                        fenced_blocks.push((language, code_content, line_count));
                        result.push_str(&placeholder);
                        if i < lines.len() - 1 || text.ends_with('\n') {
                            result.push('\n');
                        }
                        i = j + 1;
                        found_end = true;
                        break;
                    }
                }
                // Add line to code content (including lines with shorter fences)
                if !code_content.is_empty() {
                    code_content.push('\n');
                }
                code_content.push_str(lines[j]);
            }

            // If no closing fence found, treat as regular text
            if !found_end {
                result.push_str(line);
                if i < lines.len() - 1 {
                    result.push('\n');
                }
                i += 1;
            }
        } else {
            // Regular line
            result.push_str(line);
            if i < lines.len() - 1 {
                result.push('\n');
            }
            i += 1;
        }
    }

    (result, fenced_blocks)
}

fn map_language_for_css(lang: &str) -> &str {
    match lang.to_lowercase().as_str() {
        // Primary languages
        "javascript" | "js" => "javascript",
        "python" | "py" => "python",
        "java" => "java",
        "typescript" | "ts" => "typescript",
        "html" => "html",
        "css" => "css",
        "bash" | "sh" | "shell" => "bash",
        "sql" => "sql",
        "c" => "c",
        "cpp" | "c++" => "cpp",
        "csharp" | "c#" | "cs" => "csharp",
        "php" => "php",
        "ruby" | "rb" => "ruby",
        "go" | "golang" => "go",
        "rust" | "rs" => "rust",
        "swift" => "swift",
        "kotlin" | "kt" => "kotlin",
        "r" => "r",
        "matlab" => "matlab",
        "scala" => "scala",
        "perl" => "perl",
        "powershell" | "ps1" => "powershell",
        "json" => "json",
        "xml" => "xml",
        "yaml" | "yml" => "yaml",
        "markdown" | "md" => "markdown",
        "toml" => "toml",
        "ini" => "ini",
        "properties" => "properties",
        "jsx" => "jsx",
        "tsx" => "tsx",
        "vue" => "vue",
        "scss" => "scss",
        "sass" => "sass",
        "less" => "less",
        "graphql" | "gql" => "graphql",
        "svelte" => "svelte",
        "handlebars" | "hbs" => "handlebars",
        "pug" | "jade" => "pug",
        "ejs" => "ejs",
        "nunjucks" | "njk" => "nunjucks",
        "dockerfile" | "docker" => "dockerfile",
        "makefile" | "make" => "makefile",
        "cmake" => "cmake",
        "nginx" => "nginx",
        "apache" => "apache",
        "lua" => "lua",
        "dart" => "dart",
        "elixir" | "ex" => "elixir",
        "haskell" | "hs" => "haskell",
        "clojure" | "clj" => "clojure",
        "objective-c" | "objc" => "objective-c",
        "coffeescript" | "coffee" => "coffeescript",
        "groovy" => "groovy",
        "racket" | "rkt" => "racket",
        "scheme" | "scm" => "scheme",
        "lisp" => "lisp",
        "erlang" | "erl" => "erlang",
        "fsharp" | "f#" | "fs" => "fsharp",
        "ocaml" | "ml" => "ocaml",
        "julia" | "jl" => "julia",
        "nim" => "nim",
        "crystal" | "cr" => "crystal",
        "d" => "d",
        "zig" => "zig",
        "vlang" => "v",
        "solidity" | "sol" => "solidity",
        "vhdl" => "vhdl",
        "verilog" => "verilog",
        "assembly" | "asm" => "assembly",
        "fortran" | "f90" | "f95" => "fortran",
        "cobol" | "cob" => "cobol",
        "pascal" | "pas" => "pascal",
        "ada" => "ada",
        "prolog" | "pl" => "prolog",
        "smalltalk" | "st" => "smalltalk",
        "tcl" => "tcl",
        "awk" => "awk",
        "sed" => "sed",
        "vim" | "vimscript" => "vim",
        "emacs-lisp" | "elisp" => "emacs-lisp",
        "elm" => "elm",
        "purescript" | "purs" => "purescript",
        "reasonml" | "reason" | "re" => "reasonml",
        "apex" => "apex",
        "arduino" | "ino" => "arduino",
        "processing" | "pde" => "processing",
        "openscad" | "scad" => "openscad",
        "latex" | "tex" => "latex",
        "bibtex" | "bib" => "bibtex",
        "rmarkdown" | "rmd" => "rmarkdown",
        "restructuredtext" | "rst" => "restructuredtext",
        "asciidoc" | "adoc" => "asciidoc",
        "textile" => "textile",
        "org" => "org",
        "diff" => "diff",
        "patch" => "patch",
        "plaintext" | "text" | "txt" => "plaintext",
        _ => lang,
    }
}

fn map_language_for_syntect(lang: &str) -> &str {
    match lang.to_lowercase().as_str() {
        // Primary languages
        "javascript" | "js" => "JavaScript",
        "python" | "py" => "Python",
        "java" => "Java",
        "typescript" | "ts" => "TypeScript",
        "html" => "HTML",
        "css" => "CSS",
        "bash" | "sh" | "shell" => "Bash",
        "sql" => "SQL",
        "c" => "C",
        "cpp" | "c++" => "C++",
        "csharp" | "c#" | "cs" => "C#",
        "php" => "PHP",
        "ruby" | "rb" => "Ruby",
        "go" | "golang" => "Go",
        "rust" | "rs" => "Rust",
        "swift" => "Swift",
        "kotlin" | "kt" => "Kotlin",
        "r" => "R",
        "matlab" => "MATLAB",
        "scala" => "Scala",
        "perl" => "Perl",
        "powershell" | "ps1" => "PowerShell",

        // Data formats
        "json" => "JSON",
        "xml" => "XML",
        "yaml" | "yml" => "YAML",
        "markdown" | "md" => "Markdown",
        "toml" => "TOML",
        "ini" => "INI",
        "properties" => "Java Properties",

        // Web technologies
        "jsx" => "JavaScript (JSX)",
        "tsx" => "TypeScript (TSX)",
        "vue" => "Vue",
        "scss" => "SCSS",
        "sass" => "Sass",
        "less" => "Less",
        "graphql" | "gql" => "GraphQL",
        "svelte" => "Svelte",
        "handlebars" | "hbs" => "Handlebars",
        "pug" | "jade" => "Pug",
        "ejs" => "EJS",
        "nunjucks" | "njk" => "Nunjucks",

        // Systems and config
        "dockerfile" | "docker" => "Dockerfile",
        "makefile" | "make" => "Makefile",
        "cmake" => "CMake",
        "nginx" => "nginx",
        "apache" => "ApacheConf",

        // Functional and other languages
        "lua" => "Lua",
        "dart" => "Dart",
        "elixir" | "ex" => "Elixir",
        "haskell" | "hs" => "Haskell",
        "clojure" | "clj" => "Clojure",
        "objective-c" | "objc" => "Objective-C",
        "coffeescript" | "coffee" => "CoffeeScript",
        "groovy" => "Groovy",
        "racket" | "rkt" => "Racket",
        "scheme" | "scm" => "Scheme",
        "lisp" => "Lisp",
        "erlang" | "erl" => "Erlang",
        "fsharp" | "f#" | "fs" => "F#",
        "ocaml" | "ml" => "OCaml",
        "julia" | "jl" => "Julia",
        "nim" => "Nim",
        "crystal" | "cr" => "Crystal",
        "d" => "D",
        "zig" => "Zig",
        "vlang" => "V",
        "solidity" | "sol" => "Solidity",

        // Hardware description
        "vhdl" => "VHDL",
        "verilog" => "Verilog",
        "assembly" | "asm" => "Assembly",

        // Legacy and specialized
        "fortran" | "f90" | "f95" => "Fortran",
        "cobol" | "cob" => "COBOL",
        "pascal" | "pas" => "Pascal",
        "ada" => "Ada",
        "prolog" | "pl" => "Prolog",
        "smalltalk" | "st" => "Smalltalk",
        "tcl" => "Tcl",
        "awk" => "AWK",
        "sed" => "sed",

        // Editors
        "vim" | "vimscript" => "VimL",
        "emacs-lisp" | "elisp" => "Emacs Lisp",

        // Alternative languages
        "elm" => "Elm",
        "purescript" | "purs" => "PureScript",
        "reasonml" | "reason" | "re" => "Reason",
        "apex" => "Apex",
        "arduino" | "ino" => "Arduino",
        "processing" | "pde" => "Processing",
        "openscad" | "scad" => "OpenSCAD",

        // Document formats
        "latex" | "tex" => "LaTeX",
        "bibtex" | "bib" => "BibTeX",
        "rmarkdown" | "rmd" => "R Markdown",
        "restructuredtext" | "rst" => "reStructuredText",
        "asciidoc" | "adoc" => "AsciiDoc",
        "textile" => "Textile",
        "org" => "Org",

        // Version control and patches
        "diff" => "Diff",
        "patch" => "Diff",

        // Generic
        "plaintext" | "text" | "txt" => "Plain Text",

        // Return original if no mapping found
        _ => lang,
    }
}

#[allow(dead_code)]
fn restore_fenced_code_blocks(text: &str, fenced_blocks: &[(String, String, u32)]) -> String {
    restore_fenced_code_blocks_with_config(text, fenced_blocks, &crate::config::Config::default())
}

fn process_lists(text: &str) -> String {
    let lines: Vec<&str> = text.lines().collect();
    let mut result = Vec::new();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];

        // Check if this line starts a list
        if is_list_item(line) {
            let (list_html, processed_lines) = process_list_block(&lines, i);
            result.push(list_html);
            i += processed_lines;

            // Ensure proper separation after list for subsequent processing
            if i < lines.len() && !lines[i].trim().is_empty() {
                result.push(String::new()); // Add empty line to maintain structure
            }
        } else {
            result.push(lines[i].to_string());
            i += 1;
        }
    }

    result.join("\n")
}

fn remove_standalone_list_tags(text: &str) -> String {
    // Only escape HTML list tags if they appear to be raw HTML input
    let lines: Vec<&str> = text.lines().collect();
    let mut result = Vec::new();

    for line in lines {
        let trimmed = line.trim();

        if (trimmed.contains("<li>")
            || trimmed.contains("</li>")
            || trimmed.contains("<ul>")
            || trimmed.contains("</ul>")
            || trimmed.contains("<ol>")
            || trimmed.contains("</ol>"))
            && !is_list_item(trimmed)
        {
            let escaped = line
                .replace("<li>", "&lt;li&gt;")
                .replace("</li>", "&lt;/li&gt;")
                .replace("<ul>", "&lt;ul&gt;")
                .replace("</ul>", "&lt;/ul&gt;")
                .replace("<ol>", "&lt;ol&gt;")
                .replace("</ol>", "&lt;/ol&gt;");
            result.push(escaped);
        } else {
            result.push(line.to_string());
        }
    }

    result.join("\n")
}

fn is_list_item(line: &str) -> bool {
    let trimmed = line.trim();

    if trimmed == "-"
        || trimmed == "*"
        || trimmed == "+"
        || trimmed.starts_with("- ")
        || trimmed.starts_with("* ")
        || trimmed.starts_with("+ ")
    {
        return true;
    }

    // Numbered lists: 1. 2. etc
    if let Some(pos) = trimmed.find(". ") {
        let prefix = &trimmed[..pos];
        if prefix.chars().all(|c| c.is_ascii_digit()) && !prefix.is_empty() {
            return true;
        }
    }

    false
}

/// Number of leading whitespace columns (tabs count as the configured width).
fn list_indent(line: &str) -> usize {
    let mut indent = 0;
    for c in line.chars() {
        match c {
            ' ' => indent += 1,
            '\t' => indent += LIST_TAB_WIDTH,
            _ => break,
        }
    }
    indent
}

/// A single parsed list item, together with its indentation and any children.
struct ListItem {
    indent: usize,
    ordered: bool,
    number: Option<u64>,
    task: Option<bool>,
    content: String,
    children: Vec<ListItem>,
}

fn parse_task_marker(content: &str) -> Option<(bool, String)> {
    let mut chars = content.chars();
    if chars.next()? != '[' {
        return None;
    }
    let state = chars.next()?;
    if chars.next()? != ']' {
        return None;
    }
    let checked = match state {
        ' ' => false,
        'x' | 'X' => true,
        _ => return None,
    };
    let rest = &content[3..];
    match rest.chars().next() {
        None => Some((checked, String::new())),
        Some(c) if c.is_whitespace() => Some((checked, rest.trim_start().to_string())),
        _ => None,
    }
}

const LIST_TAB_WIDTH: usize = 2;

fn process_list_block(lines: &[&str], start_idx: usize) -> (String, usize) {
    let mut i = start_idx;

    let mut flat: Vec<ListItem> = Vec::new();
    while i < lines.len() {
        let raw = lines[i];
        let trimmed = raw.trim();

        if trimmed.is_empty() {
            i += 1;
            continue;
        }

        if !is_list_item(raw) {
            break;
        }

        let indent = list_indent(raw);
        let ordered = trimmed.chars().next().unwrap_or(' ').is_ascii_digit();
        let mut number = None;
        let content = if trimmed == "-" || trimmed == "*" || trimmed == "+" {
            "".to_string()
        } else if trimmed.starts_with("- ")
            || trimmed.starts_with("* ")
            || trimmed.starts_with("+ ")
        {
            trimmed[2..].to_string()
        } else if let Some(pos) = trimmed.find(". ") {
            number = trimmed[..pos].parse::<u64>().ok();
            trimmed[pos + 2..].to_string()
        } else {
            trimmed.to_string()
        };

        let (task, content) = if ordered {
            (None, content)
        } else {
            match parse_task_marker(&content) {
                Some((checked, rest)) => (Some(checked), rest),
                None => (None, content),
            }
        };

        flat.push(ListItem {
            indent,
            ordered,
            number,
            task,
            content,
            children: Vec::new(),
        });
        i += 1;
    }

    let mut idx = 0;
    let tree = build_list_tree(&flat, &mut idx, flat.first().map_or(0, |item| item.indent));
    let list_html = render_list_tree(&tree);

    (list_html, i - start_idx)
}

fn build_list_tree(flat: &[ListItem], idx: &mut usize, level: usize) -> Vec<ListItem> {
    let mut siblings: Vec<ListItem> = Vec::new();

    while *idx < flat.len() {
        let item = &flat[*idx];

        if item.indent < level {
            // Belongs to an outer list; stop here.
            break;
        }

        if item.indent > level {
            let child_level = item.indent;
            let children = build_list_tree(flat, idx, child_level);
            if let Some(last) = siblings.last_mut() {
                last.children.extend(children);
            } else {
                siblings.extend(children);
            }
            continue;
        }

        *idx += 1;
        let mut node = ListItem {
            indent: item.indent,
            ordered: item.ordered,
            number: item.number,
            task: item.task,
            content: item.content.clone(),
            children: Vec::new(),
        };

        if *idx < flat.len() && flat[*idx].indent > level {
            let child_level = flat[*idx].indent;
            node.children = build_list_tree(flat, idx, child_level);
        }

        siblings.push(node);
    }

    siblings
}

fn render_list_tree(items: &[ListItem]) -> String {
    if items.is_empty() {
        return String::new();
    }

    let ordered = items[0].ordered;
    let has_task = items.iter().any(|item| item.task.is_some());
    let mut inner = String::new();

    for item in items {
        match item.task {
            Some(checked) => {
                inner.push_str("<li class=\"task-list-item\">");
                inner.push_str(if checked {
                    "<input type=\"checkbox\" checked> "
                } else {
                    "<input type=\"checkbox\"> "
                });
            }
            None => inner.push_str("<li>"),
        }
        inner.push_str(&item.content);
        if !item.children.is_empty() {
            inner.push_str(&render_list_tree(&item.children));
        }
        inner.push_str("</li>");
    }

    if ordered {
        match items[0].number {
            Some(start) if start != 1 => format!("<ol start=\"{}\">{}</ol>", start, inner),
            _ => format!("<ol>{}</ol>", inner),
        }
    } else if has_task {
        format!("<ul class=\"contains-task-list\">{}</ul>", inner)
    } else {
        format!("<ul>{}</ul>", inner)
    }
}

fn restore_fenced_code_blocks_with_config(
    text: &str,
    fenced_blocks: &[(String, String, u32)],
    config: &crate::config::Config,
) -> String {
    // Initialize syntax highlighting once per process (expensive to build).
    static SYNTAX_SET: std::sync::OnceLock<SyntaxSet> = std::sync::OnceLock::new();
    static THEME_SET: std::sync::OnceLock<ThemeSet> = std::sync::OnceLock::new();
    let ps = SYNTAX_SET.get_or_init(SyntaxSet::load_defaults_newlines);
    let ts = THEME_SET.get_or_init(ThemeSet::load_defaults);

    let theme = ts
        .themes
        .get(&config.code_blocks.syntax_highlighting)
        .unwrap_or_else(|| {
            eprintln!(
                "Nonograph: Warning: Theme '{}' not found, falling back to 'base16-ocean.dark'",
                config.code_blocks.syntax_highlighting
            );
            &ts.themes["base16-ocean.dark"]
        });

    restore_placeholders_linear(text, "{{FENCEDBLOCK", "}}", |index| {
        fenced_blocks
            .get(index)
            .map(|(language, code_content, line_count)| {
                let syntect_lang = map_language_for_syntect(language);
                render_code_block(
                    ps,
                    theme,
                    language,
                    &syntect_lang,
                    code_content,
                    *line_count,
                    &config.code_blocks,
                )
            })
    })
}

fn render_code_block(
    syntax_set: &SyntaxSet,
    theme: &syntect::highlighting::Theme,
    original_language: &str,
    syntect_language: &str,
    code_content: &str,
    line_count: u32,
    code_blocks: &crate::config::CodeBlocks,
) -> String {
    // Find syntax for language - syntect_language is already mapped to syntect names
    let (syntax, auto_detected) = if let Some(s) = syntax_set.find_syntax_by_name(syntect_language)
    {
        (s, false)
    } else if original_language.is_empty() {
        // No language specified — try to auto-detect from first line
        if let Some(s) = syntax_set.find_syntax_by_first_line(code_content) {
            (s, true)
        } else {
            (syntax_set.find_syntax_plain_text(), false)
        }
    } else {
        // Language specified but not recognised — still try first-line as fallback
        (
            syntax_set
                .find_syntax_by_first_line(code_content)
                .unwrap_or_else(|| syntax_set.find_syntax_plain_text()),
            false,
        )
    };

    // Generate syntax-highlighted code
    let mut highlighter = HighlightLines::new(syntax, theme);
    let mut highlighted_code = String::new();

    for line in LinesWithEndings::from(code_content) {
        let line_html = match highlighter.highlight_line(line, syntax_set) {
            Ok(ranges) => {
                match styled_line_to_highlighted_html(&ranges[..], IncludeBackground::No) {
                    Ok(html) => html,
                    Err(_) => html_escape(line),
                }
            }
            Err(_) => html_escape(line),
        };
        highlighted_code.push_str(&format!("<span class=\"code-line\">{}</span>", line_html));
    }

    // Generate line numbers
    let line_numbers = (1..=line_count)
        .map(|i| format!("<span class=\"line-number\">{}</span>", i))
        .collect::<Vec<_>>()
        .join("");

    // Create the complete HTML structure
    let css_lang = map_language_for_css(original_language);
    let lang_display = if auto_detected && syntax.name != "Plain Text" {
        format!(
            "<span class=\"code-language code-language-detected\" title=\"auto-detected\">{}</span>",
            syntax.name.to_uppercase()
        )
    } else if css_lang.is_empty() {
        String::new()
    } else {
        format!(
            "<span class=\"code-language\">{}</span>",
            css_lang.to_uppercase()
        )
    };

    let longest_line_chars = code_content
        .lines()
        .map(|line| line.chars().count())
        .max()
        .unwrap_or(0);

    let display_line_count = if code_content.is_empty() {
        1
    } else {
        code_content.lines().count()
    };
    let display_line_count = crate::format::count(display_line_count as f64);

    let show_collapse = line_count >= code_blocks.collapse_min_lines;
    let show_wrap = longest_line_chars >= code_blocks.wrap_min_line_chars;
    let collapsed_by_default = line_count > code_blocks.collapse_default_lines;

    let mut pre_classes: Vec<String> = Vec::new();
    if !css_lang.is_empty() {
        pre_classes.push(format!("language-{}", css_lang));
    }
    if collapsed_by_default {
        pre_classes.push("collapsed".to_string());
    }
    let class_attr = if pre_classes.is_empty() {
        String::new()
    } else {
        format!(" class=\"{}\"", pre_classes.join(" "))
    };

    let wrap_button = if show_wrap {
        r#"<button class="wrap-button"><svg class="btn-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><line x1="2" y1="4" x2="14" y2="4"/><line x1="2" y1="8" x2="11" y2="8"/><line x1="2" y1="12" x2="9" y2="12"/></svg><span class="btn-label">Wrap</span></button>"#
    } else {
        ""
    };

    let collapse_button = if show_collapse {
        if collapsed_by_default {
            r#"<button class="collapse-button active"><svg class="btn-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="14,11 8,5 2,11"/></svg><svg class="btn-icon btn-icon-alt" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="2,5 8,11 14,5"/></svg><span class="btn-label">Expand</span></button>"#
        } else {
            r#"<button class="collapse-button"><svg class="btn-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="14,11 8,5 2,11"/></svg><svg class="btn-icon btn-icon-alt" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="2,5 8,11 14,5"/></svg><span class="btn-label">Collapse</span></button>"#
        }
    } else {
        ""
    };

    format!(
        r#"<pre{}><div class="code-header">{}<div class="code-controls">{}{}<button class="copy-button"><svg class="btn-icon" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><rect x="3" y="2" width="10" height="13" rx="1"/><rect x="6" y="1" width="4" height="3" rx="0.5"/></svg><svg class="btn-icon btn-icon-alt" viewBox="0 0 16 16" fill="none" stroke="currentColor" stroke-width="2" stroke-linecap="round" stroke-linejoin="round" aria-hidden="true"><polyline points="2,8 6,12 14,4"/></svg><span class="btn-label">Copy</span></button></div></div><div class="line-numbers">{}</div><div class="code-wrapper"><code>{}</code></div><div class="collapse-fade" aria-hidden="true"><span>Click to expand {} lines</span></div></pre>"#,
        class_attr,
        lang_display,
        wrap_button,
        collapse_button,
        line_numbers,
        highlighted_code,
        display_line_count
    )
}

fn format_paragraphs_with_headers(text: &str) -> String {
    let mut result = String::with_capacity(text.len() + (text.len() / 10));
    let mut header_count = 0;

    // Preprocess text to ensure headers are properly separated
    let preprocessed = preprocess_headers_for_paragraphs(text);
    let parts: Vec<&str> = preprocessed.split("\n\n").collect();

    for (i, part) in parts.iter().enumerate() {
        let trimmed = part.trim();

        if trimmed.is_empty() {
            continue;
        }

        // Check for headers first
        if let Some(header) = process_single_header(trimmed, &mut header_count) {
            result.push_str(&header);
        }
        // Check for blockquotes
        else if trimmed.lines().any(|line| line.trim().starts_with("> ")) {
            result.push_str(&process_single_blockquote(trimmed));
        } else if (trimmed.contains("{{FENCEDBLOCK") || trimmed.contains("<table>"))
            && !trimmed.starts_with("{{FENCEDBLOCK")
            && !trimmed.starts_with("<table>")
        {
            let lines: Vec<&str> = part.lines().collect();
            let mut current_paragraph = String::new();

            for line in lines {
                let line_trimmed = line.trim();

                if line_trimmed.starts_with("{{FENCEDBLOCK") || line_trimmed.starts_with("<table>")
                {
                    if !current_paragraph.is_empty() {
                        result.push_str(&format!("<p>{}</p>\n", current_paragraph.trim()));
                        current_paragraph.clear();
                    }
                    result.push_str(line_trimmed);
                    result.push('\n');
                } else if !line_trimmed.is_empty() {
                    if !current_paragraph.is_empty() {
                        current_paragraph.push_str("<br>");
                    }
                    current_paragraph.push_str(line_trimmed);
                }
            }

            if !current_paragraph.is_empty() {
                result.push_str(&format!("<p>{}</p>", current_paragraph.trim()));
            }
        } else if trimmed.starts_with("{{FENCEDBLOCK")
            || trimmed.starts_with("<img ")
            || trimmed.starts_with("<video ")
            || trimmed.starts_with("<table>")
        {
            result.push_str(trimmed);
        } else {
            let lines: Vec<&str> = part.lines().collect();
            let mut paragraph_content = String::new();

            for (j, line) in lines.iter().enumerate() {
                let trimmed_line = line.trim();
                if !trimmed_line.is_empty() {
                    paragraph_content.push_str(trimmed_line);
                    if j < lines.len() - 1
                        && lines
                            .get(j + 1)
                            .map_or(false, |next| !next.trim().is_empty())
                    {
                        paragraph_content.push_str("<br>");
                    }
                }
            }

            if !paragraph_content.is_empty() {
                result.push_str(&format!("<p>{}</p>", paragraph_content));
            }
        }

        if i < parts.len() - 1 && !result.is_empty() && !result.ends_with('\n') {
            result.push('\n');
        }
    }

    // Clean up empty paragraphs and excessive spacing
    result = result.replace("<p></p>", "");
    result = result.replace("\n\n\n", "\n\n");

    // Remove excessive br tags before tables - more aggressive cleanup
    let mut iterations = 0;
    while result.contains("<br><table>") && iterations < 50 {
        result = result.replace("<br><br>", "<br>");
        result = result.replace("<br><table>", "<table>");
        result = result.replace("<br>\n<table>", "\n<table>");
        iterations += 1;
    }

    result
}

fn process_dividers(content: &str) -> String {
    let mut result = String::new();

    for line in content.lines() {
        let trimmed = line.trim();

        if trimmed == "***" && line.chars().all(|c| c == '*' || c.is_whitespace()) {
            // Three stars divider - centered asterisks
            result.push_str("<div class=\"divider-stars\"><div class=\"asterisk\"><div class=\"center\"></div></div><div class=\"asterisk\"><div class=\"center\"></div></div><div class=\"asterisk\"><div class=\"center\"></div></div></div>");
        } else if trimmed == "-*-"
            && line
                .chars()
                .all(|c| c == '-' || c == '*' || c.is_whitespace())
        {
            // Single asterisk divider - centered single asterisk
            result.push_str("<div class=\"divider-asterisk\"><div class=\"center\"></div></div>");
        } else if trimmed == "---" && line.chars().all(|c| c == '-' || c.is_whitespace()) {
            // Horizontal thin divider
            result.push_str("<hr class=\"divider-thin\">");
        } else if trimmed == "===" && line.chars().all(|c| c == '=' || c.is_whitespace()) {
            // Horizontal double-line divider
            result.push_str("<hr class=\"divider-double\">");
        } else {
            result.push_str(line);
        }
        result.push('\n');
    }

    result
}

fn preprocess_headers_for_paragraphs(text: &str) -> String {
    let mut result = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i];
        let trimmed = line.trim();

        // Check if this line is a header
        if trimmed.starts_with("# ")
            || trimmed.starts_with("## ")
            || trimmed.starts_with("### ")
            || trimmed.starts_with("#### ")
        {
            // Add the header line
            result.push_str(line);
            result.push('\n');

            // Always add an extra newline after headers to ensure proper separation
            // This forces headers to be in their own paragraph blocks
            result.push('\n');
        } else {
            result.push_str(line);
            result.push('\n');
        }

        i += 1;
    }

    result
}

fn process_tables(text: &str) -> String {
    let mut result = String::new();
    let lines: Vec<&str> = text.lines().collect();
    let mut i = 0;

    while i < lines.len() {
        let line = lines[i].trim();

        // Check if this line looks like a table header (contains |)
        if line.contains('|') && line.len() > 0 {
            // Look for separator line
            if i + 1 < lines.len() {
                let separator = lines[i + 1].trim();
                if is_table_separator(separator) {
                    if !result.is_empty() && !result.ends_with("\n\n") {
                        while !result.ends_with('\n') {
                            result.push('\n');
                        }
                        result.push('\n');
                    }

                    let (table_html, lines_consumed) = parse_table(&lines[i..]);
                    result.push_str(&table_html);
                    i += lines_consumed;

                    // Guarantee a blank line after the table as well.
                    if !result.ends_with('\n') {
                        result.push('\n');
                    }
                    result.push('\n');
                    continue;
                }
            }
        }

        // Not a table line, add as is
        result.push_str(lines[i]);
        if i < lines.len() - 1 {
            result.push('\n');
        }
        i += 1;
    }

    result
}

fn is_table_separator(line: &str) -> bool {
    let line = line.trim();
    if line.is_empty() || !line.contains('|') {
        return false;
    }

    // Check if line contains only |, -, :, and spaces
    line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn parse_table(lines: &[&str]) -> (String, usize) {
    if lines.len() < 2 {
        return (String::new(), 0);
    }

    let header_line = lines[0].trim();
    let separator_line = lines[1].trim();

    // Parse header
    let headers = parse_table_row(header_line);
    let alignments = parse_table_alignments(separator_line);

    let mut table_html = String::from("<table>\n<thead>\n<tr>");
    for (i, header) in headers.iter().enumerate() {
        let style = match alignments.get(i).unwrap_or(&TableAlignment::Left) {
            TableAlignment::Left => "",
            TableAlignment::Center => " style=\"text-align: center\"",
            TableAlignment::Right => " style=\"text-align: right\"",
        };
        table_html.push_str(&format!("<th{}>{}</th>", style, header.trim()));
    }
    table_html.push_str("</tr>\n</thead>\n<tbody>\n");

    // Parse body rows
    let mut rows_processed = 2; // header + separator
    for line_idx in 2..lines.len() {
        let line = lines[line_idx].trim();
        if line.is_empty() || !line.contains('|') {
            break;
        }

        let cells = parse_table_row(line);
        table_html.push_str("<tr>");
        for (i, cell) in cells.iter().enumerate() {
            let style = match alignments.get(i).unwrap_or(&TableAlignment::Left) {
                TableAlignment::Left => "",
                TableAlignment::Center => " style=\"text-align: center\"",
                TableAlignment::Right => " style=\"text-align: right\"",
            };
            table_html.push_str(&format!("<td{}>{}</td>", style, cell.trim()));
        }
        table_html.push_str("</tr>\n");
        rows_processed += 1;
    }

    table_html.push_str("</tbody>\n</table>\n");
    (table_html, rows_processed)
}

fn parse_table_row(line: &str) -> Vec<String> {
    let line = line.trim();
    let line = if line.starts_with('|') {
        &line[1..]
    } else {
        line
    };
    let line = if line.ends_with('|') {
        &line[..line.len() - 1]
    } else {
        line
    };

    line.split('|').map(|s| s.trim().to_string()).collect()
}

#[derive(Debug, Clone)]
enum TableAlignment {
    Left,
    Center,
    Right,
}

fn parse_table_alignments(separator: &str) -> Vec<TableAlignment> {
    let cells = parse_table_row(separator);
    cells
        .iter()
        .map(|cell| {
            let cell = cell.trim();
            if cell.starts_with(':') && cell.ends_with(':') {
                TableAlignment::Center
            } else if cell.ends_with(':') {
                TableAlignment::Right
            } else {
                TableAlignment::Left
            }
        })
        .collect()
}

pub fn html_escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&#x27;")
}

// 从 start 起查找 ch 的下标，遇换行或越界则返回 None。
fn find_before_newline(chars: &[char], start: usize, ch: char) -> Option<usize> {
    (start..chars.len())
        .take_while(|&i| chars[i] != '\n')
        .find(|&i| chars[i] == ch)
}

fn find_link_destination_end(chars: &[char], start: usize) -> Option<usize> {
    let mut depth = 0;

    for i in start..chars.len() {
        match chars[i] {
            '\n' | '[' => return None,
            '(' => depth += 1,
            ')' if depth == 0 => return Some(i),
            ')' => depth -= 1,
            _ => {}
        }
    }

    None
}

// 将链接包裹的图片 [![alt](img)](link) 解包为纯图片 ![alt](img)，避免可点击图片的风险（代码块已在上游保护）。
fn unwrap_linked_images(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut result = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        // 仅在未转义、非 ![ 的 [ 处尝试匹配。
        let escaped = i > 0 && matches!(chars[i - 1], '!' | '\\');
        if chars[i] == '[' && !escaped {
            if let Some((image, end)) = match_linked_image(&chars, i) {
                result.push_str(&image);
                i = end + 1;
                continue;
            }
        }
        result.push(chars[i]);
        i += 1;
    }
    result
}

// 匹配 chars[start] 为 [ 处的 [![alt](img)](link)（标签须恰为单张图片），返回替换图片与结尾 ) 的下标。
fn match_linked_image(chars: &[char], start: usize) -> Option<(String, usize)> {
    // 内层图片 ![alt](img)：[ 后紧跟 ![，解析出 ]、) 位置。
    if chars.get(start + 1) != Some(&'!') || chars.get(start + 2) != Some(&'[') {
        return None;
    }
    let alt_end = find_before_newline(chars, start + 3, ']')?;
    if chars.get(alt_end + 1) != Some(&'(') {
        return None;
    }
    let img_end = find_before_newline(chars, alt_end + 2, ')')?;
    let img_url: String = chars[(alt_end + 2)..img_end].iter().collect();
    if img_url.trim().is_empty() {
        return None;
    }
    // 图片后须紧接标签的 ] 与外层链接的 (...)。
    if chars.get(img_end + 1) != Some(&']') || chars.get(img_end + 2) != Some(&'(') {
        return None;
    }
    let link_end = find_before_newline(chars, img_end + 3, ')')?;
    let alt: String = chars[(start + 3)..alt_end].iter().collect();
    Some((format!("![{}]({})", alt, img_url), link_end))
}

fn extract_media_syntax(text: &str) -> (String, Vec<String>) {
    let mut result = String::new();
    let mut media_blocks = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if i + 1 < chars.len() && chars[i] == '!' && chars[i + 1] == '[' {
            // Find closing bracket
            let mut bracket_end = None;
            let mut j = i + 2;
            while j < chars.len() && chars[j] != '\n' {
                if chars[j] == ']' {
                    bracket_end = Some(j);
                    break;
                }
                if chars[j] == '!' && j + 1 < chars.len() && chars[j + 1] == '[' {
                    break;
                }
                j += 1;
            }
            if let Some(b_end) = bracket_end {
                if b_end + 1 < chars.len() && chars[b_end + 1] == '(' {
                    let mut paren_end = None;
                    let mut k = b_end + 2;
                    while k < chars.len() && chars[k] != '\n' {
                        if chars[k] == ')' {
                            paren_end = Some(k);
                            break;
                        }
                        if chars[k] == '!' && k + 1 < chars.len() && chars[k + 1] == '[' {
                            break;
                        }
                        k += 1;
                    }
                    if let Some(p_end) = paren_end {
                        let raw: String = chars[i..=p_end].iter().collect();
                        let placeholder = format!("{{{{MEDIASYNTAX{}}}}}", media_blocks.len());
                        media_blocks.push(raw);
                        result.push_str(&placeholder);
                        i = p_end + 1;
                        continue;
                    }
                }
            }
        }
        result.push(chars[i]);
        i += 1;
    }

    (result, media_blocks)
}

fn restore_placeholders_linear(
    text: &str,
    open: &str,
    close: &str,
    mut render: impl FnMut(usize) -> Option<String>,
) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(pos) = rest.find(open) {
        let after = &rest[pos + open.len()..];
        let digits: String = after.chars().take_while(|c| c.is_ascii_digit()).collect();
        let tail = &after[digits.len()..];
        if let (Ok(index), true) = (digits.parse::<usize>(), tail.starts_with(close)) {
            if let Some(replacement) = render(index) {
                out.push_str(&rest[..pos]);
                out.push_str(&replacement);
                rest = &tail[close.len()..];
                continue;
            }
        }
        out.push_str(&rest[..pos + open.len()]);
        rest = after;
    }
    out.push_str(rest);
    out
}

fn restore_media_syntax(text: &str, media_blocks: &[String]) -> String {
    restore_placeholders_linear(text, "{{MEDIASYNTAX", "}}", |i| {
        media_blocks.get(i).cloned()
    })
}

fn extract_link_syntax(text: &str) -> (String, Vec<String>) {
    let mut result = String::new();
    let mut link_blocks = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '[' && !(i > 0 && chars[i - 1] == '!') {
            let mut bracket_end = None;
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '\n' {
                if chars[j] == ']' {
                    bracket_end = Some(j);
                    break;
                }
                if chars[j] == '[' {
                    break;
                }
                j += 1;
            }

            if let Some(b_end) = bracket_end {
                if b_end + 1 < chars.len() && chars[b_end + 1] == '(' {
                    let paren_end = find_link_destination_end(&chars, b_end + 2);
                    if let Some(p_end) = paren_end {
                        let raw: String = chars[i..=p_end].iter().collect();
                        let placeholder = format!("{{{{LINKSYNTAX{}}}}}", link_blocks.len());
                        link_blocks.push(raw);
                        result.push_str(&placeholder);
                        i = p_end + 1;
                        continue;
                    }
                }

                let inner: String = chars[(i + 1)..b_end].iter().collect();
                if inner.starts_with("http") {
                    let raw: String = chars[i..=b_end].iter().collect();
                    let placeholder = format!("{{{{LINKSYNTAX{}}}}}", link_blocks.len());
                    link_blocks.push(raw);
                    result.push_str(&placeholder);
                    i = b_end + 1;
                    continue;
                }
            }
        }

        result.push(chars[i]);
        i += 1;
    }

    (result, link_blocks)
}

fn restore_link_syntax(text: &str, link_blocks: &[String]) -> String {
    restore_placeholders_linear(text, "{{LINKSYNTAX", "}}", |i| link_blocks.get(i).cloned())
}

fn extract_code_blocks(text: &str) -> (String, Vec<String>) {
    let mut result = String::new();
    let mut code_blocks = Vec::new();
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '`' {
            // Look for closing backtick
            let start = i + 1;
            let mut end = None;

            for j in start..chars.len() {
                if chars[j] == '`' {
                    end = Some(j);
                    break;
                }
            }

            if let Some(end_pos) = end {
                let code_content: String = chars[start..end_pos].iter().collect();

                if !code_content.is_empty() && !code_content.contains('\n') {
                    let placeholder = format!("{{{{CODEBLOCK{}}}}}", code_blocks.len());
                    code_blocks.push(code_content);
                    result.push_str(&placeholder);
                    i = end_pos + 1;
                    continue;
                }
            }
        }

        result.push(chars[i]);
        i += 1;
    }

    (result, code_blocks)
}

fn restore_code_blocks(text: &str, code_blocks: &[String]) -> String {
    restore_placeholders_linear(text, "{{CODEBLOCK", "}}", |i| {
        code_blocks
            .get(i)
            .map(|c| format!("<code>{}</code>", html_escape(c)))
    })
}

fn process_comments(content: &str) -> String {
    let lines: Vec<&str> = content.lines().collect();
    let mut result = Vec::new();

    for line in lines {
        // Check if line starts with "// " (comment syntax)
        if line.trim_start().starts_with("// ") {
            // Skip comment lines - they won't appear in HTML output
            continue;
        } else {
            result.push(line);
        }
    }

    result.join("\n")
}

fn process_footnotes(content: &str) -> String {
    let mut result = String::new();
    let mut footnote_definitions = std::collections::HashMap::new();
    let mut footnote_counter = 0u32;
    let mut inline_footnote_counter = 0u32;

    // First pass: extract footnote definitions [^id]: text
    let lines: Vec<&str> = content.lines().collect();
    let mut content_lines = Vec::new();

    for line in &lines {
        let trimmed = line.trim();
        if trimmed.starts_with("[^") && trimmed.contains("]:") {
            if let Some(colon_pos) = trimmed.find("]:") {
                let id_part = &trimmed[2..colon_pos];
                let definition = trimmed[colon_pos + 2..].trim();
                footnote_definitions.insert(id_part.to_string(), definition.to_string());
            }
        } else {
            content_lines.push(*line);
        }
    }

    let content_text = content_lines.join("\n");
    let chars: Vec<char> = content_text.chars().collect();
    let mut i = 0;
    let mut footnote_references = Vec::new();
    let mut inline_footnotes = Vec::new();

    // Second pass: process footnote references and inline footnotes
    while i < chars.len() {
        if chars.len() >= 3 && i < chars.len() - 2 && chars[i] == '^' && chars[i + 1] == '[' {
            // Inline footnote: ^[text]
            let mut bracket_end = None;
            let mut j = i + 2;
            let mut bracket_depth = 1;

            while j < chars.len() && bracket_depth > 0 {
                if chars[j] == '[' {
                    bracket_depth += 1;
                } else if chars[j] == ']' {
                    bracket_depth -= 1;
                    if bracket_depth == 0 {
                        bracket_end = Some(j);
                        break;
                    }
                }
                j += 1;
            }

            if let Some(end_pos) = bracket_end {
                inline_footnote_counter += 1;
                let footnote_text: String = chars[(i + 2)..end_pos].iter().collect();
                let footnote_id = format!("ifn{}", inline_footnote_counter);

                inline_footnotes.push((footnote_id.clone(), footnote_text));

                // Use placeholder to avoid processing by other markdown processors
                result.push_str(&format!("XFOOTNOTEINLINEX{}XENDX", inline_footnote_counter));

                i = end_pos + 1;
                continue;
            }
        } else if chars.len() >= 4 && i < chars.len() - 3 && chars[i] == '[' && chars[i + 1] == '^'
        {
            // Reference footnote: [^id]
            let mut bracket_end = None;
            let mut j = i + 2;

            while j < chars.len() && chars[j] != '\n' {
                if chars[j] == ']' {
                    bracket_end = Some(j);
                    break;
                }
                j += 1;
            }

            if let Some(end_pos) = bracket_end {
                let footnote_id: String = chars[(i + 2)..end_pos].iter().collect();

                if footnote_definitions.contains_key(&footnote_id) {
                    footnote_counter += 1;
                    footnote_references.push((footnote_id.clone(), footnote_counter));

                    // Use placeholder to avoid processing by other markdown processors
                    result.push_str(&format!("XFOOTNOTEREFX{}XENDX", footnote_counter));

                    i = end_pos + 1;
                    continue;
                }
            }
        }

        result.push(chars[i]);
        i += 1;
    }

    result = restore_placeholders_linear(&result, "XFOOTNOTEREFX", "XENDX", |i| {
        (i >= 1 && i <= footnote_counter as usize).then(|| {
            format!(
                "<sup><a href=\"XHASHXFN{}\" id=\"fnref{}\">{}</a></sup>",
                i, i, i
            )
        })
    });

    result = restore_placeholders_linear(&result, "XFOOTNOTEINLINEX", "XENDX", |i| {
        (i >= 1 && i <= inline_footnote_counter as usize).then(|| {
            format!(
                "<sup><a href=\"XHASHXifn{}\" id=\"ifn{}ref\">{}</a></sup>",
                i, i, i
            )
        })
    });

    // Add footnotes section at the end if there are any footnotes
    if !footnote_references.is_empty() || !inline_footnotes.is_empty() {
        result.push_str("\n\nXFOOTNOTESECTIONSTARTX");

        // Add reference footnotes
        for (footnote_id, number) in footnote_references {
            if let Some(definition) = footnote_definitions.get(&footnote_id) {
                result.push_str(&format!(
                    "<li id=\"fn{}\">{} <a href=\"XHASHXfnref{}\" class=\"footnote-backref\">↩</a></li>",
                    number, definition, number
                ));
            }
        }

        // Add inline footnotes
        for (footnote_id, footnote_text) in inline_footnotes.iter() {
            result.push_str(&format!(
                "<li id=\"{}\">{} <a href=\"XHASHX{}ref\" class=\"footnote-backref\">↩</a></li>",
                footnote_id, footnote_text, footnote_id
            ));
        }

        result.push_str("XFOOTNOTESECTIONENDX");
    }

    result
}

fn restore_footnotes(text: &str) -> String {
    let mut result = text.to_string();

    // Replace footnote section placeholders
    result = result.replace(
        "XFOOTNOTESECTIONSTARTX",
        "<div class=\"footnotes\">\n<ol>\n",
    );
    result = result.replace("XFOOTNOTESECTIONENDX", "</ol>\n</div>");

    // Replace hash placeholders
    result = result.replace("XHASHX", "#");

    result
}

fn process_links_with_config(text: &str, config: &crate::config::Config) -> String {
    let mut result = String::with_capacity(text.len() + 1024);
    let chars: Vec<char> = text.chars().collect();
    let mut i = 0;

    while i < chars.len() {
        if chars[i] == '[' {
            // Find closing bracket
            let mut bracket_end = None;
            let mut j = i + 1;
            while j < chars.len() && chars[j] != '\n' {
                if chars[j] == ']' {
                    bracket_end = Some(j);
                    break;
                }
                if chars[j] == '[' {
                    break;
                }
                j += 1;
            }

            if let Some(bracket_end_idx) = bracket_end {
                // Check for [text](url) pattern
                if bracket_end_idx + 1 < chars.len() && chars[bracket_end_idx + 1] == '(' {
                    let paren_end = find_link_destination_end(&chars, bracket_end_idx + 2);

                    if let Some(paren_end_idx) = paren_end {
                        let link_text: String = chars[(i + 1)..bracket_end_idx].iter().collect();
                        let link_url: String =
                            chars[(bracket_end_idx + 2)..paren_end_idx].iter().collect();

                        if !link_text.is_empty()
                            && !link_url.is_empty()
                            && link_url.len() <= config.security.max_url_length
                        {
                            result.push_str("<a href=\"");
                            result.push_str(&link_url);
                            if config.security.external_link_security && !link_url.starts_with('#')
                            {
                                result.push_str("\" target=\"_blank\">");
                            } else {
                                result.push_str("\">");
                            }
                            result.push_str(&link_text);
                            result.push_str("</a>");
                            i = paren_end_idx + 1;
                            continue;
                        }
                    }
                }

                // Check for [url] pattern (bare URL in brackets)
                let link_url: String = chars[(i + 1)..bracket_end_idx].iter().collect();
                if link_url.len() <= config.security.max_url_length && link_url.starts_with("http")
                {
                    result.push_str("<a href=\"");
                    result.push_str(&link_url);
                    if config.security.external_link_security && !link_url.starts_with('#') {
                        result.push_str("\" target=\"_blank\">");
                    } else {
                        result.push_str("\">");
                    }
                    result.push_str(&link_url);
                    result.push_str("</a>");
                    i = bracket_end_idx + 1;
                    continue;
                }
            }
        }

        // No pattern matched, add current character
        result.push(chars[i]);
        i += 1;
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_img_internal_host_src_is_stripped() {
        let out = render_markdown("<img src=\"http://127.0.0.1:9123/probe.png\">");
        assert!(
            !out.contains("127.0.0.1"),
            "internal host leaked via raw <img>: {out}"
        );
    }

    #[test]
    fn raw_video_source_internal_host_src_is_stripped() {
        let out = render_markdown(
            "<video controls><source src=\"http://169.254.169.254/latest/meta-data/\" type=\"video/mp4\"></video>",
        );
        assert!(
            !out.contains("169.254.169.254"),
            "internal host leaked via raw <source>: {out}"
        );
    }

    #[test]
    fn raw_img_private_lan_host_src_is_stripped() {
        for host in ["192.168.1.1", "10.0.0.1", "172.16.0.1", "localhost"] {
            let input = format!("<img src=\"http://{host}/probe.png\">");
            let out = render_markdown(&input);
            assert!(
                !out.contains(host),
                "internal host {host} leaked via raw <img>: {out}"
            );
        }
    }

    #[test]
    fn markdown_img_internal_host_is_not_rendered() {
        let out = render_markdown("![ctl](http://127.0.0.1:9123/probe.png)");
        assert!(
            !out.contains("<img"),
            "markdown path should not emit img for internal host: {out}"
        );
    }

    #[test]
    fn normalized_urls_blocked() {
        for url in [
            r"http:\\127.0.0.1:9123/probe.png",
            r"/\127.0.0.1:9123/probe.png",
            r"\\127.0.0.1:9123/probe.png",
            "/\t/127.0.0.1:9123/probe.png",
        ] {
            for input in [format!("![x]({url})"), format!("<img src=\"{url}\">")] {
                let out = render_markdown(&input);
                assert!(
                    !out.contains("src=") && !out.contains("127.0.0.1"),
                    "internal host leaked via {url:?}: {out}"
                );
            }
        }
    }

    #[test]
    fn unsafe_styles_blocked() {
        for style in [
            "display:block;width:1px;height:1px;background:url(http://127.0.0.1:9123/probe.png)",
            "position:fixed;inset:0;background:white;z-index:9999",
        ] {
            let out = render_markdown(&format!("<span style=\"{style}\">x</span>"));
            assert!(!out.contains("style="), "unsafe CSS was preserved: {out}");
        }
    }

    #[test]
    fn generated_styles_allowed() {
        for (input, expected) in [
            (
                "![x](https://example.com/video.mp4)",
                "style=\"width: 100%;\"",
            ),
            (
                "| Left | Right |\n|:-----|------:|\n| a | b |",
                "style=\"text-align: right\"",
            ),
            ("```rust\nfn main() {}\n```", "<span style=\"color:#"),
        ] {
            let out = render_markdown(input);
            assert!(out.contains(expected), "generated style was removed: {out}");
        }
    }

    #[test]
    fn raw_img_public_host_src_is_preserved() {
        let out = render_markdown("<img src=\"https://example.com/photo.png\">");
        assert!(
            out.contains("https://example.com/photo.png"),
            "public host should be preserved: {out}"
        );
    }

    #[test]
    fn test_forged_placeholders_do_not_amplify_output() {
        let input = format!("`{}` {}", "A".repeat(1000), "{{CODEBLOCK0}}".repeat(500));
        let out = render_markdown(&input);
        assert_eq!(out.matches(&"A".repeat(1000)).count(), 1);
        assert!(out.len() < input.len() * 3);
    }

    #[test]
    fn test_forged_footnote_placeholders() {
        let out = render_markdown(&"XFOOTNOTEREFX1XENDX".repeat(100));
        assert!(!out.contains("<sup><a href="));
        assert!(out.len() < 10_000);
    }

    #[test]
    fn test_linked_image_unwraps_to_plain_image() {
        // `[![alt](img)](link)` must render as a plain, non-clickable image and
        // must not leak a `{{MEDIASYNTAX..}}` placeholder.
        let same =
            render_markdown("[![Mountains](https://img.test/a.png)](https://img.test/a.png)");
        assert!(same.contains("<img src=\"https://img.test/a.png\" alt=\"Mountains\">"));
        assert!(!same.contains("MEDIASYNTAX"));
        assert!(!same.contains("<a "));

        // Ghost pattern: link points at a larger asset; we keep the displayed image.
        let ghost =
            render_markdown("[![A cat](https://img.test/small.jpg)](https://img.test/large.jpg)");
        assert!(ghost.contains("<img src=\"https://img.test/small.jpg\" alt=\"A cat\">"));
        assert!(!ghost.contains("https://img.test/large.jpg"));
        assert!(!ghost.contains("<a "));
    }

    #[test]
    fn test_linked_image_no_alt_and_inline_and_multiple() {
        let no_alt = render_markdown("[![](https://img.test/b.png)](https://img.test/b-big.png)");
        assert!(no_alt.contains("<img src=\"https://img.test/b.png\" alt=\"\">"));
        assert!(!no_alt.contains("MEDIASYNTAX"));

        let inline = render_markdown(
            "Here is [![pup](https://img.test/c.png)](https://img.test/c.png) sitting.",
        );
        assert!(inline.contains("<img src=\"https://img.test/c.png\" alt=\"pup\">"));
        assert!(!inline.contains("MEDIASYNTAX"));

        let two = render_markdown(
            "[![one](https://img.test/1.png)](https://img.test/1.png) [![two](https://img.test/2.png)](https://img.test/2.png)",
        );
        assert!(two.contains("alt=\"one\""));
        assert!(two.contains("alt=\"two\""));
        assert!(!two.contains("MEDIASYNTAX"));
    }

    #[test]
    fn test_linked_video_unwraps_to_player() {
        let out =
            render_markdown("[![A video](https://v.test/small.mp4)](https://v.test/large.mp4)");
        assert!(out.contains("<video"));
        assert!(out.contains("src=\"https://v.test/small.mp4\""));
        assert!(!out.contains("<a "));
        assert!(!out.contains("MEDIASYNTAX"));
    }

    #[test]
    fn test_unwrap_leaves_other_constructs_untouched() {
        // Plain image stays an image.
        let img = render_markdown("![A plain image](https://img.test/plain.png)");
        assert!(img.contains("<img src=\"https://img.test/plain.png\" alt=\"A plain image\">"));

        // Regular text link stays a link.
        let link = render_markdown("[A regular link](https://example.com)");
        assert!(link.contains("<a href=\"https://example.com\""));
        assert!(link.contains(">A regular link</a>"));

        // Bare bracket link stays a link.
        let bare = render_markdown("[https://example.com]");
        assert!(bare.contains("<a href=\"https://example.com\""));

        // Image syntax inside code is left literal.
        let fence =
            render_markdown("```md\n[![x](https://img.test/x.png)](https://img.test/x.png)\n```");
        assert!(fence.contains("[![x](https://img.test/x.png)](https://img.test/x.png)"));
        let inline_code = render_markdown(
            "Inline `[![x](https://img.test/x.png)](https://img.test/x.png)` sample.",
        );
        assert!(inline_code
            .contains("<code>[![x](https://img.test/x.png)](https://img.test/x.png)</code>"));
    }

    #[test]
    fn test_unwrap_linked_images_fn() {
        assert_eq!(
            unwrap_linked_images("[![a](https://i/a.png)](https://i/a.png)"),
            "![a](https://i/a.png)"
        );
        // Different link target: keep the image's own url, drop the link.
        assert_eq!(
            unwrap_linked_images("[![a](https://i/a.png)](https://i/big.png)"),
            "![a](https://i/a.png)"
        );
        // Not a pure image label: left untouched.
        assert_eq!(
            unwrap_linked_images("[![a](https://i/a.png) text](https://l)"),
            "[![a](https://i/a.png) text](https://l)"
        );
        // Escaped opening bracket: left untouched.
        assert_eq!(
            unwrap_linked_images("\\[![a](https://i/a.png)](https://l)"),
            "\\[![a](https://i/a.png)](https://l)"
        );
        // Plain image and plain link: unchanged.
        assert_eq!(
            unwrap_linked_images("![a](https://i/a.png)"),
            "![a](https://i/a.png)"
        );
        assert_eq!(
            unwrap_linked_images("[label](https://l)"),
            "[label](https://l)"
        );
    }

    #[test]
    fn test_basic_formatting() {
        assert_eq!(
            render_markdown("*italic* text").contains("<em>italic</em>"),
            true
        );
        assert_eq!(
            render_markdown("**bold** text").contains("<strong>bold</strong>"),
            true
        );
        assert_eq!(
            render_markdown("_underline_ text").contains("<u>underline</u>"),
            true
        );
        assert_eq!(
            render_markdown("==highlight== text").contains("<mark>highlight</mark>"),
            true
        );
    }

    #[test]
    fn test_highlighting_with_mixed_formatting() {
        // Test highlighting mixed with other formatting
        let mixed = "This has ==highlighted== text with **bold** and *italic* formatting.";
        let result = render_markdown(mixed);
        assert!(result.contains("<mark>highlighted</mark>"));
        assert!(result.contains("<strong>bold</strong>"));
        assert!(result.contains("<em>italic</em>"));

        // Test nested highlighting scenarios
        let complex = "==This is ==nested== highlighting== and normal text.";
        let complex_result = render_markdown(complex);
        assert!(complex_result.contains("<mark>"));
    }

    #[test]
    fn test_unicode_handling() {
        let japanese = "渋い美しさ *bold* text";
        let result = render_markdown(japanese);
        assert!(result.contains("渋い美しさ"));
        assert!(result.contains("<em>bold</em>"));
    }

    #[test]
    fn test_links() {
        let text = "[Google](https://google.com)";
        let result = render_markdown(text);

        assert!(result.contains("<a href=\"https://google.com\""));
        assert!(result.contains("target=\"_blank\""));
        assert!(result.contains("rel=\"noopener noreferrer\""));
        assert!(result.contains(">Google</a>"));
    }

    #[test]
    fn test_links_with_balanced_parentheses_in_url() {
        let url = "https://chem.libretexts.org/Bookshelves/Physical_and_Theoretical_Chemistry_Textbook_Maps/Supplemental_Modules_(Physical_and_Theoretical_Chemistry)/Acids_and_Bases/Acid_Base_Reactions/Neutralization";
        let result = render_markdown(&format!("[{url}]({url})"));

        assert!(result.contains(&format!("href=\"{url}\"")), "{result}");
        assert!(result.contains(&format!(">{url}</a>")), "{result}");
    }

    #[test]
    fn test_simple_links() {
        let text = "[https://example.com]";
        let result = render_markdown(text);

        assert!(result.contains("<a href=\"https://example.com\""));
        assert!(result.contains("target=\"_blank\""));
        assert!(result.contains("rel=\"noopener noreferrer\""));
        assert!(result.contains(">https://example.com</a>"));
    }

    #[test]
    fn test_same_page_anchor_opens_same_tab() {
        // jump in page
        let result = render_markdown("[Jump to top](#h1)");

        assert!(result.contains("<a href=\"#h1\""));
        assert!(!result.contains("target=\"_blank\""));
        assert!(result.contains(">Jump to top</a>"));

        // new tab
        let external = render_markdown("[External](https://example.com)");
        assert!(external.contains("target=\"_blank\""));
    }

    #[test]
    fn test_urls_with_underscores() {
        let text =
            "[Article](https://unsigned.io/articles/2022_02_02_surveillance-and-your-soul.html)";
        let result = render_markdown(text);
        assert!(result.contains(
            "href=\"https://unsigned.io/articles/2022_02_02_surveillance-and-your-soul.html\""
        ));
        assert!(!result.contains("<u>"));
        assert!(!result.contains("</u>"));

        let text2 = "[https://example.com/some_path_with_underscores]";
        let result2 = render_markdown(text2);
        assert!(result2.contains("href=\"https://example.com/some_path_with_underscores\""));
        assert!(!result2.contains("<u>"));

        let text3 = "[my_link_text](https://example.com)";
        let result3 = render_markdown(text3);
        assert!(result3.contains(">my_link_text</a>"));
        assert!(!result3.contains("<u>"));
    }

    #[test]
    fn test_secret_text() {
        let text = "#secret message#";
        let result = render_markdown(text);
        assert!(result.contains("<span class=\"secret\">secret message</span>"));
    }

    #[test]
    fn test_code() {
        let text = "`code block`";
        let result = render_markdown(text);
        assert!(result.contains("<code>code block</code>"));
    }

    #[test]
    fn test_code_literal_rendering() {
        // Test that markdown inside code blocks is not processed
        let text = "`(link text)[https://example.com]`";
        let result = render_markdown(text);

        assert!(result.contains("<code>(link text)[https://example.com]</code>"));
        assert!(!result.contains("<a href"));

        // Test with various markdown elements inside code
        let text2 = "`*bold* **italic** _underline_ ~strike~`";
        let result2 = render_markdown(text2);

        assert!(result2.contains("<code>*bold* **italic** _underline_ ~strike~</code>"));
        assert!(!result2.contains("<strong>"));
        assert!(!result2.contains("<em>"));
        assert!(!result2.contains("<u>"));
        assert!(!result2.contains("<del>"));

        // Test code block mixed with regular markdown
        let text3 = "This is *bold* and `this is code with *asterisks*` and more *bold*.";
        let result3 = render_markdown(text3);
        assert!(result3.contains("<em>bold</em>"));
        assert!(result3.contains("<code>this is code with *asterisks*</code>"));
        // The asterisks inside code should NOT become <strong> tags
        assert!(!result3.contains("<code>this is code with <em>asterisks</em></code>"));

        // Test adjacent backticks with content
        let text4 = "Test `first` and `second` code blocks";
        let result4 = render_markdown(text4);
        assert!(result4.contains("<code>first</code>"));
        assert!(result4.contains("<code>second</code>"));
    }

    #[test]
    fn test_inline_code_on_separate_lines_gets_line_breaks() {
        let text = "`int`\n`fuck`\n`whatever`";
        let result = render_markdown(text);

        assert!(result.contains("<code>int</code>"));
        assert!(result.contains("<code>fuck</code>"));
        assert!(result.contains("<code>whatever</code>"));
        assert!(result.contains("<code>int</code><br><code>fuck</code>"));
        assert!(result.contains("<code>fuck</code><br><code>whatever</code>"));
        assert!(!result.contains("<code>int</code><code>fuck</code>"));
    }

    #[test]
    fn test_mixed_text_and_inline_code_lines_get_line_breaks() {
        let text = "B\nC\n`int`\n`fuck`";
        let result = render_markdown(text);

        assert!(result.contains("B<br>C<br><code>int</code><br><code>fuck</code>"));
    }

    #[test]
    fn test_malicious_inline_code_on_separate_lines_is_neutralized() {
        let text = "`<script>alert('xss')</script>`\n`<img src=x onerror=alert(1)>`\n`</code><script>alert('escape')</script><code>`";
        let result = render_markdown(text);

        assert!(result.contains("<code>&lt;script&gt;alert('xss')&lt;/script&gt;</code>"));
        assert!(result.contains("<code>&lt;img src=x onerror=alert(1)&gt;</code>"));
        assert!(result.contains(
            "<code>&lt;/code&gt;&lt;script&gt;alert('escape')&lt;/script&gt;&lt;code&gt;</code>"
        ));

        assert!(!result.contains("<script>"));
        assert!(!result.contains("<img "));

        assert!(result.matches("<br>").count() >= 2);
    }

    #[test]
    fn test_markdown_inside_inline_code_on_lines_stays_literal() {
        let text = "`**not bold**`\n`[not a link](https://example.com)`\n`# not a header`";
        let result = render_markdown(text);

        assert!(result.contains("<code>**not bold**</code>"));
        assert!(result.contains("<code>[not a link](https://example.com)</code>"));
        assert!(result.contains("<code># not a header</code>"));
        assert!(!result.contains("<strong>"));
        assert!(!result.contains("<a href"));
        assert!(!result.contains("<h1"));
    }

    #[test]
    fn test_fenced_code_blocks() {
        // Test basic fenced code block
        let text = "```json\n{\"key\": \"value\"}\n```";
        let result = render_markdown(text);
        assert_code_block_structure(&result, Some("json"), true);
        assert!(result.contains("key"));
        assert!(result.contains("value"));

        // Test Python code block
        let text_py = "```py\nprint('hello world')\n```";
        let result_py = render_markdown(text_py);
        assert_code_block_structure(&result_py, Some("python"), true);
        assert!(result_py.contains("print"));
        assert!(result_py.contains("hello world"));

        // Test JavaScript code block
        let text_js = "```js\nconsole.log('hello');\n```";
        let result_js = render_markdown(text_js);
        assert_code_block_structure(&result_js, Some("javascript"), true);
        assert!(result_js.contains("console"));
        assert!(result_js.contains("log"));
        assert!(result_js.contains("hello"));

        // Test code block without language
        let text_no_lang = "```\nsome code\n```";
        let result_no_lang = render_markdown(text_no_lang);
        assert_code_block_structure(&result_no_lang, None, true);
        assert!(result_no_lang.contains("some code"));
        assert!(!result_no_lang.contains("code-language"));

        // Test multiline code block
        let text_multi = "```rust\nfn main() {\n    println!(\"Hello, world!\");\n}\n```";
        let result_multi = render_markdown(text_multi);
        assert_code_block_structure(&result_multi, Some("rust"), true);
        assert!(result_multi.contains("fn"));
        assert!(result_multi.contains("main"));
        assert!(result_multi.contains("println"));
    }

    #[test]
    fn test_fenced_code_blocks_no_markdown_processing() {
        // Test that markdown inside fenced code blocks is not processed
        let text =
            "```js\nconst message = \"*bold* **italic** _underline_\";\nconsole.log(message);\n```";
        let result = render_markdown(text);

        // Should contain raw markdown characters, not HTML tags
        assert!(result.contains("*bold* **italic** _underline_"));
        assert!(!result.contains("<strong>"));
        assert!(!result.contains("<em>"));
        assert!(!result.contains("<u>"));

        // Test with various markdown elements
        let complex = "```python\n# This is *not* **processed**\ndef test():\n    print(\"[not a link](http://example.com)\")\n    return ~strikethrough~ and ^superscript^\n```";
        let complex_result = render_markdown(complex);

        assert!(complex_result.contains("*not* **processed**"));
        assert!(complex_result.contains("[not a link](http://example.com)"));
        assert!(complex_result.contains("~strikethrough~"));
        assert!(complex_result.contains("^superscript^"));
        assert!(!complex_result.contains("<a href"));
        assert!(!complex_result.contains("<del>"));
        assert!(!complex_result.contains("<sup>"));
    }

    #[test]
    fn test_sanitize_text() {
        let malicious_text = "<script>alert('xss')</script>Hello World";
        let sanitized = sanitize_text(&malicious_text);
        assert_eq!(sanitized, "Hello World");

        let various_tags = "<b>Bold</b><i>Italic</i><script>alert('xss')</script>Clean Text";
        let sanitized_tags = sanitize_text(&various_tags);
        assert_eq!(sanitized_tags, "BoldItalicClean Text");

        let clean_text = "Just normal text";
        let sanitized_clean = sanitize_text(&clean_text);
        assert_eq!(sanitized_clean, "Just normal text");

        // Test long text (no truncation)
        let long_text = "This is a very long text that should be truncated";
        let sanitized = sanitize_text(&long_text);
        assert_eq!(
            sanitized,
            "This is a very long text that should be truncated"
        );

        assert_eq!(sanitize_text("Line1\nLine2"), "Line1 Line2");
        assert_eq!(sanitize_text("Line1\r\nLine2"), "Line1 Line2");
        assert_eq!(sanitize_text("A\n\nB"), "A  B");
        assert_eq!(sanitize_text("No newlines"), "No newlines");

        assert_eq!(sanitize_text("Tom & Jerry"), "Tom & Jerry");
        assert_eq!(sanitize_text("5 > 3 and 2 < 4"), "5 > 3 and 2 < 4");
        assert_eq!(sanitize_text("She said \"hello\""), "She said \"hello\"");
        assert_eq!(sanitize_text("O'Brien"), "O'Brien");
        assert_eq!(sanitize_text("100%"), "100%");

        assert_eq!(sanitize_text("§1.2 Legal"), "§1.2 Legal");
        assert_eq!(sanitize_text("Δx = 5"), "Δx = 5");
        assert_eq!(sanitize_text("∑∏∫√∞≈≠≤≥"), "∑∏∫√∞≈≠≤≥");
        assert_eq!(sanitize_text("£100 €200 ¥300 ₹400"), "£100 €200 ¥300 ₹400");
        assert_eq!(sanitize_text("© 2024 ® ™"), "© 2024 ® ™");
        assert_eq!(sanitize_text("α β γ δ ε ζ η θ"), "α β γ δ ε ζ η θ");
        assert_eq!(sanitize_text("° ± × ÷ µ ¶ · ¿ ¡"), "° ± × ÷ µ ¶ · ¿ ¡");
        assert_eq!(sanitize_text("† ‡ • … — – ‹ › « »"), "† ‡ • … — – ‹ › « »");
        assert_eq!(sanitize_text("π ≈ 3.14159"), "π ≈ 3.14159");
        assert_eq!(sanitize_text("f(x) = x² + 2x + 1"), "f(x) = x² + 2x + 1");
        assert_eq!(sanitize_text("∀x ∈ ℝ: x² ≥ 0"), "∀x ∈ ℝ: x² ≥ 0");
        assert_eq!(sanitize_text("¼ ½ ¾ ⅓ ⅔"), "¼ ½ ¾ ⅓ ⅔");
        assert_eq!(sanitize_text("→ ← ↑ ↓ ↔ ⇒ ⇐"), "→ ← ↑ ↓ ↔ ⇒ ⇐");
        assert_eq!(sanitize_text("♠ ♣ ♥ ♦ ♩ ♪ ♫"), "♠ ♣ ♥ ♦ ♩ ♪ ♫");
        assert_eq!(sanitize_text("☀ ☁ ☂ ★ ☆ ✓ ✗"), "☀ ☁ ☂ ★ ☆ ✓ ✗");
    }

    #[test]
    fn test_sanitize_language() {
        assert_eq!(sanitize_language("javascript"), "javascript");
        assert_eq!(sanitize_language("c++"), "c++");
        assert_eq!(sanitize_language("c#"), "c#");
        assert_eq!(sanitize_language("f#"), "f#");
        assert_eq!(sanitize_language("objective-c"), "objective-c");
        assert_eq!(sanitize_language("emacs-lisp"), "emacs-lisp");

        assert_eq!(
            sanitize_language("<script>alert('xss')</script>"),
            "scriptalertxsss"
        );
        assert_eq!(sanitize_language("python; rm -rf /"), "pythonrm-rf");
        assert_eq!(
            sanitize_language("js</style><script>evil()</script>"),
            "jsstylescriptev"
        );
        assert_eq!(
            sanitize_language("bash && curl evil.com"),
            "bashcurlevilcom"
        );
        assert_eq!(sanitize_language("JAVASCRIPT"), "javascript");

        assert_eq!(sanitize_language(""), "");
        assert_eq!(sanitize_language("   python   "), "python");
        assert_eq!(sanitize_language("python3.9"), "python39");

        // Test truncation
        assert_eq!(
            sanitize_language("verylonglanguagename12345"),
            "verylonglanguag"
        );
        assert_eq!(
            sanitize_language("superlonglanguagename"),
            "superlonglangua"
        );
    }

    #[test]
    fn test_malicious_language_code_blocks() {
        let malicious_code = r#"```<script>alert('xss')</script>
console.log('test');
```"#;
        let result = render_markdown(malicious_code);
        assert_code_block_structure(&result, Some("scriptalertxsss"), true);
        assert!(result.contains("console"));
        assert!(result.contains("log"));
        assert!(result.contains("test"));
        assert!(!result.contains("<script>"));

        let injection_code = r#"```python; rm -rf /
print("hello")
```"#;
        let result2 = render_markdown(injection_code);
        assert_code_block_structure(&result2, Some("pythonrm-rf"), true);
        assert!(result2.contains("print"));
        assert!(result2.contains("hello"));
        assert!(!result2.contains("rm -rf"));

        let html_injection = r#"```js</style><script>evil()
var x = 1;
```"#;
        let result3 = render_markdown(html_injection);
        assert_code_block_structure(&result3, Some("jsstylescriptev"), true);
        assert!(result3.contains("var"));
        assert!(result3.contains("x"));
        assert!(!result3.contains("</style>"));
        assert!(!result3.contains("<script>evil()"));
    }

    #[test]
    fn test_legitimate_special_character_languages() {
        let valid_langs = [
            ("c++", "cpp"),
            ("c#", "csharp"),
            ("f#", "fsharp"),
            ("objective-c", "objective-c"),
            ("emacs-lisp", "emacs-lisp"),
        ];

        for (input, mapped_output) in valid_langs {
            let sanitized = sanitize_language(input);
            assert!(!sanitized.contains("<"));
            assert!(!sanitized.contains(">"));

            let code = format!("```{}\ntest code\n```", input);
            let result = render_markdown(&code);
            assert!(result.contains(&format!("code-language\">{}", mapped_output.to_uppercase())));
        }
    }

    #[test]
    fn test_theme_configuration() {
        // Test with valid theme
        let config = crate::config::Config {
            code_blocks: crate::config::CodeBlocks {
                syntax_highlighting: "Solarized (light)".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };

        let code = "```rust\nlet x = 5;\n```";
        let result = render_markdown_with_config(code, &config);
        assert_code_block_structure(&result, Some("rust"), true);
        assert!(result.contains("let"));
        assert!(result.contains("x"));
        assert!(result.contains("5"));

        // Test with invalid theme (should fall back to default)
        let invalid_config = crate::config::Config {
            code_blocks: crate::config::CodeBlocks {
                syntax_highlighting: "NonExistentTheme".to_string(),
                ..Default::default()
            },
            ..Default::default()
        };

        let invalid_result = render_markdown_with_config(code, &invalid_config);
        assert_code_block_structure(&invalid_result, Some("rust"), true);
        assert!(invalid_result.contains("let"));
        assert!(invalid_result.contains("x"));
        assert!(invalid_result.contains("5"));
    }

    #[test]
    fn test_markdown_lists() {
        // Test unordered lists (bulleted)
        let bulleted = "- First item\n- Second item\n- Third item";
        let result = render_markdown(bulleted);
        assert!(result.contains("<ul>"));
        assert!(result.contains("<li>First item</li>"));
        assert!(result.contains("<li>Second item</li>"));
        assert!(result.contains("<li>Third item</li>"));
        assert!(result.contains("</ul>"));

        // Test ordered lists (numbered)
        let numbered = "1. First step\n2. Second step\n3. Third step";
        let numbered_result = render_markdown(numbered);
        assert!(numbered_result.contains("<ol>"));
        assert!(numbered_result.contains("<li>First step</li>"));
        assert!(numbered_result.contains("<li>Second step</li>"));
        assert!(numbered_result.contains("<li>Third step</li>"));
        assert!(numbered_result.contains("</ol>"));

        // Test mixed list markers (*, +, -)
        let mixed = "* Asterisk item\n+ Plus item\n- Dash item";
        let mixed_result = render_markdown(mixed);
        assert!(mixed_result.contains("<ul>"));
        assert!(mixed_result.contains("<li>Asterisk item</li>"));
        assert!(mixed_result.contains("<li>Plus item</li>"));
        assert!(mixed_result.contains("<li>Dash item</li>"));

        // Test that regular text is not affected
        let not_list = "This is just text\nWith multiple lines\nBut no list markers";
        let not_list_result = render_markdown(not_list);
        assert!(!not_list_result.contains("<ul>"));
        assert!(!not_list_result.contains("<ol>"));
        assert!(!not_list_result.contains("<li>"));
    }

    #[test]
    fn test_markdown_task_lists() {
        let tasks = "- [ ] Todo item\n- [x] Done item\n- [X] Also done";
        let result = render_markdown(tasks);
        assert!(result.contains("<ul class=\"contains-task-list\">"));
        assert!(result.contains("<li class=\"task-list-item\">"));
        assert!(result.contains("<input type=\"checkbox\"> Todo item"));
        assert!(result.contains("<input type=\"checkbox\" checked=\"\"> Done item"));
        assert!(result.contains("<input type=\"checkbox\" checked=\"\"> Also done"));

        let plain = "- Regular item";
        let plain_result = render_markdown(plain);
        assert!(plain_result.contains("<ul>"));
        assert!(!plain_result.contains("task-list-item"));
        assert!(!plain_result.contains("checkbox"));

        let bracketed = "- [abc] item";
        let bracketed_result = render_markdown(bracketed);
        assert!(!bracketed_result.contains("<input"));
        assert!(bracketed_result.contains("<li>[abc] item</li>"));
    }

    #[test]
    fn test_task_list_marker_validation() {
        // Valid: `- [ ]` and `- [x]` produce checkboxes.
        for valid in ["- [ ] test", "- [x] test"] {
            let out = render_markdown(valid);
            assert!(out.contains("<input"), "expected checkbox for {valid:?}");
        }

        // Invalid: no space after the dash means it isn't even a list item.
        for not_a_list in ["-[] test", "-[]test"] {
            let out = render_markdown(not_a_list);
            assert!(!out.contains("<li"), "{not_a_list:?} must not be a list");
            assert!(!out.contains("<input"));
        }

        // Invalid: empty brackets / missing space are plain list items, no checkbox.
        for no_checkbox in ["- [] test", "- []test"] {
            let out = render_markdown(no_checkbox);
            assert!(
                out.contains("<li>"),
                "{no_checkbox:?} should be a plain item"
            );
            assert!(
                !out.contains("<input"),
                "{no_checkbox:?} must not have a checkbox"
            );
        }
    }

    #[test]
    fn test_nested_task_lists() {
        // Nested checkboxes work like nested lists: indentation creates a child <ul>.
        let input = "- [ ] Parent\n  - [x] Child done\n  - [ ] Child todo";
        let result = render_markdown(input);

        // Outer and inner lists both carry the task-list class.
        assert_eq!(
            result.matches("<ul class=\"contains-task-list\">").count(),
            2
        );
        assert!(result.contains("<input type=\"checkbox\"> Parent"));
        assert!(result.contains("<input type=\"checkbox\" checked=\"\"> Child done"));
        assert!(result.contains("<input type=\"checkbox\"> Child todo"));

        // A task list can nest a plain bullet list and vice versa.
        let mixed = "- [ ] Task\n  - Plain child";
        let mixed_result = render_markdown(mixed);
        assert!(mixed_result.contains("<input"));
        assert!(mixed_result.contains("<li>Plain child</li>"));
    }

    #[test]
    fn test_nested_ordered_lists() {
        let input = "1. This is neat\n2. Hello world\n  3. nesting is cool\n  4. what else can\n5. one do with nesting?\n  6. Not sure";
        let result = render_markdown(input);

        assert!(result.contains("<li>This is neat</li>"));
        assert!(result.contains("<li>one do with nesting?<ol start=\"6\">"));
        assert!(result.contains("<li>Hello world<ol start=\"3\">"));
        assert!(result.contains("<li>nesting is cool</li>"));
        assert!(result.contains("<li>what else can</li>"));
        assert!(result.contains("<li>Not sure</li>"));

        assert!(result.contains(
            "<li>Hello world<ol start=\"3\"><li>nesting is cool</li><li>what else can</li></ol></li>"
        ));
        assert!(
            result.contains("<li>one do with nesting?<ol start=\"6\"><li>Not sure</li></ol></li>")
        );
    }

    #[test]
    fn test_ordered_list_start_value() {
        let from_one = render_markdown("1. first\n2. second");
        assert!(from_one.contains("<ol><li>first</li><li>second</li></ol>"));
        assert!(!from_one.contains("start="));

        let from_two = render_markdown("2. two\n3. three\n4. four");
        assert!(from_two.contains("<ol start=\"2\"><li>two</li><li>three</li><li>four</li></ol>"));

        let standalone = render_markdown("3. lonely");
        assert!(standalone.contains("<ol start=\"3\"><li>lonely</li></ol>"));
    }

    #[test]
    fn test_nested_bulleted_lists() {
        let input = "* this is neat\n  * wow you can nest these too!\n  * woah\n* huh nested bullets!\n* whats up with that\n  * yay!\n  * wow";
        let result = render_markdown(input);

        assert!(result.contains(
            "<li>this is neat<ul><li>wow you can nest these too!</li><li>woah</li></ul></li>"
        ));
        assert!(result.contains("<li>huh nested bullets!</li>"));
        assert!(result.contains("<li>whats up with that<ul><li>yay!</li><li>wow</li></ul></li>"));
    }

    #[test]
    fn test_deeply_nested_lists() {
        let input = "- a\n  - b\n    - c\n  - d\n- e";
        let result = render_markdown(input);
        assert!(result.contains("<li>a<ul><li>b<ul><li>c</li></ul></li><li>d</li></ul></li>"));
        assert!(result.contains("<li>e</li>"));
    }

    #[test]
    fn test_html_list_sanitization() {
        // Test that raw HTML lists are escaped/removed
        let raw_html = "<li><strong>Input parsing:</strong> The system breaks down.</li>\n<li><strong>Character matching:</strong> For each syllable.</li>";
        let result = render_markdown(raw_html);

        // Should not contain raw <li> tags (they should be escaped)
        // The content should be treated as plain text
        assert!(result.contains("Input parsing"));
        assert!(result.contains("Character matching"));
        assert!(result.contains("&lt;li&gt;"));
        assert!(result.contains("&lt;/li&gt;"));

        // Should not create HTML lists from raw HTML input
        assert!(!result.contains("<li><strong>Input parsing:</strong>"));
    }

    #[test]
    fn test_bold_formatting_debug() {
        // Test to debug bold formatting issue
        let bold_test = "**test**";
        let result = render_markdown(bold_test);
        println!("Bold input: {}", bold_test);
        println!("Bold output: {}", result);
        assert!(result.contains("<strong>test</strong>"));
    }

    #[test]
    fn test_bold_in_lists() {
        // Test bold formatting inside lists
        let bold_in_list = "- This is **bold** text in a list\n- Another **bold** item";
        let result = render_markdown(bold_in_list);
        println!("Bold in list input: {}", bold_in_list);
        println!("Bold in list result: {}", result);

        assert!(result.contains("<ul>"));
        assert!(result.contains("<li>This is <strong>bold</strong> text in a list</li>"));
        assert!(result.contains("<li>Another <strong>bold</strong> item</li>"));
    }

    #[test]
    fn test_formatting_in_lists() {
        // Test all formatting types inside lists
        let formatted_list = r#"- This is **bold** text
- This is *italic* text
- This is _underlined_ text
- This is ~strikethrough~ text
- This is ^superscript^ text
- This is ==highlighted== text
- This is `inline code` text
- This has [a link](https://example.com)

1. Numbered **bold** item
2. Numbered *italic* item
3. Mixed **bold** and *italic* formatting"#;

        let result = render_markdown(formatted_list);
        println!("Formatted list result: {}", result);

        // Test bulleted list formatting
        assert!(result.contains("<li>This is <strong>bold</strong> text</li>"));
        assert!(result.contains("<li>This is <em>italic</em> text</li>"));
        assert!(result.contains("<li>This is <u>underlined</u> text</li>"));
        assert!(result.contains("<li>This is <del>strikethrough</del> text</li>"));
        assert!(result.contains("<li>This is <sup>superscript</sup> text</li>"));
        assert!(result.contains("<li>This is <mark>highlighted</mark> text</li>"));
        assert!(result.contains("<li>This is <code>inline code</code> text</li>"));
        assert!(result.contains("<li>This has <a href=\"https://example.com\""));

        // Test numbered list formatting
        assert!(result.contains("<li>Numbered <strong>bold</strong> item</li>"));
        assert!(result.contains("<li>Numbered <em>italic</em> item</li>"));
        assert!(
            result.contains("<li>Mixed <strong>bold</strong> and <em>italic</em> formatting</li>")
        );
    }

    #[test]
    fn test_list_edge_cases() {
        // Test empty list items
        let empty_items = "- \n- Item with content\n- ";
        let result = render_markdown(empty_items);
        assert!(result.contains("<ul>"));
        assert!(result.contains("<li></li>"));
        assert!(result.contains("<li>Item with content</li>"));

        // Test lists with blank lines
        let with_blanks = "1. First item\n\n2. Second item\n3. Third item";
        let blanks_result = render_markdown(with_blanks);
        assert!(blanks_result.contains("<ol>"));
        assert!(blanks_result.contains("<li>First item</li>"));
        assert!(blanks_result.contains("<li>Second item</li>"));

        // Test that non-list numbered text is not converted
        let not_numbered_list = "I have 1. item here but not 2. a list";
        let not_numbered_result = render_markdown(not_numbered_list);
        assert!(!not_numbered_result.contains("<ol>"));
        assert!(!not_numbered_result.contains("<li>"));
    }

    #[test]
    fn test_comprehensive_language_mapping() {
        // Test popular language mappings
        let mappings = [
            ("py", "python"),
            ("js", "javascript"),
            ("ts", "typescript"),
            ("rs", "rust"),
            ("sh", "bash"),
            ("cpp", "cpp"),
            ("c++", "cpp"),
            ("c#", "csharp"),
            ("cs", "csharp"),
            ("rb", "ruby"),
            ("kt", "kotlin"),
            ("go", "go"),
            ("golang", "go"),
            ("yml", "yaml"),
            ("md", "markdown"),
            ("jsx", "jsx"),
            ("tsx", "tsx"),
            ("vue", "vue"),
            ("scss", "scss"),
            ("sass", "sass"),
            ("dockerfile", "dockerfile"),
            ("docker", "dockerfile"),
            ("makefile", "makefile"),
            ("make", "makefile"),
            ("hs", "haskell"),
            ("clj", "clojure"),
            ("ex", "elixir"),
            ("erl", "erlang"),
            ("ml", "ocaml"),
            ("jl", "julia"),
            ("cr", "crystal"),
            ("sol", "solidity"),
            ("asm", "assembly"),
            ("f90", "fortran"),
            ("cob", "cobol"),
            ("pas", "pascal"),
            ("st", "smalltalk"),
            ("elisp", "emacs-lisp"),
            ("purs", "purescript"),
            ("re", "reasonml"),
            ("ino", "arduino"),
            ("pde", "processing"),
            ("scad", "openscad"),
            ("tex", "latex"),
            ("bib", "bibtex"),
            ("rst", "restructuredtext"),
            ("adoc", "asciidoc"),
            ("txt", "plaintext"),
            ("text", "plaintext"),
            ("vlang", "v"),
        ];

        for (alias, expected) in mappings {
            let text = format!("```{}\ncode here\n```", alias);
            let result = render_markdown(&text);

            assert!(
                result.contains(&format!("code-language\">{}", expected.to_uppercase())),
                "Failed mapping: {} should map to {}",
                alias,
                expected
            );
        }
    }

    #[test]
    fn test_code_block_line_count() {
        // Test single line code block
        let single_line = "```rust\nlet x = 5;\n```";
        let result_single = render_markdown(single_line);

        // Test the server-rendered structure
        assert_code_block_structure(&result_single, Some("rust"), true);
        assert!(result_single.contains("let"));
        assert!(result_single.contains("x"));
        assert!(result_single.contains("5"));

        // Test multi-line code block
        let multi_line = "```python\ndef hello():\n    print(\"world\")\n    return True\n```";
        let result_multi = render_markdown(multi_line);

        assert_code_block_structure(&result_multi, Some("python"), true);
        assert!(result_multi.contains("<span class=\"line-number\">1</span>"));
        assert!(result_multi.contains("<span class=\"line-number\">2</span>"));
        assert!(result_multi.contains("<span class=\"line-number\">3</span>"));
        assert!(result_multi.contains("def"));
        assert!(result_multi.contains("hello"));
        assert!(result_multi.contains("print"));
        assert!(result_multi.contains("world"));
        assert!(result_multi.contains("return"));
        assert!(result_multi.contains("True"));

        // Test code block without language
        let no_lang = "```\nsome code\nmore code\n```";
        let result_no_lang = render_markdown(no_lang);

        assert_code_block_structure(&result_no_lang, None, true);
        assert!(result_no_lang.contains("some code"));
        assert!(!result_no_lang.contains("code-language")); // Should be empty

        // Test that line count is properly generated (check line numbers)
        let large_code = "```rust\n".to_string() + &"println!(\"line\");\n".repeat(10) + "```";
        let result_large = render_markdown(&large_code);

        assert!(result_large.contains("<span class=\"line-number\">10</span>"));
        assert!(!result_large.contains("<span class=\"line-number\">11</span>"));
    }

    #[test]
    fn test_expand_text_groups_large_line_counts() {
        let four_digit = "```rust\n".to_string() + &"x\n".repeat(9999) + "```";
        let result_four = render_markdown(&four_digit);
        assert!(
            result_four.contains("Click to expand 9999 lines"),
            "four-digit line count should not be grouped"
        );

        let five_digit = "```rust\n".to_string() + &"x\n".repeat(10_000) + "```";
        let result_five = render_markdown(&five_digit);
        assert!(
            result_five.contains("Click to expand 10,000 lines"),
            "five-digit line count should be comma-grouped"
        );
    }

    #[test]
    fn test_collapse_button_visibility_by_line_count() {
        // Fewer than 10 lines: no collapse control.
        let short = "```rust\n".to_string() + &"let x = 0;\n".repeat(9) + "```";
        let result_short = render_markdown(&short);
        assert!(!result_short.contains("collapse-button"));
        assert!(result_short.contains("copy-button"));

        // Exactly 10 lines (the threshold): collapse control appears.
        let at_threshold = "```rust\n".to_string() + &"let x = 0;\n".repeat(10) + "```";
        let result_threshold = render_markdown(&at_threshold);
        assert!(result_threshold.contains("collapse-button"));
    }

    #[test]
    fn test_long_code_block_collapsed_by_default() {
        // At or below the 256-line default threshold: not collapsed by default.
        let threshold = "```rust\n".to_string() + &"let x = 0;\n".repeat(256) + "```";
        let result_threshold = render_markdown(&threshold);
        assert!(!result_threshold.contains("class=\"language-rust collapsed\""));
        assert!(result_threshold.contains(">Collapse<"));
        assert!(!result_threshold.contains(">Expand<"));

        // Over 256 lines: collapsed by default with the button in expand state.
        let long = "```rust\n".to_string() + &"let x = 0;\n".repeat(257) + "```";
        let result_long = render_markdown(&long);
        assert!(result_long.contains("collapsed"));
        assert!(result_long.contains("collapse-button active"));
        assert!(result_long.contains(">Expand<"));
    }

    #[test]
    fn test_wrap_button_visibility_by_line_length() {
        // Longest line shorter than 20 chars: no wrap control.
        let narrow = "```rust\nlet x = 0;\n```";
        let result_narrow = render_markdown(narrow);
        assert!(!result_narrow.contains("wrap-button"));
        assert!(result_narrow.contains("copy-button"));

        // A line of 20+ chars: wrap control appears.
        let wide_line = "a".repeat(25);
        let wide = format!("```rust\n{}\n```", wide_line);
        let result_wide = render_markdown(&wide);
        assert!(result_wide.contains("wrap-button"));
    }

    // Helper function for testing server-rendered code block structure
    fn assert_code_block_structure(result: &str, language: Option<&str>, has_content: bool) {
        assert!(result.contains("<pre"));
        assert!(result.contains("code-header"));
        assert!(result.contains("code-controls"));
        assert!(result.contains("line-numbers"));
        // The Copy control is always present. The Wrap and Collapse controls are
        // conditional on content size, so they are asserted in dedicated tests.
        assert!(result.contains("Copy"));

        if let Some(lang) = language {
            if !lang.is_empty() {
                assert!(result.contains(&format!("class=\"language-{}", lang)));
            }
        }

        if has_content {
            assert!(result.contains("code-wrapper"));
        }
    }

    #[test]
    fn test_mixed_code_blocks() {
        // Test mixing fenced and inline code blocks
        let text = "Here's some `inline code` and a fenced block:\n```json\n{\"test\": true}\n```\nMore text with `more inline`.";
        let result = render_markdown(text);

        assert!(result.contains("<code>inline code</code>"));
        assert!(result.contains("<code>more inline</code>"));
        assert_code_block_structure(&result, Some("json"), true);
        assert!(result.contains("test"));
        assert!(result.contains("true"));
    }

    #[test]
    fn test_fenced_vs_regular_markdown_processing() {
        // Test that shows the clear difference between processed and unprocessed markdown
        let mixed_content = r#"Regular text with **bold** and *italic* formatting.

```js
// This code has *bold* and **italic** but should NOT be processed
const message = "*not bold* and **not italic**";
console.log("[not a link](http://example.com)");
```

More regular text with _underline_ and ~strikethrough~."#;

        let result = render_markdown(mixed_content);

        // Regular text should be processed
        assert!(result.contains("<strong>bold</strong>"));
        assert!(result.contains("<em>italic</em>"));
        assert!(result.contains("<u>underline</u>"));
        assert!(result.contains("<del>strikethrough</del>"));

        // Code block content should be raw/unprocessed
        assert!(result.contains("*not bold* and **not italic**"));
        assert!(result.contains("[not a link](http://example.com)"));

        // Verify the code block doesn't contain processed HTML
        // With new structure, find the code-wrapper content
        let code_wrapper_start = result.find("code-wrapper").unwrap();
        let code_block_part = &result[code_wrapper_start..];
        let code_end = code_block_part.find("</div>").unwrap();
        let code_content = &code_block_part[..code_end];

        assert!(!code_content.contains("<strong>"));
        assert!(!code_content.contains("<em>"));
        assert!(!code_content.contains("<a href"));
    }

    #[test]
    fn test_code_block_line_breaks() {
        let text = "Here's some text:\n```json\n{\"test\": true}\n```\nMore text after.";
        let result = render_markdown(text);

        assert!(result.contains("<p>Here's some text:</p>"));
        assert_code_block_structure(&result, Some("json"), true);
        assert!(result.contains("test"));
        assert!(result.contains("true"));
        assert!(result.contains("<p>More text after.</p>"));
        assert!(!result.contains("<br>\n<pre"));
        assert!(!result.contains("<br><pre"));
        assert!(!result.contains("</pre><br>\n"));
        assert!(!result.contains("</pre><br>"));

        // Test with multiple code blocks
        let multiple = "First block:\n```js\nconsole.log('test');\n```\nMiddle text.\n```py\nprint('hello')\n```\nEnd text.";
        let multiple_result = render_markdown(multiple);

        // Should not have unwanted <br> tags around any code block
        assert!(!multiple_result.contains("<br>\n<pre>"));
        assert!(!multiple_result.contains("<br><pre>"));
        assert!(!multiple_result.contains("</pre><br>\n"));
        assert!(!multiple_result.contains("</pre><br>"));

        // Test that regular paragraph breaks still work properly
        let with_paragraphs = "First paragraph.\n\nSecond paragraph.\n\n```js\nconsole.log('test');\n```\n\nThird paragraph.";
        let paragraph_result = render_markdown(with_paragraphs);

        // Should have proper paragraph structure
        assert!(paragraph_result.contains("<p>First paragraph.</p>"));
        assert!(paragraph_result.contains("<p>Second paragraph.</p>"));
        assert!(paragraph_result.contains("<p>Third paragraph.</p>"));
    }

    #[test]
    fn test_fenced_code_block_structure() {
        let text = "```json\n{\"test\": true}\n```";
        let result = render_markdown(text);

        // Verify the new structure includes all components
        assert_code_block_structure(&result, Some("json"), true);
        assert!(result.contains("test"));
        assert!(result.contains("true"));
        assert!(result.contains("</code>"));
        assert!(result.contains("</pre>"));

        // Test that the JSON content is properly preserved
        assert!(!result.contains("&quot;")); // Should not be double-encoded
    }

    #[test]
    fn test_media_embedding() {
        // Test CommonMark image syntax
        let image_text = "![Alt text](https://example.com/image.jpg)";
        let image_result = render_markdown(image_text);
        assert!(
            image_result.contains("<img src=\"https://example.com/image.jpg\" alt=\"Alt text\">")
        );

        // Test video syntax with caption
        let video_text = "![Video caption](https://example.com/video.mp4)";
        let video_result = render_markdown(video_text);
        assert!(video_result.contains("<div class=\"media-with-caption\">"));
        assert!(video_result.contains("<video controls"));
        assert!(video_result.contains("<source src=\"https://example.com/video.mp4\""));
        assert!(video_result.contains("<div class=\"media-caption\">Video caption</div>"));

        // Test video without caption
        let video_no_caption = "![](https://example.com/video.webm)";
        let video_no_caption_result = render_markdown(video_no_caption);
        assert!(video_no_caption_result.contains("<video controls"));
        assert!(video_no_caption_result.contains("<source src=\"https://example.com/video.webm\""));
        assert!(!video_no_caption_result.contains("<div class=\"media-caption\">"));
        assert!(!video_no_caption_result.contains("<div class=\"media-with-caption\">"));

        // Test image with empty alt text
        let empty_alt = "![](https://example.com/test.png)";
        let empty_alt_result = render_markdown(empty_alt);
        assert!(empty_alt_result.contains("<img src=\"https://example.com/test.png\" alt=\"\">"));
    }

    #[test]
    fn test_commonmark_image_syntax() {
        // Test basic image syntax
        let basic = "![Alt text](https://example.com/image.jpg)";
        let basic_result = render_markdown(basic);
        assert!(
            basic_result.contains("<img src=\"https://example.com/image.jpg\" alt=\"Alt text\">")
        );

        // Test image with special characters in alt text
        let special_alt = "![My \"special\" image & test](https://example.com/test.png)";
        let special_result = render_markdown(special_alt);
        assert!(special_result.contains("alt=\"My &quot;special&quot; image &amp; test\""));

        // Test image with special characters in URL (sanitizer handles escaping)
        let special_url = "![Test](https://example.com/test<>&.png)";
        let url_result = render_markdown(special_url);
        assert!(url_result.contains("<img src="));
        assert!(url_result.contains("alt=\"Test\""));

        // Test multiple images in one text
        let multiple =
            "![First](https://example.com/1.jpg) and ![Second](https://example.com/2.png)";
        let multiple_result = render_markdown(multiple);
        assert!(multiple_result.contains("<img src=\"https://example.com/1.jpg\" alt=\"First\">"));
        assert!(multiple_result.contains("<img src=\"https://example.com/2.png\" alt=\"Second\">"));

        // Test image mixed with text
        let mixed = "Here is an image: ![Cool pic](https://example.com/cool.jpg) - isn't it nice?";
        let mixed_result = render_markdown(mixed);
        assert!(mixed_result.contains("<div class=\"media-with-caption\">"));
        assert!(
            mixed_result.contains("<img src=\"https://example.com/cool.jpg\" alt=\"Cool pic\">")
        );
        assert!(mixed_result.contains("<div class=\"media-caption\">Cool pic</div>"));

        // Test that incomplete syntax is not processed
        let incomplete1 = "![Alt text](no-closing-paren";
        let incomplete1_result = render_markdown(incomplete1);
        assert!(!incomplete1_result.contains("<img"));

        let incomplete2 = "![Alt text without url]";
        let incomplete2_result = render_markdown(incomplete2);
        assert!(!incomplete2_result.contains("<img"));

        // Test that images are processed before links (so ![text](url) doesn't become a link)
        let not_link = "![This should be an image](https://example.com/image.jpg)";
        let not_link_result = render_markdown(not_link);
        assert!(not_link_result.contains("<img"));
        assert!(!not_link_result.contains("<a href"));
    }

    #[test]
    fn test_image_captions() {
        // Test image with alt text shows caption
        let with_alt = "![This is a caption](https://example.com/image.jpg)";
        let with_alt_result = render_markdown(with_alt);
        assert!(with_alt_result.contains("<div class=\"media-with-caption\">"));
        assert!(with_alt_result
            .contains("<img src=\"https://example.com/image.jpg\" alt=\"This is a caption\">"));
        assert!(with_alt_result.contains("<div class=\"media-caption\">This is a caption</div>"));

        // Test image without alt text shows no caption
        let no_alt = "![](https://example.com/image.jpg)";
        let no_alt_result = render_markdown(no_alt);
        assert!(no_alt_result.contains("<img src=\"https://example.com/image.jpg\" alt=\"\">"));
        assert!(!no_alt_result.contains("<div class=\"media-caption\">"));
        assert!(!no_alt_result.contains("<div class=\"media-with-caption\">"));

        // Test image with only whitespace alt text shows no caption
        let whitespace_alt = "![   ](https://example.com/image.jpg)";
        let whitespace_result = render_markdown(whitespace_alt);
        assert!(
            whitespace_result.contains("<img src=\"https://example.com/image.jpg\" alt=\"   \">")
        );
        assert!(!whitespace_result.contains("<div class=\"media-caption\">"));
        assert!(!whitespace_result.contains("<div class=\"media-with-caption\">"));

        // Test image with special characters in alt text
        let special_alt = "![My \"special\" image & test](https://example.com/image.jpg)";
        let special_result = render_markdown(special_alt);
        assert!(special_result.contains("<div class=\"media-with-caption\">"));
        assert!(special_result.contains("alt=\"My &quot;special&quot; image &amp; test\""));
        assert!(special_result
            .contains("<div class=\"media-caption\">My \"special\" image &amp; test</div>"));

        // Test multiple images with different alt text scenarios
        let multiple = "![First caption](img1.jpg) ![](img2.jpg) ![Third caption](img3.jpg)";
        let multiple_result = render_markdown(multiple);
        assert!(multiple_result.contains("<div class=\"media-caption\">First caption</div>"));
        assert!(multiple_result.contains("<div class=\"media-caption\">Third caption</div>"));
        // Count caption occurrences - should be exactly 2
        assert_eq!(
            multiple_result
                .matches("<div class=\"media-caption\">")
                .count(),
            2
        );
        // Count wrapper occurrences - should be exactly 2 (only images with alt text)
        assert_eq!(
            multiple_result
                .matches("<div class=\"media-with-caption\">")
                .count(),
            2
        );
    }

    #[test]
    fn test_image_captions_demo() {
        // Demonstrate the image caption feature
        let demo_text = r#"
# Image Caption Demo

Here's an image with alt text that becomes a caption:
![A beautiful sunset over the mountains](https://example.com/sunset.jpg)

And here's an image without alt text (no caption):
![](https://example.com/no-caption.jpg)

Multiple images:
![First image](img1.jpg) ![Second image](img2.jpg)
"#;

        let result = render_markdown(demo_text);

        // Should have captions for images with alt text
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result
            .contains("<div class=\"media-caption\">A beautiful sunset over the mountains</div>"));
        assert!(result.contains("<div class=\"media-caption\">First image</div>"));
        assert!(result.contains("<div class=\"media-caption\">Second image</div>"));

        // Should have regular img for image without alt text
        assert!(result.contains("<img src=\"https://example.com/no-caption.jpg\" alt=\"\">"));

        // Verify we have the right number of captions (3 images with alt text)
        assert_eq!(result.matches("<div class=\"media-caption\">").count(), 3);
        assert_eq!(
            result.matches("<div class=\"media-with-caption\">").count(),
            3
        );
    }

    #[test]
    fn test_html_escape_function() {
        // Test the html_escape function directly
        let test_input = r#"<script>alert('xss')</script>"onclick""#;
        let escaped = html_escape(test_input);
        println!("Input: {}", test_input);
        println!("Escaped: {}", escaped);

        assert!(!escaped.contains("<script>"));
        assert!(escaped.contains("&lt;script&gt;"));
        assert!(escaped.contains("&quot;onclick&quot;"));
    }

    #[test]
    fn test_image_alt_text_sanitization() {
        // Test that malicious alt text is properly sanitized in both alt attribute and caption
        let malicious_alt = r#"![<script>alert('xss')</script>](https://example.com/image.jpg)"#;
        let result = render_markdown(malicious_alt);

        // The caption should be properly escaped
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result.contains(
            "<div class=\"media-caption\">&lt;script&gt;alert('xss')&lt;/script&gt;</div>"
        ));

        // Test with various dangerous characters
        let complex_alt = r#"![<img src=x onerror=alert(1)> & "quotes"](test.jpg)"#;
        let complex_result = render_markdown(complex_alt);

        // The caption content should be escaped (main security concern)
        assert!(complex_result.contains("&lt;img"));
        assert!(complex_result.contains("&amp;"));
        assert!(complex_result.contains("&quot;quotes&quot;"));
    }

    #[test]
    fn test_image_captions_final_demo() {
        // Final demonstration of the image caption feature
        let input = r#"
Check out this image with a caption:
![A beautiful landscape with mountains and trees](https://example.com/landscape.jpg)

And this one without alt text (no caption):
![](https://example.com/no-alt.jpg)

Multiple images:
![First image](img1.jpg) and ![Second image](img2.jpg)
"#;

        let result = render_markdown(input);

        // Image with alt text gets a caption
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result.contains("<img src=\"https://example.com/landscape.jpg\" alt=\"A beautiful landscape with mountains and trees\">"));
        assert!(result.contains(
            "<div class=\"media-caption\">A beautiful landscape with mountains and trees</div>"
        ));

        // Image without alt text gets no caption
        assert!(result.contains("<img src=\"https://example.com/no-alt.jpg\" alt=\"\">"));
        assert!(!result.contains("<div class=\"media-caption\"></div>"));

        // Multiple images with captions
        assert!(result.contains("<div class=\"media-caption\">First image</div>"));
        assert!(result.contains("<div class=\"media-caption\">Second image</div>"));

        // Verify caption count
        assert_eq!(result.matches("<div class=\"media-caption\">").count(), 3);
        assert_eq!(
            result.matches("<div class=\"media-with-caption\">").count(),
            3
        );
    }

    #[test]
    fn test_image_caption_html_structure() {
        // Test the exact HTML structure produced
        let input = "![Test caption](image.jpg)";
        let result = render_markdown(input);

        // Should produce the wrapper div with both image and caption inside
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result.contains("<img src=\"image.jpg\" alt=\"Test caption\">"));
        assert!(result.contains("<div class=\"media-caption\">Test caption</div>"));
        assert!(result.contains("</div></div>")); // Both closing divs

        // Test image without caption
        let no_caption = "![](image.jpg)";
        let no_caption_result = render_markdown(no_caption);
        assert!(!no_caption_result.contains("media-with-caption"));
        assert!(no_caption_result.contains("<img src=\"image.jpg\" alt=\"\">"));
    }

    #[test]
    fn test_legacy_url_embedding_removed() {
        // Test that raw URLs no longer get auto-converted to media elements
        let raw_image_url = "Check this out: https://example.com/image.jpg";
        let result = render_markdown(raw_image_url);

        // Should NOT contain img tag (legacy behavior removed)
        assert!(!result.contains("<img"));

        // Should contain the raw URL as text
        assert!(result.contains("https://example.com/image.jpg"));

        // Test video URL
        let raw_video_url = "Watch this: https://example.com/video.mp4";
        let video_result = render_markdown(raw_video_url);

        // Should NOT contain video tag (legacy behavior removed)
        assert!(!video_result.contains("<video"));

        // Should contain the raw URL as text
        assert!(video_result.contains("https://example.com/video.mp4"));
    }

    #[test]
    fn test_video_caption_functionality() {
        // Test various video formats with captions
        let formats = ["mp4", "webm", "ogg", "mov"];

        for format in &formats {
            let video_text = format!(
                "![My {} video](https://example.com/video.{})",
                format, format
            );
            let result = render_markdown(&video_text);

            assert!(result.contains("<div class=\"media-with-caption\">"));
            assert!(result.contains("<video controls"));
            assert!(result.contains(&format!("src=\"https://example.com/video.{}", format)));
            assert!(result.contains(&format!(
                "<div class=\"media-caption\">My {} video</div>",
                format
            )));
        }

        // Test video with special characters in caption
        let special_caption = r#"![My "special" video & test](https://example.com/video.mp4)"#;
        let special_result = render_markdown(special_caption);
        assert!(special_result
            .contains("<div class=\"media-caption\">My \"special\" video &amp; test</div>"));
    }

    #[test]
    fn test_mixed_images_and_videos_with_captions() {
        // Test mixing images and videos with various caption scenarios
        let mixed_content = r#"
Here's an image with a caption:
![Beautiful landscape](https://example.com/image.jpg)

And a video with a caption:
![Awesome video](https://example.com/video.mp4)

Image without caption:
![](https://example.com/no-caption.png)

Video without caption:
![](https://example.com/silent.webm)

Multiple media in one paragraph:
![First image](img1.jpg) and ![First video](vid1.mp4)
"#;

        let result = render_markdown(mixed_content);

        // Check image with caption
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result
            .contains("<img src=\"https://example.com/image.jpg\" alt=\"Beautiful landscape\">"));
        assert!(result.contains("<div class=\"media-caption\">Beautiful landscape</div>"));

        // Check video with caption
        assert!(result.contains("<video controls"));
        assert!(result.contains("<source src=\"https://example.com/video.mp4\""));
        assert!(result.contains("<div class=\"media-caption\">Awesome video</div>"));

        // Check image without caption (no wrapper)
        assert!(result.contains("<img src=\"https://example.com/no-caption.png\" alt=\"\">"));

        // Check video without caption (no wrapper)
        assert!(result.contains("<source src=\"https://example.com/silent.webm\""));

        // Verify correct number of wrappers (only for media with captions)
        assert_eq!(
            result.matches("<div class=\"media-with-caption\">").count(),
            4
        );
        assert_eq!(result.matches("<div class=\"media-caption\">").count(), 4);
    }

    #[test]
    fn test_consistent_media_naming() {
        // Test that demonstrates the consistent media-* naming convention
        let mixed_media = r#"
Here's an image with caption:
![Beautiful photo](https://example.com/photo.jpg)

And a video with caption:
![Awesome clip](https://example.com/video.mp4)
"#;

        let result = render_markdown(mixed_media);

        // Both images and videos use consistent naming
        assert_eq!(
            result.matches("<div class=\"media-with-caption\">").count(),
            2
        );
        assert_eq!(result.matches("<div class=\"media-caption\">").count(), 2);

        // Check specific captions
        assert!(result.contains("<div class=\"media-caption\">Beautiful photo</div>"));
        assert!(result.contains("<div class=\"media-caption\">Awesome clip</div>"));

        // Check that both wrapper and caption classes are semantic and consistent
        assert!(result.contains("media-with-caption"));
        assert!(result.contains("media-caption"));
        assert!(!result.contains("image-caption"));
        assert!(!result.contains("img-with-caption"));
    }

    #[test]
    fn test_header_edge_cases() {
        // Test headers followed by other block elements
        let edge_cases = r#"# Header Before Code
```rust
let x = 5;
```

## Header Before List
- Item 1
- Item 2

### Header Before Blockquote
> This is a quote

#### Header Before Table
| Col 1 | Col 2 |
|-------|-------|
| A     | B     |

# Header at End"#;

        let result = render_markdown(edge_cases);

        // Check that headers are processed correctly
        assert!(result.contains(
            "<h1 id=\"h1\">Header Before Code<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));
        assert!(result.contains(
            "<h2 id=\"h2\">Header Before List<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"
        ));
        assert!(result.contains(
            "<h3 id=\"h3\">Header Before Blockquote<a href=\"#h3\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h3>"
        ));
        assert!(result.contains(
            "<h4 id=\"h4\">Header Before Table<a href=\"#h4\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h4>"
        ));
        assert!(result.contains(
            "<h1 id=\"h5\">Header at End<a href=\"#h5\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));

        // Check that the following elements are still processed correctly
        assert!(result.contains("<pre"));
        assert!(result.contains("let"));
        assert!(result.contains("x"));
        assert!(result.contains("5"));
        assert!(result.contains("<blockquote"));
        assert!(result.contains("<table"));

        // Verify headers are not inside other elements
        assert!(!result.contains("<p><h"));
        assert!(!result.contains("<blockquote><h"));
        assert!(!result.contains("<code><h"));
    }

    #[test]
    fn test_footnotes() {
        // Test reference footnotes
        let reference_text = "This has a footnote[^1] and another[^2].\n\n[^1]: First footnote text.\n[^2]: Second footnote text.";
        let reference_result = render_markdown(reference_text);

        // Check that footnote references are created (link processor adds attributes)
        assert!(reference_result.contains("<sup><a href=\"#FN1\""));
        assert!(reference_result.contains("<sup><a href=\"#FN2\""));
        assert!(reference_result.contains(">1</a></sup>"));
        assert!(reference_result.contains(">2</a></sup>"));
        assert!(reference_result.contains("<div class=\"footnotes\">"));
        assert!(reference_result.contains("First footnote text."));
        assert!(reference_result.contains("Second footnote text."));
        assert!(reference_result.contains("href=\"#fnref1\""));
        assert!(reference_result.contains("href=\"#fnref2\""));

        // Test inline footnotes
        let inline_text =
            "This has an inline footnote^[This is inline] and another^[Second inline].";
        let inline_result = render_markdown(inline_text);

        // Check that inline footnotes are created
        assert!(inline_result.contains("<sup><a href=\"#ifn1\""));
        assert!(inline_result.contains("<sup><a href=\"#ifn2\""));
        assert!(inline_result.contains("This is inline"));
        assert!(inline_result.contains("Second inline"));
        assert!(inline_result.contains("href=\"#ifn1ref\""));
        assert!(inline_result.contains("href=\"#ifn2ref\""));

        // Test mixed footnotes
        let mixed_text = "Reference[^1] and inline^[Inline text].\n\n[^1]: Reference text.";
        let mixed_result = render_markdown(mixed_text);

        assert!(mixed_result.contains("href=\"#FN1\""));
        assert!(mixed_result.contains("href=\"#ifn1\""));
        assert!(mixed_result.contains("Reference text."));
        assert!(mixed_result.contains("Inline text"));

        // Test footnote without definition (should not be processed)
        let undefined_text = "This has undefined[^missing] footnote.";
        let undefined_result = render_markdown(undefined_text);

        assert!(!undefined_result.contains("<sup>"));
        assert!(undefined_result.contains("[^missing]"));
    }

    #[test]
    fn test_footnote_integration() {
        // Test comprehensive footnote functionality with mixed content
        let complex_text = r#"# Document with Footnotes

This is a **bold** text with a reference footnote[^1] and some *italic* text.

Here's an inline footnote^[This is inline content with **formatting**] in the middle.

Another paragraph with multiple footnotes[^ref] and inline^[Another inline note].

> This blockquote also has a footnote[^quote].

```rust
// Code blocks should not process footnotes[^code]
let x = 42;
```

[^1]: First reference footnote with *formatting*.
[^ref]: Reference footnote with a [link](https://example.com).
[^quote]: Footnote from blockquote."#;

        let result = render_markdown(complex_text);

        // Check that reference footnotes work
        assert!(result.contains("href=\"#FN1\""));
        assert!(result.contains("href=\"#FN2\""));
        assert!(result.contains("href=\"#FN3\""));

        // Check that inline footnotes work
        assert!(result.contains("href=\"#ifn1\""));
        assert!(result.contains("href=\"#ifn2\""));

        // Check footnotes section exists
        assert!(result.contains("<div class=\"footnotes\">"));
        assert!(result.contains("First reference footnote"));
        assert!(result.contains("Reference footnote with a"));
        assert!(result.contains("Footnote from blockquote"));
        assert!(result.contains("This is inline content"));
        assert!(result.contains("Another inline note"));

        // Check that code blocks don't process footnotes
        assert!(result.contains("footnotes[^code]"));
        assert!(!result.contains("href=\"#FN4\""));

        // Check that other markdown still works (with correct formatting)
        assert!(result.contains("<h1 id=\"h1\">"));
        assert!(result.contains(
            "<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));
        assert!(result.contains("<strong>bold</strong>")); // ** is bold, * is italic in this parser
        assert!(result.contains("<em>italic</em>"));
        assert!(result.contains("<blockquote>"));
        assert!(result.contains("href=\"https://example.com\""));
    }

    #[test]
    fn test_paragraph_formatting() {
        // Test single paragraph
        let text = "This is a single paragraph.";
        let result = render_markdown(text);
        assert!(result.contains("<p>This is a single paragraph.</p>"));

        // Test multiple paragraphs
        let text_multi = "First paragraph.\n\nSecond paragraph.";
        let result_multi = render_markdown(text_multi);
        assert!(result_multi.contains("<p>First paragraph.</p>"));
        assert!(result_multi.contains("<p>Second paragraph.</p>"));

        // Test paragraph with inline formatting
        let text_formatted = "This has *italic* and **bold** text.";
        let result_formatted = render_markdown(text_formatted);
        assert!(result_formatted
            .contains("<p>This has <em>italic</em> and <strong>bold</strong> text.</p>"));
    }

    #[test]
    fn test_comprehensive_paragraph_structure() {
        let complex_content = r#"This is the first paragraph with **bold** text.

This is the second paragraph with a `code snippet` inline.

```python
def hello():
    print("This is a code block")
```

This paragraph comes after the code block.

Here's an image: ![Test image](https://example.com/image.jpg)

Final paragraph with *emphasis* and _underline_."#;

        let result = render_markdown(complex_content);

        // Verify paragraph structure
        assert!(
            result.contains("<p>This is the first paragraph with <strong>bold</strong> text.</p>")
        );
        assert!(result.contains(
            "<p>This is the second paragraph with a <code>code snippet</code> inline.</p>"
        ));
        assert!(result.contains("<p>This paragraph comes after the code block.</p>"));
        assert!(
            result.contains("<p>Final paragraph with <em>emphasis</em> and <u>underline</u>.</p>")
        );

        // Code block should be standalone
        assert_code_block_structure(&result, Some("python"), true);
        assert!(result.contains("def"));
        assert!(result.contains("hello"));
        assert!(result.contains("print"));
        assert!(result.contains("This is a code block"));

        // Image should be standalone with caption wrapper
        assert!(result.contains("<div class=\"media-with-caption\">"));
        assert!(result.contains("<img src=\"https://example.com/image.jpg\" alt=\"Test image\">"));

        // Should not have any <br> tags (everything should be in proper paragraphs or blocks)
        assert!(!result.contains("<br>"));
    }

    #[test]
    fn test_complex_code_block_scenarios() {
        // Test code block with special characters
        let special_chars = "```json\n{\n  \"message\": \"Hello *world* with **markdown**\",\n  \"tags\": [\"<script>\", \"&amp;\"]\n}\n```";
        let special_result = render_markdown(special_chars);

        assert!(special_result.contains("*world*"));
        assert!(special_result.contains("**markdown**"));
        assert!(special_result.contains("&lt;script&gt;"));
        assert!(special_result.contains("&amp;amp;"));

        // Verify key parts of the JSON structure are preserved (split across spans)
        assert!(special_result.contains("message"));
        assert!(special_result.contains("Hello"));
        assert!(special_result.contains("world"));
        assert!(special_result.contains("markdown"));
        assert!(special_result.contains("tags"));

        // Test code block with empty lines (should preserve structure)
        let empty_lines =
            "```python\ndef test():\n\n    print('with empty line')\n\n    return True\n```";
        let empty_result = render_markdown(empty_lines);
        assert_code_block_structure(&empty_result, Some("python"), true);
        assert!(empty_result.contains("def"));
        assert!(empty_result.contains("test"));
        assert!(empty_result.contains("print"));
        assert!(empty_result.contains("with empty line"));
        assert!(empty_result.contains("return"));
        assert!(empty_result.contains("True"));

        // Test mixed content
        let mixed = "Text before\n\n```js\nconsole.log('test');\n```\n\nText after";
        let mixed_result = render_markdown(mixed);
        assert!(mixed_result.contains("<p>Text before</p>"));
        assert!(mixed_result.contains("<p>Text after</p>"));
        assert_code_block_structure(&mixed_result, Some("javascript"), true);
        assert!(mixed_result.contains("console"));
        assert!(mixed_result.contains("log"));
        assert!(mixed_result.contains("test"));
    }

    #[test]
    fn test_line_break_preservation() {
        // Test that single line breaks are preserved as <br> tags
        let text = "First line\nSecond line\nThird line";
        let result = render_markdown(text);
        assert!(result.contains("<p>First line<br>Second line<br>Third line</p>"));

        // Test line breaks mixed with formatting
        let formatted = "Line with *bold*\nAnother line with **italic**";
        let formatted_result = render_markdown(formatted);
        assert!(formatted_result.contains(
            "<p>Line with <em>bold</em><br>Another line with <strong>italic</strong></p>"
        ));

        // Test that double line breaks still create separate paragraphs
        let paragraphs = "First paragraph\n\nSecond paragraph";
        let paragraph_result = render_markdown(paragraphs);
        assert!(paragraph_result.contains("<p>First paragraph</p>"));
        assert!(paragraph_result.contains("<p>Second paragraph</p>"));

        // Test empty lines are ignored within paragraphs
        let with_empty = "Line 1\n\nLine 2\n\nLine 3";
        let empty_result = render_markdown(with_empty);
        assert!(empty_result.contains("<p>Line 1</p>"));
        assert!(empty_result.contains("<p>Line 2</p>"));
        assert!(empty_result.contains("<p>Line 3</p>"));
    }

    #[test]
    fn test_comprehensive_line_break_behavior() {
        // Test mixed content with line breaks
        let mixed_content = r#"This is line 1
This is line 2 with **bold**
This is line 3

New paragraph here
Another line in paragraph

```python
def hello():
    print("world")
```

Third paragraph with *italic* formatting."#;

        let result = render_markdown(mixed_content);

        // First paragraph should have line breaks preserved
        assert!(result.contains(
            "<p>This is line 1<br>This is line 2 with <strong>bold</strong><br>This is line 3</p>"
        ));

        // Second paragraph should have line breaks
        assert!(result.contains("<p>New paragraph here<br>Another line in paragraph</p>"));

        // Code block should be separate
        assert_code_block_structure(&result, Some("python"), true);
        assert!(result.contains("def"));
        assert!(result.contains("hello"));
        assert!(result.contains("print"));
        assert!(result.contains("world"));

        // Third paragraph should contain italic formatting
        assert!(result.contains("<p>Third paragraph with <em>italic</em> formatting.</p>"));
    }

    #[test]
    fn test_markdown_tables() {
        // Basic table
        let table_text = "| Name | Age | City |\n|------|-----|------|\n| John | 30  | NYC  |\n| Jane | 25  | LA   |";
        let result = render_markdown(table_text);

        assert!(result.contains("<table>"));
        assert!(result.contains("<thead>"));
        assert!(result.contains("<tbody>"));
        assert!(result.contains("<th>Name</th>"));
        assert!(result.contains("<td>John</td>"));
        assert!(result.contains("</table>"));

        // Table with alignment
        let aligned_table =
            "| Left | Center | Right |\n|:-----|:------:|------:|\n| L1   |   C1   |    R1 |";
        let aligned_result = render_markdown(aligned_table);

        assert!(aligned_result.contains("text-align: center"));
        assert!(aligned_result.contains("text-align: right"));
        assert!(aligned_result.contains("<td>L1</td>"));
        assert!(aligned_result.contains("<td style=\"text-align: center\">C1</td>"));
        assert!(aligned_result.contains("<td style=\"text-align: right\">R1</td>"));
    }

    #[test]
    fn test_tables_with_formatting() {
        // Table with markdown formatting in cells
        let formatted_table = "| **Bold** | *Italic* | `Code` |\n|----------|----------|--------|\n| *test*   | **bold** | `var`  |";
        let result = render_markdown(formatted_table);

        assert!(result.contains("<th><strong>Bold</strong></th>"));
        assert!(result.contains("<th><em>Italic</em></th>"));
        assert!(result.contains("<td><em>test</em></td>"));
        assert!(result.contains("<td><strong>bold</strong></td>"));
    }

    #[test]
    fn test_table_spacing() {
        let simple_table = "| Name | Age |\n|------|-----|\n| John | 30  |";
        let result = render_markdown(simple_table);

        assert!(result.contains("<table>"));
        assert!(!result.contains("<p></p>"));
        assert!(!result.contains("<br><table>"));

        // Test table in context
        let with_text =
            "Here's a table:\n\n| Name | Age |\n|------|-----|\n| John | 30  |\n\nAfter table.";
        let context_result = render_markdown(with_text);
        assert!(context_result.contains("<p>Here's a table:</p>"));
        assert!(context_result.contains("<p>After table.</p>"));
        assert!(context_result.contains("<table>"));
    }

    #[test]
    fn test_table_abovebelow_blanklines() {
        let text = "testing\n| hi | Column 2 | Column 3 |\n| --- | --- | --- |\n| Cell 1 | Cell 2 | Cell 3 |\nafter text";
        let result = render_markdown(text);

        // Before and after the table
        assert!(result.contains("<p>testing</p>"));
        assert!(result.contains("<p>after text</p>"));

        assert!(result.contains("<table>"));
        assert!(result.contains("<td>Cell 1</td>"));
        assert!(result.contains("</table>"));

        // Cheers to anonymity, love from a human <3
        assert!(!result.contains("<br>"));
        assert!(!result.contains("<p></p>"));
        assert!(!result.contains("<br><table>"));
        assert!(!result.contains("<p><table>"));
        assert!(!result.contains("</table></p>"));
    }

    #[test]
    fn test_headers() {
        // Test headers with blank lines (traditional)
        let text_with_blanks = "# Header 1\n\n## Header 2\n\n### Header 3\n\n#### Header 4";
        let result = render_markdown(text_with_blanks);

        assert!(result
            .contains("<h1 id=\"h1\">Header 1<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"));
        assert!(result
            .contains("<h2 id=\"h2\">Header 2<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"));
        assert!(result
            .contains("<h3 id=\"h3\">Header 3<a href=\"#h3\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h3>"));
        assert!(result
            .contains("<h4 id=\"h4\">Header 4<a href=\"#h4\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h4>"));

        // Test headers without blank lines
        let text_without_blanks = "# Main Header\nThis paragraph follows immediately.\n\n## Sub Header\nAnother paragraph right after.";
        let result2 = render_markdown(text_without_blanks);

        assert!(result2.contains(
            "<h1 id=\"h1\">Main Header<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));
        assert!(result2.contains(
            "<h2 id=\"h2\">Sub Header<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"
        ));
        assert!(result2.contains("<p>This paragraph follows immediately.</p>"));
        assert!(result2.contains("<p>Another paragraph right after.</p>"));

        // Verify headers are not wrapped in paragraphs
        assert!(!result2.contains("<p><h1>"));
        assert!(!result2.contains("<p><h2>"));
    }

    #[test]
    fn test_blockquotes() {
        let text = "> This is a quote\n> Continued quote\n\nNormal text";
        let result = render_markdown(text);

        assert!(result.contains("<blockquote>This is a quote<br>Continued quote</blockquote>"));
        assert!(result.contains("<p>Normal text</p>"));
    }

    #[test]
    fn test_mixed_headers_and_quotes() {
        let text = "# Title\n\n> A quote\n\n## Subtitle\n\nNormal text";
        let result = render_markdown(text);

        assert!(result
            .contains("<h1 id=\"h1\">Title<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"));
        assert!(result.contains("<blockquote>A quote</blockquote>"));
        assert!(result
            .contains("<h2 id=\"h2\">Subtitle<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"));
        assert!(result.contains("<p>Normal text</p>"));
    }

    #[test]
    fn test_markup_md_specific_case() {
        println!("=== MARKUP.MD SPECIFIC TEST ===");

        // Test the exact pattern from markup.md
        let input = "```\n> This is a quoted text\n```";
        println!("Input: {}", input);

        let result = render_markdown(input);
        println!("Output: {}", result);

        // This should contain the literal text with proper HTML escaping, not formatting
        assert!(result.contains("&gt; This is a quoted text"));
        assert!(!result.contains("**italic**"));

        println!("=== END MARKUP.MD TEST ===");
    }

    #[test]
    fn test_manual_comment_verification() {
        let test_content = r#"# Test File for Comment Functionality

This is a test file to verify that comments work correctly in Nonograph.

// This is a comment that should not appear in HTML output
// But should be visible in the .md version

Here is some **bold text** after a comment.

// Another comment here
*Italic text* should still work normally.

## Section with Comments

// Comment in a section
This paragraph contains normal text.

```javascript
// This is NOT a Nonograph comment, it's JavaScript code
function hello() {
    console.log("Hello world");
}
```

// But this IS a Nonograph comment outside the code block

Final paragraph with normal text."#;

        let html_output = render_markdown(test_content);

        println!("=== MANUAL TEST OUTPUT ===");
        println!("{}", html_output);

        // Verify comments are removed from HTML
        assert!(!html_output.contains("// This is a comment that should not appear"));
        assert!(!html_output.contains("// But should be visible in the .md version"));
        assert!(!html_output.contains("// Another comment here"));
        assert!(!html_output.contains("// Comment in a section"));
        assert!(!html_output.contains("// But this IS a Nonograph comment"));

        // Verify normal formatting still works
        assert!(html_output.contains("<strong>bold text</strong>"));
        assert!(html_output.contains("<em>Italic text</em>"));
        assert!(html_output.contains("<h1 id=\"h1\">Test File for Comment Functionality<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"));
        assert!(html_output.contains(
            "<h2 id=\"h2\">Section with Comments<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"
        ));

        // Verify code block comments are preserved (they're inside code blocks)
        assert!(html_output.contains("// This is NOT a Nonograph comment"));

        println!("✅ All manual verification tests passed!");
    }

    #[test]
    fn test_comments_edge_cases() {
        // Test comment that doesn't start at beginning of line
        let input1 = "Normal text // not a comment\n// This is a comment";
        let result1 = render_markdown(input1);
        assert!(result1.contains("Normal text // not a comment"));
        assert!(!result1.contains("// This is a comment"));

        // Test comment with only "//" (no space)
        let input2 = "//No space comment\n// Space comment";
        let result2 = render_markdown(input2);
        assert!(result2.contains("//No space comment"));
        assert!(!result2.contains("// Space comment"));

        // Test empty comment
        let input3 = "// \n//\nNormal text";
        let result3 = render_markdown(input3);
        assert!(!result3.contains("// "));
        assert!(result3.contains("//"));
        assert!(result3.contains("Normal text"));

        // Test comment with special characters
        let input4 = "// Comment with *bold* and [link](url)\nNormal text";
        let result4 = render_markdown(input4);
        assert!(!result4.contains("// Comment with"));
        assert!(result4.contains("Normal text"));
    }

    #[test]
    fn test_comments() {
        let input = "This is normal text\n// This is a comment\nMore normal text\n// Another comment\nFinal text";
        let result = render_markdown(input);

        // Comments should not appear in HTML output
        assert!(!result.contains("// This is a comment"));
        assert!(!result.contains("// Another comment"));

        // Normal text should still be there
        assert!(result.contains("This is normal text"));
        assert!(result.contains("More normal text"));
        assert!(result.contains("Final text"));
    }

    #[test]
    fn test_comments_with_indentation() {
        let input = "Normal line\n    // Indented comment\n**Bold text**";
        let result = render_markdown(input);

        // Comment should be removed even if indented
        assert!(!result.contains("// Indented comment"));

        // Other formatting should work
        assert!(result.contains("<strong>Bold text</strong>"));
        assert!(result.contains("Normal line"));
    }

    #[test]
    fn test_comments_mixed_with_other_features() {
        let input =
            "# Header\n\n// This is a comment\n**Bold text**\n\n// Another comment\n> Quote";
        let result = render_markdown(input);

        // Comments should not appear
        assert!(!result.contains("// This is a comment"));
        assert!(!result.contains("// Another comment"));

        // Other features should work normally
        assert!(result
            .contains("<h1 id=\"h1\">Header<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"));
        assert!(result.contains("<strong>Bold text</strong>"));
        assert!(result.contains("<blockquote>Quote</blockquote>"));
    }

    #[test]
    fn test_bold_italic_fix_demonstration() {
        // Demonstrate that the fix works correctly
        let text = "This has *italic* text and **bold** text.";
        let result = render_markdown(text);

        // Should render * as italic and ** as bold (standard Markdown)
        assert!(result.contains("<em>italic</em>"));
        assert!(result.contains("<strong>bold</strong>"));

        // Should not have any leftover asterisks
        assert!(!result.contains("*"));

        // Test that **text** doesn't get processed as two *text* anymore
        let bold_only = "**just bold**";
        let bold_result = render_markdown(bold_only);
        assert!(bold_result.contains("<strong>just bold</strong>"));
        assert!(!bold_result.contains("<em>"));
    }

    #[test]
    fn test_ssrf_protection() {
        // Test that dangerous URLs are blocked
        let dangerous_urls = vec![
            "http://192.168.1.1/admin",
            "http://10.0.0.1/config",
            "http://localhost:8009/admin",
            "http://127.0.0.1/secret",
            "http://169.254.169.254/latest/meta-data/",
            "javascript:alert(1)",
            "data:text/html,<script>alert(1)</script>",
            "file:///etc/passwd",
            "http://2130706433/",
            "http://0x7f000001/",
            "http://ⓛⓞⓒⓐⓛⓗⓞⓢⓣ/",
            "http://[::1]/",
            "http://0/",
            "http://localhost%00/",
            "http://[::ffff:127.0.0.1]/",
            "http://[fc00::1]/",
            "http://[fe80::1]/",
        ];

        for dangerous_url in dangerous_urls {
            let content = format!("![test]({})", dangerous_url);
            let result = render_markdown(&content);

            // Dangerous URLs should not appear in img src attributes
            assert!(
                !result.contains(&format!("src=\"{}\"", dangerous_url)),
                "Dangerous URL {} was not blocked",
                dangerous_url
            );
        }

        // Test that safe URLs are allowed
        let safe_urls = vec![
            "https://example.com/image.jpg",
            "https://cdn.example.com/photo.png",
            "http://example.com/video.mp4",
            "relative-image.jpg",
            "./local/image.png",
            "../parent/image.gif",
        ];

        for safe_url in safe_urls {
            let content = format!("![test]({})", safe_url);
            let result = render_markdown(&content);

            // Safe URLs should appear in img src attributes
            assert!(
                result.contains(&format!("src=\"{}\"", safe_url)),
                "Safe URL {} was incorrectly blocked",
                safe_url
            );
        }
    }

    #[test]
    fn test_header_anchor_functionality() {
        // Test that headers get proper anchor links with sequential numbering
        let content = "# First Header\n\nSome content\n\n## Second Header\n\nMore content\n\n### Third Header\n\n#### Fourth Header";
        let result = render_markdown(content);

        // Check that each header gets the correct sequential ID
        assert!(result.contains(
            "<h1 id=\"h1\">First Header<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));
        assert!(result.contains(
            "<h2 id=\"h2\">Second Header<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"
        ));
        assert!(result.contains(
            "<h3 id=\"h3\">Third Header<a href=\"#h3\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h3>"
        ));
        assert!(result.contains(
            "<h4 id=\"h4\">Fourth Header<a href=\"#h4\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h4>"
        ));

        // Test that numbering is consistent across multiple renders of same content
        let result2 = render_markdown(content);
        assert_eq!(result, result2);

        // Test mixed header levels maintain correct numbering
        let mixed_content = "## Starting with H2\n\n# Then H1\n\n#### Then H4\n\n### Then H3";
        let mixed_result = render_markdown(mixed_content);

        assert!(mixed_result.contains(
            "<h2 id=\"h1\">Starting with H2<a href=\"#h1\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h2>"
        ));
        assert!(mixed_result.contains(
            "<h1 id=\"h2\">Then H1<a href=\"#h2\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h1>"
        ));
        assert!(mixed_result.contains(
            "<h4 id=\"h3\">Then H4<a href=\"#h3\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h4>"
        ));
        assert!(mixed_result.contains(
            "<h3 id=\"h4\">Then H3<a href=\"#h4\" class=\"header-anchor\" rel=\"noopener noreferrer\">#</a></h3>"
        ));
    }

    #[test]
    fn test_dividers() {
        // Test three stars divider
        let stars_text = "Some text\n***\nMore text";
        let stars_result = render_markdown(stars_text);
        assert!(stars_result.contains("<div class=\"divider-stars\">"));
        assert!(stars_result.contains("<div class=\"asterisk\"><div class=\"center\"></div></div>"));

        // Test single asterisk divider
        let asterisk_text = "Some text\n-*-\nMore text";
        let asterisk_result = render_markdown(asterisk_text);
        assert!(asterisk_result
            .contains("<div class=\"divider-asterisk\"><div class=\"center\"></div></div>"));

        // Test horizontal thin divider
        let thin_text = "Some text\n---\nMore text";
        let thin_result = render_markdown(thin_text);
        assert!(thin_result.contains("<hr class=\"divider-thin\">"));

        // Test horizontal double-line divider
        let double_text = "Some text\n===\nMore text";
        let double_result = render_markdown(double_text);
        assert!(double_result.contains("<hr class=\"divider-double\">"));

        // Test that dividers work with surrounding whitespace
        let whitespace_text = "   ***   ";
        let whitespace_result = render_markdown(whitespace_text);
        assert!(whitespace_result.contains("<div class=\"divider-stars\">"));
        assert!(whitespace_result
            .contains("<div class=\"asterisk\"><div class=\"center\"></div></div>"));

        // Test that partial matches don't trigger dividers
        let partial_text = "This has *** in the middle of text";
        let partial_result = render_markdown(partial_text);
        assert!(!partial_result.contains("<div class=\"divider-stars\">"));

        // Test dividers mixed with other content on same line don't trigger
        let mixed_content_tests = vec![
            "Here is some *** text after",
            "Before text --- and after",
            "Some === content here",
            "Text -*-  more text",
            "# Header with *** stars",
            "## Another --- header",
            "**Bold *** text**",
            "*Italic -*- text*",
        ];

        for mixed_text in mixed_content_tests {
            let mixed_result = render_markdown(mixed_text);
            assert!(!mixed_result.contains("<div class=\"divider-stars\">"));
            assert!(!mixed_result.contains("<div class=\"divider-asterisk\">"));
            assert!(!mixed_result.contains("<hr class=\"divider-thin\">"));
            assert!(!mixed_result.contains("<hr class=\"divider-double\">"));
        }

        // Test multiple dividers
        let multiple_text = "Text\n***\nMore text\n---\nEven more\n===\nFinal text";
        let multiple_result = render_markdown(multiple_text);
        assert!(multiple_result.contains("<div class=\"divider-stars\">"));
        assert!(
            multiple_result.contains("<div class=\"asterisk\"><div class=\"center\"></div></div>")
        );
        assert!(multiple_result.contains("<hr class=\"divider-thin\">"));
        assert!(multiple_result.contains("<hr class=\"divider-double\">"));
    }
}
