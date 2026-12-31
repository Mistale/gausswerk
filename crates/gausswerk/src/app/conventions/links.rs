//! That the docs' links, and what names their sections, lead somewhere.

use std::path::{Path, PathBuf};
use std::process::Command;

use super::sources::*;

/// The anchor GitHub gives a heading: lowercase, without punctuation, a
/// hyphen for each space.
fn anchor(heading: &str) -> String {
    heading
        .trim()
        .to_lowercase()
        .chars()
        .filter(|c| c.is_alphanumeric() || matches!(c, ' ' | '-' | '_'))
        .map(|c| if c == ' ' { '-' } else { c })
        .collect()
}

/// A page's lines outside its code blocks.
fn prose(page: &str) -> Vec<&str> {
    let mut fenced = false;
    page.lines()
        .filter(|line| {
            let fence = line.trim_start().starts_with("```");
            fenced ^= fence;
            !fenced && !fence
        })
        .collect()
}

/// The links in a page's text, as written: `file#heading`.
fn links(page: &str) -> impl Iterator<Item = &str> {
    prose(page)
        .into_iter()
        .flat_map(|line| line.split("](").skip(1))
        .filter_map(|rest| rest.split_once(')'))
        .map(|(link, _)| link)
}

/// Whether `link`, on `page`, leads to a file that's there and, if it
/// names one, a heading in it.
fn leads_somewhere(page: &Path, link: &str) -> bool {
    let (file, heading) = link.split_once('#').unwrap_or((link, ""));
    let target = if file.is_empty() {
        page.to_path_buf()
    } else {
        page.parent().unwrap().join(file)
    };
    if heading.is_empty() {
        return target.exists();
    }
    let Ok(text) = std::fs::read_to_string(&target) else {
        return false;
    };
    prose(&text)
        .iter()
        .filter(|line| line.starts_with('#'))
        .any(|line| anchor(line.trim_start_matches('#')) == heading)
}

/// Every relative link in the README and the docs leads to a file, and its
/// `#anchor` to a heading there: a page renamed or a section moved leaves
/// readers of the others at a dead end.
#[test]
fn the_docs_links_lead_somewhere() {
    let root = root();
    let mut pages = files_with(&root.join("docs"), &["md"]);
    pages.extend(["README.md", "CONTRIBUTING.md", "SECURITY.md"].map(|name| root.join(name)));
    let mut broken = Vec::new();
    for page in &pages {
        let text = std::fs::read_to_string(page).unwrap();
        for link in links(&text).filter(|link| !link.contains("://")) {
            if !leads_somewhere(page, link) {
                let page = page.strip_prefix(&root).unwrap().display();
                broken.push(format!("{page}: {link}"));
            }
        }
    }
    assert!(broken.is_empty(), "links that lead nowhere: {broken:#?}");
}

/// The sections `text` names after a page, as in `docs/ux-grammar.md`, "Sections": each with its
/// page. A comment's lines are joined, as a name can go on in the next.
fn sections_named(text: &str) -> Vec<(String, String)> {
    let joined: String = text
        .lines()
        .map(|line| line.trim_start().trim_start_matches(['/', '!', '#', '*']))
        .flat_map(|line| [line.trim(), " "])
        .collect();
    // In a string literal the quotes are escaped.
    let joined = joined.replace("\\\"", "\"");
    let mut named = Vec::new();
    for (at, _) in joined.match_indices(".md") {
        let in_path = |c: char| c.is_alphanumeric() || matches!(c, '/' | '-' | '_' | '.');
        let start = joined[..at].trim_end_matches(in_path).len();
        let rest = &joined[at + ".md".len()..];
        let quoted = rest.trim_start_matches(['`', ',', ' ', '(']);
        // Right after the page, a quote ends a string that holds its name.
        if quoted.len() < rest.len()
            && let Some((section, _)) = quoted.strip_prefix('"').and_then(|q| q.split_once('"'))
        {
            let section = section.trim_end_matches([',', '.']);
            named.push((joined[start..at].to_owned() + ".md", section.to_owned()));
        }
    }
    named
}

/// Whether `page` has the section: a heading, or a rule in bold, that starts so.
fn has_section(page: &str, section: &str) -> bool {
    prose(page).iter().any(|line| {
        let line = line.trim_start();
        let title = line.trim_start_matches(['#', '-', '*', ' ']);
        (line.starts_with('#') || line.contains("**"))
            && title
                .replace('`', "")
                .starts_with(&section.replace('`', ""))
    })
}

/// The files in git that people write and may name a page in, but for the contract's released
/// copies, which stay as they were. `None` without git, or its folder.
fn written_files(root: &Path) -> Option<Vec<PathBuf>> {
    let listed = Command::new("git")
        .args(["ls-files", "--", ":!CHANGELOG.md", ":!*/wit-released/*"])
        .args(["*.rs", "*.wgsl", "*.wit", "*.md", "*.go", "*.ts", "*.mjs"])
        .current_dir(root)
        .output()
        .ok()
        .filter(|output| output.status.success())?;
    let listed = String::from_utf8(listed.stdout).unwrap();
    let files = listed.lines().map(|file| root.join(file));
    // One deleted is listed until that's staged.
    Some(files.filter(|file| file.exists()).collect())
}

/// A section named in a comment, a message or a page (`docs/ux-grammar.md`, "Sections") is on that
/// page: no link breaks when it moves to another. CHANGELOG.md is left out, as a release's section
/// tells of the docs it came with.
#[test]
fn the_docs_sections_are_where_theyre_said_to_be() {
    let root = root();
    let Some(files) = written_files(&root) else {
        eprintln!("skipped: not in a git repository");
        return;
    };
    let (mut found, mut lost) = (0, Vec::new());
    for file in &files {
        let text = std::fs::read_to_string(file).unwrap();
        for (page, section) in sections_named(&text) {
            found += 1;
            let there = std::fs::read_to_string(root.join(&page));
            if !there.is_ok_and(|there| has_section(&there, &section)) {
                let file = file.strip_prefix(&root).unwrap().display();
                lost.push(format!("{file}: {page}, \"{section}\""));
            }
        }
    }
    assert!(found > 20, "the check finds few sections: {found}");
    assert!(
        lost.is_empty(),
        "sections that aren't on the page named (paths are from the repo's root): {lost:#?}"
    );
}

/// The files a page names in backticks outside its code blocks, such as `range.rs` or
/// `plugins/wasm-js/build.mjs`: a name with an extension of the files the repository holds.
fn files_named(page: &str) -> Vec<&str> {
    const EXTENSIONS: [&str; 9] = ["rs", "wit", "wgsl", "toml", "json", "mjs", "ts", "go", "md"];
    let in_name = |c: char| c.is_alphanumeric() || matches!(c, '_' | '-' | '/' | '.');
    prose(page)
        .into_iter()
        // The pieces between a pair of backticks are the odd ones.
        .flat_map(|line| line.split('`').skip(1).step_by(2))
        .filter(|name| {
            name.rsplit_once('.').is_some_and(|(stem, extension)| {
                !stem.is_empty() && stem.chars().all(in_name) && EXTENSIONS.contains(&extension)
            })
        })
        .collect()
}

/// The folder a page says its files are in, as in "Files named here are in
/// `plugins/wasm-example/src`.": other folders have files of the same names
/// (`layers.rs`, `menu.rs`), which would hide one renamed there.
fn folder_named(page: &str) -> Option<&str> {
    const MARKER: &str = "Files named here are in";
    for line in prose(page) {
        if let Some((_, rest)) = line.split_once(MARKER) {
            let folder = rest
                .trim_start()
                .strip_prefix('`')
                .and_then(|rest| rest.split_once('`'))
                .map(|(folder, _)| folder)
                .filter(|folder| !folder.is_empty());
            assert!(
                folder.is_some(),
                "the folder after \"{MARKER}\" has to be in backticks on the same line: {line}"
            );
            return folder;
        }
    }
    None
}

/// Every file the plugin guide names, such as `opacity_filter.rs` for an example, is in the
/// repository: one renamed would send the guide's readers to a file that isn't there.
#[test]
fn the_plugin_guide_names_files_that_are_there() {
    let root = root();
    let listed = Command::new("git")
        .arg("ls-files")
        .current_dir(&root)
        .output()
        .ok()
        .filter(|output| output.status.success());
    let Some(listed) = listed else {
        eprintln!("skipped: not in a git repository");
        return;
    };
    let listed = String::from_utf8(listed.stdout).unwrap();
    // One deleted is listed until that's staged.
    let files: Vec<&str> = listed
        .lines()
        .filter(|file| root.join(file).exists())
        .collect();
    let is_there = |name: &str, folder: Option<&str>| match folder {
        Some(folder) if !name.contains('/') => {
            let path = format!("{}/{name}", folder.trim_end_matches('/'));
            files.contains(&path.as_str())
        }
        _ => {
            let ending = format!("/{name}");
            files
                .iter()
                .any(|file| *file == name || file.ends_with(&ending))
        }
    };
    let mut pages = files_with(&root.join("docs/plugins"), &["md"]);
    pages.push(root.join("docs/plugins.md"));
    let (mut found, mut missing) = (0, Vec::new());
    for page in pages {
        let text = std::fs::read_to_string(&page).unwrap();
        let folder = folder_named(&text);
        let page = page.strip_prefix(&root).unwrap().display();
        for name in files_named(&text) {
            found += 1;
            if !is_there(name, folder) {
                let entry = format!("{page}: {name}");
                if !missing.contains(&entry) {
                    missing.push(entry);
                }
            }
        }
    }
    assert!(found > 40, "the check finds few file names: {found}");
    assert!(
        missing.is_empty(),
        "files the plugin guide names that aren't in the repository: {missing:#?}"
    );
}
