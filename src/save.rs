use std::fs;
use std::io::{self, Write};
use std::path::Path;

use crate::Post;

pub fn save_post_to_file_in_dir(post: &Post, base_dir: &str) -> io::Result<()> {
    let mut frontmatter = String::from("---\n");
    frontmatter.push_str(&format!("title: {}\n", post.title));
    frontmatter.push_str(&format!("date: {}\n", post.created_at.format("%Y-%m-%d")));
    if !post.author.is_empty() {
        frontmatter.push_str(&format!("author: {}\n", post.author));
    }
    frontmatter.push_str(&format!(
        "generator: {} v{}\n",
        env!("CARGO_PKG_NAME"),
        env!("CARGO_PKG_VERSION")
    ));
    frontmatter.push_str("---\n\n");

    let file_content = format!("{}{}", frontmatter, post.raw_content);
    save_markdown_to_file_in_dir(&post.id, &file_content, base_dir)
}

pub fn save_markdown_to_file(post_id: &str, markdown: &str) -> io::Result<()> {
    save_markdown_to_file_in_dir(post_id, markdown, ".")
}

fn save_markdown_to_file_in_dir(post_id: &str, markdown: &str, base_dir: &str) -> io::Result<()> {
    let content_dir = Path::new(base_dir).join("content");
    if !content_dir.exists() {
        fs::create_dir_all(&content_dir)?;
    }

    create_immutable_file(
        &content_dir.join(format!("{}.md", post_id)),
        markdown.as_bytes(),
    )
}

fn create_immutable_file(file_path: &Path, contents: &[u8]) -> io::Result<()> {
    let content_dir = file_path.parent().unwrap_or_else(|| Path::new("."));
    let filename = file_path.file_name().unwrap_or_default().to_string_lossy();

    let (temp_path, mut temp_file) = loop {
        let temp_path = content_dir.join(format!(
            ".{}.{}.{}.tmp",
            filename,
            std::process::id(),
            rand::random::<u64>()
        ));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&temp_path)
        {
            Ok(file) => break (temp_path, file),
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(error) => return Err(error),
        }
    };

    let result = (|| {
        temp_file.write_all(contents)?;
        temp_file.sync_all()?;
        fs::hard_link(&temp_path, file_path)
    })();

    drop(temp_file);
    let _ = fs::remove_file(temp_path);
    result
}

pub fn post_file_exists(post_id: &str) -> bool {
    post_file_exists_in_dir(post_id, ".")
}

pub fn post_file_exists_in_dir(post_id: &str, base_dir: &str) -> bool {
    let filename = format!("{}.md", post_id);
    Path::new(base_dir).join("content").join(filename).exists()
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::{Datelike, Utc};
    use serial_test::serial;
    use std::path::PathBuf;
    use tempfile::tempdir;

    fn setup_test_env() -> (tempfile::TempDir, PathBuf) {
        let temp_dir = tempdir().unwrap();
        let content_dir = temp_dir.path().join("content");
        std::fs::create_dir_all(&content_dir).unwrap();
        (temp_dir, content_dir)
    }

    #[test]
    fn test_ensure_content_directory() {
        let (_temp_dir, content_dir) = setup_test_env();

        // Test that our setup worked - content directory should exist
        assert!(content_dir.exists());
        assert!(content_dir.is_dir());
    }

    #[test]
    #[serial]
    fn test_save_and_load_post() {
        let (temp_dir, _content_dir) = setup_test_env();

        let post = Post {
            id: "test-post-01-01-2024".to_string(),
            title: "Test Post".to_string(),
            author: "Test Author".to_string(),
            content: "<p>Rendered content</p>".to_string(),
            raw_content: "Raw content here".to_string(),
            created_at: Utc::now(),
        };

        let temp_path = temp_dir.path().to_str().unwrap();

        // Save post
        assert!(save_post_to_file_in_dir(&post, temp_path).is_ok());

        // Check file exists
        assert!(post_file_exists_in_dir("test-post-01-01-2024", temp_path));
    }

    #[test]
    #[serial]
    fn test_load_nonexistent_post() {
        let (temp_dir, _content_dir) = setup_test_env();

        let temp_path = temp_dir.path().to_str().unwrap();

        // Test that a non-existent post doesn't exist
        assert!(!post_file_exists_in_dir("nonexistent-post", temp_path));
    }

    #[test]
    #[serial]
    fn test_save_refuses_to_overwrite_existing_post() {
        let (temp_dir, _content_dir) = setup_test_env();
        let temp_path = temp_dir.path().to_str().unwrap();

        let first = Post {
            id: "immutable-01-01-2024".to_string(),
            title: "Immutable".to_string(),
            author: "".to_string(),
            content: String::new(),
            raw_content: "FIRST-CONTENT".to_string(),
            created_at: Utc::now(),
        };
        save_post_to_file_in_dir(&first, temp_path).unwrap();

        let second = Post {
            raw_content: "SECOND-CONTENT".to_string(),
            ..first.clone()
        };
        assert_eq!(
            save_post_to_file_in_dir(&second, temp_path)
                .unwrap_err()
                .kind(),
            std::io::ErrorKind::AlreadyExists
        );

        let on_disk = fs::read_to_string(
            temp_dir
                .path()
                .join("content")
                .join("immutable-01-01-2024.md"),
        )
        .unwrap();
        assert!(on_disk.contains("FIRST-CONTENT"));
        assert!(!on_disk.contains("SECOND-CONTENT"));
        assert!(fs::read_dir(temp_dir.path().join("content"))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")));
    }

    #[test]
    #[serial]
    fn test_concurrent_saves_create_only_one_immutable_file() {
        let (temp_dir, _content_dir) = setup_test_env();
        let temp_path = temp_dir.path().to_str().unwrap().to_string();
        let barrier = std::sync::Arc::new(std::sync::Barrier::new(6));
        let mut workers = Vec::new();

        for worker in 0..6 {
            let barrier = std::sync::Arc::clone(&barrier);
            let temp_path = temp_path.clone();
            workers.push(std::thread::spawn(move || {
                let post = Post {
                    id: "concurrent-immutable-01-01-2024".to_string(),
                    title: "Immutable".to_string(),
                    author: String::new(),
                    content: String::new(),
                    raw_content: format!("WORKER-{}-CONTENT", worker),
                    created_at: Utc::now(),
                };
                barrier.wait();
                save_post_to_file_in_dir(&post, &temp_path)
            }));
        }

        let results: Vec<io::Result<()>> = workers
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect();
        assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
        assert!(results.iter().all(|result| match result {
            Ok(()) => true,
            Err(error) => error.kind() == io::ErrorKind::AlreadyExists,
        }));

        let on_disk = fs::read_to_string(
            temp_dir
                .path()
                .join("content")
                .join("concurrent-immutable-01-01-2024.md"),
        )
        .unwrap();
        assert_eq!(on_disk.matches("WORKER-").count(), 1);
        assert!(fs::read_dir(temp_dir.path().join("content"))
            .unwrap()
            .all(|entry| !entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .ends_with(".tmp")));
    }

    #[test]
    #[serial]
    fn test_delete_post_file() {
        let (temp_dir, _content_dir) = setup_test_env();

        let temp_path = temp_dir.path().to_str().unwrap();

        let post = Post {
            id: "delete-test-01-01-2024".to_string(),
            title: "Delete Test".to_string(),
            author: "Test Author".to_string(),
            content: "<p>Content</p>".to_string(),
            raw_content: "Content".to_string(),
            created_at: Utc::now(),
        };

        // Save and verify exists
        save_post_to_file_in_dir(&post, temp_path).unwrap();
        assert!(post_file_exists_in_dir("delete-test-01-01-2024", temp_path));

        // Delete the file
        let file_path = temp_dir
            .path()
            .join("content")
            .join("delete-test-01-01-2024.md");
        fs::remove_file(file_path).unwrap();
        assert!(!post_file_exists_in_dir(
            "delete-test-01-01-2024",
            temp_path
        ));
    }

    #[test]
    #[serial]
    fn test_file_format() {
        let (temp_dir, _content_dir) = setup_test_env();

        let temp_path = temp_dir.path().to_str().unwrap();

        let post = Post {
            id: "format-test-01-01-2024".to_string(),
            title: "Format Test".to_string(),
            author: "Test Author".to_string(),
            content: "<p>Rendered</p>".to_string(),
            raw_content: "This is the user content\nWith multiple lines".to_string(),
            created_at: Utc::now(),
        };

        assert!(save_post_to_file_in_dir(&post, temp_path).is_ok());

        // Read raw file content to verify format
        let file_path = temp_dir
            .path()
            .join("content")
            .join("format-test-01-01-2024.md");
        let raw_file = fs::read_to_string(file_path).unwrap();
        let lines: Vec<&str> = raw_file.lines().collect();

        // YAML frontmatter format
        assert_eq!(lines[0], "---");
        assert_eq!(lines[1], "title: Format Test");
        let current_year = post.created_at.year();
        assert!(lines[2].starts_with("date: "));
        assert!(lines[2].contains(&current_year.to_string()));
        assert_eq!(lines[3], "author: Test Author");
        assert_eq!(
            lines[4],
            format!(
                "generator: {} v{}",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION")
            )
        );
        assert_eq!(lines[5], "---");
        assert_eq!(lines[6], "");
        assert_eq!(lines[7], "This is the user content");
        assert_eq!(lines[8], "With multiple lines");
    }

    #[test]
    #[serial]
    fn test_file_format_no_author() {
        let (temp_dir, _content_dir) = setup_test_env();

        let temp_path = temp_dir.path().to_str().unwrap();

        let post = Post {
            id: "no-author-test-01-01-2024".to_string(),
            title: "No Author Test".to_string(),
            author: "".to_string(),
            content: "<p>Rendered</p>".to_string(),
            raw_content: "Content without author".to_string(),
            created_at: Utc::now(),
        };

        assert!(save_post_to_file_in_dir(&post, temp_path).is_ok());

        // Read raw file content to verify format
        let file_path = temp_dir
            .path()
            .join("content")
            .join("no-author-test-01-01-2024.md");
        let raw_file = fs::read_to_string(file_path).unwrap();
        let lines: Vec<&str> = raw_file.lines().collect();

        assert_eq!(lines[0], "---");
        assert_eq!(lines[1], "title: No Author Test");
        let current_year = post.created_at.year();
        assert!(lines[2].starts_with("date: "));
        assert!(lines[2].contains(&current_year.to_string()));
        assert_eq!(
            lines[3],
            format!(
                "generator: {} v{}",
                env!("CARGO_PKG_NAME"),
                env!("CARGO_PKG_VERSION")
            )
        );
        assert_eq!(lines[4], "---");
        assert_eq!(lines[5], "");
        assert_eq!(lines[6], "Content without author");
    }
}
