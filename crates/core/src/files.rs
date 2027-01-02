//! Basic work with files: make a folder, and open a document by its name.
//! Only in Downloads, Documents and Desktop. Nothing here changes or deletes
//! a file, and programs and scripts are never opened.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::apps;
use crate::commands::Folder;
use crate::router;
use crate::types::{Error, Result};

/// Files that only show something. Office files with macros are missing on
/// purpose.
const DOCUMENTS: &[&str] = &[
    "pdf", "txt", "md", "csv", "rtf", "docx", "xlsx", "pptx", "odt", "ods", "odp", "png", "jpg",
    "jpeg", "gif", "webp", "bmp", "heic", "mp3", "wav", "m4a", "flac", "mp4", "mkv", "mov", "webm",
];
const MAX_DEPTH: usize = 4;
const MAX_FILES: usize = 30_000;
const SEARCH_LIMIT: Duration = Duration::from_secs(3);
const MAX_CHOICES: usize = 5;

fn ending(name: &str) -> String {
    let ending = name.rsplit_once('.').map_or("", |(_, ending)| ending);
    ending.to_lowercase()
}

/// "report.pdf", but not "setup.exe" or "example.com".
pub fn is_document(name: &str) -> bool {
    !name.contains(['\\', '/', ':']) && DOCUMENTS.contains(&ending(name.trim()).as_str())
}

/// Windows' rules for names, in simple words.
fn check_name(name: &str) -> Result<()> {
    if name.is_empty() {
        return Err(Error::failed(
            "the folder needs a name. Say, for example: create a folder called Work in documents.",
        ));
    }
    let base = name.split('.').next().unwrap_or_default().to_uppercase();
    let numbered = |start: &str| {
        base.strip_prefix(start)
            .is_some_and(|n| n.len() == 1 && n.chars().all(|c| c.is_ascii_digit()))
    };
    let reserved =
        ["CON", "PRN", "AUX", "NUL"].contains(&base.as_str()) || numbered("COM") || numbered("LPT");
    let bad = name
        .chars()
        .any(|c| c.is_control() || "\\/:*?\"<>|".contains(c));
    if bad || reserved || name.ends_with(['.', ' ']) || name.chars().count() > 100 {
        return Err(Error::refused(
            "Windows does not allow this folder name. Use letters, digits and spaces.",
        ));
    }
    Ok(())
}

pub fn check_new_folder(name: &str, place: Folder) -> Result<PathBuf> {
    check_name(name)?;
    let path = apps::folder_path(place)?.join(name);
    if path.exists() {
        return Err(Error::failed(format!(
            "\"{name}\" is already there. Nothing was changed."
        )));
    }
    Ok(path)
}

pub fn create_folder(path: &Path) -> Result<()> {
    std::fs::create_dir(path).map_err(|_| {
        Error::failed("Windows did not let me make this folder. Try another name or place.")
    })
}

/// Find one document by the name the user said, or a folder with exactly this
/// name if there is no such document.
pub fn find(name: &str, place: Option<Folder>) -> Result<PathBuf> {
    let places = match place {
        Some(place) => vec![place],
        None => vec![Folder::Desktop, Folder::Documents, Folder::Downloads],
    };
    let mut roots = Vec::new();
    for place in places {
        roots.push(apps::folder_path(place)?);
    }
    find_in(name, &roots)
}

fn find_in(name: &str, roots: &[PathBuf]) -> Result<PathBuf> {
    if name.contains(['\\', '/', ':'])
        || (!ending(name).is_empty() && !is_document(name) && !name.contains(' '))
    {
        return Err(Error::refused(
            "I only open documents, pictures, music and videos by name. Please open this file \
             yourself.",
        ));
    }
    // "budget 2026" also finds "Budget_2026.xlsx".
    let simple = |text: &str| router::normalize(&text.replace(['_', '-'], " "));
    let wanted = simple(name);
    let (mut exact, mut close, mut folders) = (Vec::new(), Vec::new(), Vec::new());
    let (mut waiting, mut seen) = (Vec::new(), 0);
    waiting.extend(roots.iter().map(|root| (root.clone(), 0)));
    let end = Instant::now() + SEARCH_LIMIT;
    while let Some((folder, depth)) = waiting.pop() {
        let Ok(entries) = std::fs::read_dir(folder) else {
            continue;
        };
        for entry in entries.flatten() {
            seen += 1;
            if seen > MAX_FILES || Instant::now() > end {
                break;
            }
            let file = entry.file_name().to_string_lossy().into_owned();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let skip = file.starts_with('.') || file == "node_modules" || file == "target";
                // Windows gives names with such an ending a life of their own.
                if !skip && !file.contains('{') && simple(&file) == wanted {
                    folders.push(entry.path());
                }
                if depth + 1 < MAX_DEPTH && !skip {
                    waiting.push((entry.path(), depth + 1));
                }
            } else if kind.is_file() && is_document(&file) {
                let full = simple(&file);
                let stem = simple(file.rsplit_once('.').map_or(&file[..], |(stem, _)| stem));
                if full == wanted || stem == wanted {
                    exact.push(entry.path());
                } else if stem.starts_with(&wanted) && wanted.chars().count() >= 3 {
                    close.push(entry.path());
                }
            }
        }
    }
    let mut found = match (exact.is_empty(), folders.len()) {
        (false, _) => exact,
        (true, 1) => folders,
        (true, _) => close,
    };
    match found.len() {
        0 => Err(Error::failed(format!(
            "I found no document called \"{name}\" in Downloads, Documents or on the Desktop."
        ))),
        1 => Ok(found.remove(0)),
        _ => {
            let names: Vec<String> = found
                .iter()
                .take(MAX_CHOICES)
                .map(|path| {
                    let last: Vec<_> = path.iter().rev().take(2).collect();
                    let part =
                        |i: usize| last.get(i).map(|p| p.to_string_lossy()).unwrap_or_default();
                    format!("{} (in {})", part(0), part(1))
                })
                .collect();
            Err(Error::paused(format!(
                "there are several: {}. Use the full name and the folder.",
                names.join(", ")
            )))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_documents_count() {
        for name in ["report.pdf", "My Trip.JPG", "a.b.docx"] {
            assert!(is_document(name), "{name}");
        }
        for name in [
            "setup.exe",
            "a.pdf.exe",
            "run.bat",
            "x.lnk",
            "book.docm",
            "page.html",
            "example.com",
            "notes",
            r"C:\a.pdf",
            "",
        ] {
            assert!(!is_document(name), "{name}");
        }
    }

    #[test]
    fn bad_folder_names_are_refused() {
        for name in ["a/b", r"..\x", "..", "CON", "com1", "x:", "what?", "end."] {
            assert!(matches!(check_name(name), Err(Error::Refused(_))), "{name}");
        }
        assert!(matches!(check_name(""), Err(Error::Failed(_))));
        for name in ["Invoices", "Trip Photos 2026", "Größe", "content", "v1.2"] {
            assert!(check_name(name).is_ok(), "{name}");
        }
    }

    #[test]
    fn a_document_is_found_by_its_spoken_name() {
        let root = std::env::temp_dir().join(format!("hukum-files-{}", std::process::id()));
        let deep = root.join("Work").join("2026");
        std::fs::create_dir_all(&deep).unwrap();
        for file in [
            "Budget_2026.xlsx",
            "notes.txt",
            "notes.exe",
            "plan-a.pdf",
            "plan-b.pdf",
        ] {
            std::fs::write(deep.join(file), "x").unwrap();
        }
        let find = |name| find_in(name, std::slice::from_ref(&root));
        assert!(find("budget 2026").unwrap().ends_with("Budget_2026.xlsx"));
        assert!(find("notes").unwrap().ends_with("notes.txt"));
        assert!(find("notes.txt").is_ok());
        assert!(matches!(find("plan"), Err(Error::Paused(_))));
        assert!(matches!(find("secret"), Err(Error::Failed(_))));
        for name in ["notes.exe", r"..\notes.txt", "C:/x.txt"] {
            assert!(matches!(find(name), Err(Error::Refused(_))), "{name}");
        }
        // A folder opens by its exact name, and only if no document has that name.
        std::fs::create_dir_all(root.join("Holiday Plans")).unwrap();
        std::fs::create_dir_all(root.join("notes")).unwrap();
        assert!(find("holiday plans").unwrap().ends_with("Holiday Plans"));
        assert!(find("holiday").is_err());
        assert!(find("notes").unwrap().ends_with("notes.txt"));
        std::fs::remove_dir_all(root).unwrap();
    }
}
