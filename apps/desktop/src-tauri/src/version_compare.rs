use serde::Serialize;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Command, Stdio},
};
use texture_core::{compare_versions, TexturePair, VersionComparison};

use crate::{Cmd, Failure};

const LIMIT: usize = 8 * 1024 * 1024;

fn failure(code: &str, message: &str) -> Failure {
    Failure::new(code, message)
}

fn git_program() -> Cmd<PathBuf> {
    // Use absolute PATH entries only: do not search the app/workspace current directory.
    let filename = if cfg!(windows) { "git.exe" } else { "git" };
    std::env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| std::env::split_paths(&paths).collect::<Vec<_>>())
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(filename))
        .find(|file| file.is_file())
        .ok_or_else(|| failure("GIT_UNAVAILABLE", "Git is not installed or is not on PATH."))
}

fn clean_git_command() -> Cmd<Command> {
    let mut cmd = Command::new(git_program()?);
    for (key, _) in std::env::vars_os() {
        if key
            .to_string_lossy()
            .to_ascii_uppercase()
            .starts_with("GIT_")
        {
            cmd.env_remove(key);
        }
    }
    Ok(cmd)
}

fn git(root: &Path, args: &[&str], limit: usize) -> Cmd<Option<Vec<u8>>> {
    let mut cmd = clean_git_command()?;
    cmd.env("GIT_CONFIG_NOSYSTEM", "1")
        .env(
            "GIT_CONFIG_GLOBAL",
            if cfg!(windows) { "NUL" } else { "/dev/null" },
        )
        .env("GIT_NO_REPLACE_OBJECTS", "1")
        .env("GIT_NO_LAZY_FETCH", "1")
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("GIT_TERMINAL_PROMPT", "0")
        .env("GIT_ALLOW_PROTOCOL", "")
        .args([
            "--no-pager",
            "--literal-pathspecs",
            "-c",
            "core.fsmonitor=false",
            "-C",
        ])
        .arg(root)
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .stdout(Stdio::piped());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x08000000);
    }
    let mut child = cmd
        .spawn()
        .map_err(|_| failure("GIT_UNAVAILABLE", "Git could not be started."))?;
    let mut out = Vec::new();
    let read = child
        .stdout
        .take()
        .expect("stdout piped")
        .take((limit + 1) as u64)
        .read_to_end(&mut out);
    if read.is_err() || out.len() > limit {
        let _ = child.kill();
        let _ = child.wait();
        return Err(failure(
            "VERSION_LIMIT",
            "Git output exceeds the supported size or could not be read.",
        ));
    }
    let status = child
        .wait()
        .map_err(|_| failure("GIT_FAILED", "Git could not complete."))?;
    Ok(status.success().then_some(out))
}

fn strings(raw: Vec<u8>) -> Cmd<Vec<String>> {
    let text = String::from_utf8(raw)
        .map_err(|_| failure("GIT_ENCODING", "Expected UTF-8 Git output."))?;
    Ok(text.lines().map(str::to_owned).collect())
}

pub(crate) fn refs(root: &Path) -> Cmd<Vec<String>> {
    if git(root, &["rev-parse", "--is-inside-work-tree"], 128)?
        .map(strings)
        .transpose()?
        .as_deref()
        != Some(&["true".to_owned()])
    {
        return Ok(Vec::new());
    }
    let data = git(
        root,
        &[
            "for-each-ref",
            "--count=512",
            "--format=%(refname)",
            "refs/heads/",
            "refs/remotes/",
            "refs/tags/",
        ],
        256 * 1024,
    )?
    .ok_or_else(|| failure("GIT_FAILED", "Could not read local Git refs."))?;
    strings(data)
}

fn oid(raw: &str) -> bool {
    matches!(raw.len(), 40 | 64) && raw.bytes().all(|b| b.is_ascii_hexdigit())
}

fn git_path(root: &Path, asset: &str) -> Cmd<String> {
    if !Path::new(asset)
        .extension()
        .and_then(|ext| ext.to_str())
        .is_some_and(|ext| ext.eq_ignore_ascii_case("png"))
        || asset.len() > 2048
        || asset.contains(['\\', ':'])
        || asset.chars().any(char::is_control)
        || asset.split('/').any(|part| matches!(part, "" | "." | ".."))
    {
        return Err(failure(
            "INVALID_ASSET",
            "Expected a relative PNG asset path.",
        ));
    }
    let raw = git(root, &["rev-parse", "--show-prefix"], 4096)?
        .ok_or_else(|| failure("GIT_FAILED", "Could not resolve the workspace Git path."))?;
    let prefix = String::from_utf8(raw)
        .map_err(|_| failure("GIT_ENCODING", "Expected a UTF-8 workspace path."))?;
    let prefix = prefix.trim_end_matches(['\r', '\n']);
    if prefix.chars().any(char::is_control) {
        return Err(failure("INVALID_ASSET", "Unsupported workspace prefix."));
    }
    Ok(format!("{prefix}{asset}"))
}

fn blob(root: &Path, commit: &str, path: &str) -> Cmd<Option<Vec<u8>>> {
    let line = git(
        root,
        &["ls-tree", "-z", "--full-tree", commit, "--", path],
        4096,
    )?
    .ok_or_else(|| failure("GIT_FAILED", "Could not read the Git tree."))?;
    if line.is_empty() {
        return Ok(None);
    }
    let line = std::str::from_utf8(&line)
        .map_err(|_| failure("GIT_ENCODING", "Expected a UTF-8 tree entry."))?;
    let (header, actual) = line
        .split_once('\t')
        .ok_or_else(|| failure("GIT_FAILED", "Invalid Git tree entry."))?;
    let mut fields = header.split(' ');
    let (Some("100644" | "100755"), Some("blob"), Some(object), None) =
        (fields.next(), fields.next(), fields.next(), fields.next())
    else {
        return Err(failure(
            "UNSUPPORTED_BLOB",
            "A source is not a regular Git file.",
        ));
    };
    if actual.strip_suffix('\0') != Some(path) || !oid(object) {
        return Err(failure(
            "GIT_FAILED",
            "The tree entry did not match the requested source.",
        ));
    }
    let bytes = git(root, &["cat-file", "blob", object], LIMIT)?.ok_or_else(|| {
        failure(
            "UNAVAILABLE_BLOB",
            "The source object is not available locally.",
        )
    })?;
    if bytes.starts_with(b"version https://git-lfs.github.com/spec/v1\n") {
        return Err(failure(
            "UNAVAILABLE_BLOB",
            "This Git LFS source is a pointer, not an available texture.",
        ));
    }
    Ok(Some(bytes))
}

fn pair(root: &Path, commit: &str, path: &str) -> Cmd<Option<TexturePair>> {
    let png = blob(root, commit, path)?;
    let sidecar = blob(root, commit, &format!("{path}.mcmeta"))?;
    if png.is_none() && sidecar.is_some() {
        return Err(failure(
            "ORPHAN_SIDECAR",
            "Git version includes animation metadata without its PNG.",
        ));
    }
    Ok(png.map(|png| TexturePair { png, sidecar }))
}

#[derive(Serialize, Clone, Debug, PartialEq, Eq)]
pub(crate) struct Refs {
    base: Option<String>,
    ours: Option<String>,
    theirs: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Review {
    pub comparison_id: Option<String>,
    mode: &'static str,
    pub refs: Refs,
    pub comparison: VersionComparison,
}

#[derive(Clone)]
pub(crate) struct Request {
    pub ours: String,
    pub theirs: String,
    pub asset_id: String,
}

#[derive(Clone)]
pub(crate) struct Pending {
    pub id: String,
    pub session_id: u64,
    pub args: Request,
    pub refs: Refs,
}

pub(crate) fn compare(root: &Path, request: &Request) -> Cmd<Review> {
    let available = refs(root)?;
    if !available.contains(&request.ours) || !available.contains(&request.theirs) {
        return Err(failure(
            "UNKNOWN_REF",
            "Choose two available local Git refs.",
        ));
    }
    let resolve = |name: &str| -> Cmd<String> {
        let name = format!("{name}^{{commit}}");
        let data = git(
            root,
            &["rev-parse", "--verify", "--end-of-options", &name],
            1024,
        )?
        .ok_or_else(|| {
            failure(
                "UNKNOWN_REF",
                "Could not resolve the ref to a local commit.",
            )
        })?;
        let mut result = strings(data)?;
        if result.len() != 1 || !oid(&result[0]) {
            return Err(failure(
                "GIT_FAILED",
                "Could not verify the commit identity.",
            ));
        }
        Ok(result.remove(0))
    };
    let ours = resolve(&request.ours)?;
    let theirs = resolve(&request.theirs)?;
    let base = if let Some(raw) = git(root, &["merge-base", "--all", &ours, &theirs], 4096)? {
        let mut items = strings(raw)?;
        if items.iter().any(|item| !oid(item)) {
            return Err(failure(
                "GIT_FAILED",
                "Could not verify common ancestor identities.",
            ));
        }
        // Ambiguous histories are still useful to compare, never to merge.
        if items.len() == 1 { items.pop() } else { None }
    } else {
        None
    };
    let path = git_path(root, &request.asset_id)?;
    // ls-tree --full-tree interprets paths from the repo root, independent of -C.
    let a = base
        .as_deref()
        .map(|id| pair(root, id, &path))
        .transpose()?
        .flatten();
    let b = pair(root, &ours, &path)?;
    let c = pair(root, &theirs, &path)?;
    Ok(Review {
        comparison_id: None,
        mode: "git",
        refs: Refs {
            base,
            ours: Some(ours),
            theirs: Some(theirs),
        },
        comparison: compare_versions(a.as_ref(), b.as_ref(), c.as_ref())?,
    })
}

fn copy_pair(path: &Path) -> Cmd<TexturePair> {
    if path
        .extension()
        .and_then(|s| s.to_str())
        .map(|s| s.to_ascii_lowercase())
        .as_deref()
        != Some("png")
    {
        return Err(failure("INVALID_ASSET", "Choose a PNG texture."));
    }
    let read = |path: &Path| -> Cmd<Option<Vec<u8>>> {
        match fs::File::open(path) {
            Ok(f) => {
                if !f.metadata().map(|m| m.is_file()).unwrap_or(false) {
                    return Err(failure("INVALID_ASSET", "Choose a regular texture file."));
                }
                let mut bytes = Vec::new();
                f.take((LIMIT + 1) as u64)
                    .read_to_end(&mut bytes)
                    .map_err(|_| {
                        failure("FILE_UNAVAILABLE", "Could not read the selected pair.")
                    })?;
                if bytes.len() > LIMIT {
                    return Err(failure("VERSION_LIMIT", "The selected file is too large."));
                }
                Ok(Some(bytes))
            }
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(_) => Err(failure(
                "FILE_UNAVAILABLE",
                "Could not read the selected pair.",
            )),
        }
    };
    let mut sidecar = path.as_os_str().to_os_string();
    sidecar.push(".mcmeta");
    Ok(TexturePair {
        png: read(path)?
            .ok_or_else(|| failure("FILE_UNAVAILABLE", "Selected PNG was not found."))?,
        sidecar: read(&PathBuf::from(sidecar))?,
    })
}

pub(crate) fn copies(ours: &Path, theirs: &Path) -> Cmd<Review> {
    let a = copy_pair(ours)?;
    let b = copy_pair(theirs)?;
    Ok(Review {
        comparison_id: None,
        mode: "copies",
        refs: Refs {
            base: None,
            ours: None,
            theirs: None,
        },
        comparison: compare_versions(None, Some(&a), Some(&b))?,
    })
}

pub(crate) fn outside_repo(root: &Path, target: &Path) -> Cmd<PathBuf> {
    let raw = git(
        root,
        &[
            "rev-parse",
            "--path-format=absolute",
            "--show-toplevel",
            "--absolute-git-dir",
            "--git-common-dir",
        ],
        16384,
    )?
    .ok_or_else(|| failure("GIT_FAILED", "Could not identify the Git worktree."))?;
    let names = strings(raw)?;
    if names.len() != 3 {
        return Err(failure("GIT_FAILED", "Invalid Git worktree path."));
    }
    let parent = target
        .parent()
        .and_then(|path| fs::canonicalize(path).ok())
        .ok_or_else(|| {
            failure(
                "INVALID_DESTINATION",
                "Choose an existing output directory outside the Git worktree.",
            )
        })?;
    for name in names {
        let forbidden = fs::canonicalize(name)
            .map_err(|_| failure("GIT_FAILED", "Could not resolve a protected Git directory."))?;
        let a = parent.to_string_lossy().to_ascii_lowercase();
        let b = forbidden.to_string_lossy().to_ascii_lowercase();
        if parent.starts_with(&forbidden)
            || a == b
            || a.starts_with(&format!("{}\\", b.trim_end_matches('\\')))
        {
            return Err(failure(
                "INVALID_DESTINATION",
                "Choose an output directory outside the Git worktree and metadata.",
            ));
        }
    }
    let name = target
        .file_name()
        .ok_or_else(|| failure("INVALID_DESTINATION", "Choose an output PNG filename."))?;
    Ok(parent.join(name))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn local_git_reads_exact_unfiltered_committed_bytes_without_touching_index() {
        let scratch = tempfile::tempdir().unwrap();
        let repo = scratch.path().join("repo");
        let asset_dir = repo.join("pack");
        fs::create_dir_all(&asset_dir).unwrap();
        let path = asset_dir.join("probe[1].PNG");
        let png = include_bytes!(
            "../../../../fixtures/sample-pack/assets/workbench/textures/block/lumen_lamp.png"
        );
        fs::write(&path, png).unwrap();
        let setup = |args: &[&str]| {
            let result = clean_git_command()
                .ok()
                .unwrap()
                .current_dir(&repo)
                .env("GIT_CONFIG_NOSYSTEM", "1")
                .env(
                    "GIT_CONFIG_GLOBAL",
                    if cfg!(windows) { "NUL" } else { "/dev/null" },
                )
                .args([
                    "-c",
                    "user.name=Fixture",
                    "-c",
                    "user.email=test@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                    "-c",
                    "core.hooksPath=.no-hooks",
                ])
                .args(args)
                .output()
                .unwrap();
            assert!(
                result.status.success(),
                "{}",
                String::from_utf8_lossy(&result.stderr)
            );
        };
        if git_program().is_err() {
            eprintln!("Git not installed; skipping local plumbing fixture.");
            return;
        }
        setup(&["init", "--initial-branch=fixture"]);
        setup(&["add", "--", "pack"]);
        setup(&["commit", "-m", "fixture"]);
        let before = fs::read(repo.join(".git/index")).unwrap();
        fs::write(&path, b"not a committed PNG").unwrap();
        assert_eq!(refs(&asset_dir).ok().unwrap(), vec!["refs/heads/fixture"]);
        let relative = git_path(&asset_dir, "probe[1].PNG").ok().unwrap();
        assert_eq!(relative, "pack/probe[1].PNG");
        let commit = strings(
            git(&asset_dir, &["rev-parse", "HEAD"], 1024)
                .ok()
                .flatten()
                .unwrap(),
        )
        .ok()
        .unwrap()
        .remove(0);
        assert_eq!(
            blob(&asset_dir, &commit, &relative).ok().flatten().unwrap(),
            png
        );
        assert_eq!(fs::read(&path).unwrap(), b"not a committed PNG");
        assert_eq!(fs::read(repo.join(".git/index")).unwrap(), before);
        assert!(git_path(&asset_dir, "../probe[1].png").is_err());
        assert!(outside_repo(&repo, &asset_dir.join("candidate.png")).is_err());
        assert!(outside_repo(&repo, &repo.join(".git/candidate.png")).is_err());
        assert!(outside_repo(&repo, &scratch.path().join("candidate.png")).is_ok());
    }
}
