use crate::{process, Result};
use serde::{Deserialize, Serialize};
use std::{
    collections::HashSet,
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
};

#[derive(Deserialize, Serialize)]
pub struct Change {
    path: String,
    status: String,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ChangeAction {
    Stage,
    Unstage,
    Reset,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Comparison {
    Working,
    Staged,
    History,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sides {
    left: String,
    right: Option<String>,
    editable: bool,
    can_stage_hunks: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Hunk {
    index_text: String,
    working_text: String,
    index_range: [usize; 2],
    working_range: [usize; 2],
}

#[derive(Serialize)]
pub struct Commit {
    id: String,
    author: String,
    date: String,
    summary: String,
}

#[derive(Serialize)]
pub struct Attribution {
    line: usize,
    author: String,
    time: i64,
    summary: String,
    uncommitted: bool,
}

fn command(root: &Path) -> Command {
    let mut command = process::command(Path::new("git"), root);
    command
        .env("GIT_OPTIONAL_LOCKS", "0")
        .env("LC_ALL", "C")
        .args(["--literal-pathspecs", "-c", "core.fsmonitor=false"]);
    command
}

fn repository_prefix(root: &Path) -> Result<Option<String>> {
    let output = command(root)
        .args(["rev-parse", "--show-prefix"])
        .output()
        .map_err(|error| format!("Could not run Git: {error}"))?;
    if output.status.success() {
        return String::from_utf8(output.stdout)
            .map(|prefix| Some(prefix.trim_end_matches('\n').to_owned()))
            .map_err(|_| "The Git project path is not valid UTF-8.".into());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    if output.status.code() == Some(128) && error.starts_with("fatal: not a git repository") {
        Ok(None)
    } else {
        Err(format!(
            "Could not read the Git repository: {}",
            error.trim()
        ))
    }
}

fn text(root: &Path, args: &[&str]) -> Option<String> {
    let output = command(root).args(args).output().ok()?;
    if !output.status.success() {
        return None;
    }
    String::from_utf8(output.stdout)
        .ok()
        .map(|output| output.trim_end_matches('\n').to_owned())
}

pub fn branch(root: &Path) -> Option<String> {
    text(root, &["symbolic-ref", "--quiet", "--short", "HEAD"]).or_else(|| {
        text(root, &["rev-parse", "--short", "HEAD"]).map(|head| format!("Detached HEAD · {head}"))
    })
}

pub fn changes(root: &Path) -> Result<Option<Vec<Change>>> {
    let Some(prefix) = repository_prefix(root)? else {
        return Ok(None);
    };
    let status = checked(
        root,
        &[
            "status",
            "--porcelain=v1",
            "-z",
            "--no-renames",
            "--untracked-files=all",
            "--ignore-submodules=all",
            "--",
            ".",
        ],
        false,
    )?;
    let files = status
        .split('\0')
        .filter_map(|entry| {
            let status = entry.get(..2)?;
            let path = entry.get(3..)?.strip_prefix(&prefix)?;
            Some(Change {
                path: path.into(),
                status: status.into(),
            })
        })
        .collect();
    Ok(Some(files))
}

fn valid_path(path: &str) -> Result<()> {
    if path.is_empty()
        || !Path::new(path)
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return Err("Choose a file in the project.".into());
    }
    Ok(())
}

fn change_paths(root: &Path, action: ChangeAction, selected: &[Change]) -> Result<Vec<u8>> {
    let current = changes(root)?.ok_or("This project has no local Git repository.")?;
    let available: HashSet<_> = current
        .iter()
        .map(|change| (change.path.as_str(), change.status.as_str()))
        .collect();
    let mut seen = HashSet::new();
    let mut paths = Vec::new();
    for change in selected {
        valid_path(&change.path)?;
        let status = change.status.as_bytes();
        let conflict = change.status.contains('U') || matches!(change.status.as_str(), "AA" | "DD");
        let can_apply = match (action, status) {
            (ChangeAction::Stage, [_, worktree]) => *worktree != b' ',
            (ChangeAction::Unstage, [index, _]) => !conflict && !matches!(index, b' ' | b'?'),
            (ChangeAction::Reset, [index, worktree]) => {
                !conflict && !matches!(index, b'D' | b'?') && matches!(worktree, b'M' | b'D' | b'T')
            }
            _ => false,
        };
        if !can_apply || !available.contains(&(change.path.as_str(), change.status.as_str())) {
            return Err(format!(
                "{} is no longer eligible. Refresh Git and try again.",
                change.path
            ));
        }
        for (depth, component) in Path::new(&change.path)
            .ancestors()
            .filter(|path| !path.as_os_str().is_empty())
            .enumerate()
        {
            if matches!(
                component.file_name().and_then(|name| name.to_str()),
                Some(".git" | ".openseelion")
            ) {
                return Err("Git and OpenSeeLion metadata are protected.".into());
            }
            match fs::symlink_metadata(root.join(component)) {
                Ok(metadata)
                    if (depth == 0
                        && !metadata.is_file()
                        && !metadata.file_type().is_symlink())
                        || (depth > 0 && !metadata.is_dir()) =>
                {
                    return Err(format!("{} does not refer to a project file.", change.path));
                }
                Ok(_) => {}
                Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        if seen.insert(&change.path) {
            paths.extend_from_slice(change.path.as_bytes());
            paths.push(0);
        }
    }
    if paths.is_empty() {
        return Err("Select at least one changed file.".into());
    }
    Ok(paths)
}

fn change_arguments(action: ChangeAction, has_head: bool) -> &'static [&'static str] {
    match action {
        ChangeAction::Stage => &["add", "--all"],
        ChangeAction::Unstage if has_head => &["restore", "--staged"],
        ChangeAction::Unstage => &["rm", "--cached", "--force"],
        ChangeAction::Reset => &["restore", "--worktree"],
    }
}

pub fn apply_changes(root: &Path, action: ChangeAction, selected: &[Change]) -> Result<()> {
    let paths = change_paths(root, action, selected)?;
    let has_head = if matches!(action, ChangeAction::Unstage) {
        let output = command(root)
            .args(["rev-parse", "--verify", "--quiet", "HEAD"])
            .output()
            .map_err(|error| format!("Could not run Git: {error}"))?;
        match output.status.code() {
            Some(0) => true,
            Some(1) => false,
            _ => {
                return Err(format!(
                    "Could not read Git HEAD: {}",
                    String::from_utf8_lossy(&output.stderr).trim()
                ))
            }
        }
    } else {
        false
    };
    let args = change_arguments(action, has_head);
    checked_with_input(
        command(root)
            .args(args)
            .args(["--pathspec-from-file=-", "--pathspec-file-nul"]),
        args[0],
        &paths,
    )?;
    Ok(())
}

fn checked_with_input(command: &mut Command, action: &str, input: &[u8]) -> Result<Vec<u8>> {
    let mut child = command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| format!("Could not run Git: {error}"))?;
    let mut stdin = child.stdin.take().unwrap();
    let (output, written) = std::thread::scope(|scope| {
        let writer = scope.spawn(move || stdin.write_all(input));
        let output = child.wait_with_output();
        (output, writer.join().unwrap())
    });
    let output = output.map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Git {action} failed: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    written.map_err(|error| error.to_string())?;
    Ok(output.stdout)
}

fn valid_commit(commit: &str) -> Result<()> {
    if matches!(commit.len(), 40 | 64) && commit.bytes().all(|byte| byte.is_ascii_hexdigit()) {
        Ok(())
    } else {
        Err("Choose a commit from the project history.".into())
    }
}

fn object_path(root: &Path, path: &str) -> Result<String> {
    valid_path(path)?;
    let prefix = text(root, &["rev-parse", "--show-prefix"])
        .ok_or("This project has no local Git repository.")?;
    Ok(format!("{prefix}{path}"))
}

fn decode_text(bytes: Vec<u8>) -> Result<String> {
    if bytes.len() > 2 * 1024 * 1024 || bytes.contains(&0) {
        return Err("The diff editor supports text files up to 2 MiB.".into());
    }
    String::from_utf8(bytes).map_err(|_| "The diff editor supports UTF-8 text.".into())
}

fn object(root: &Path, revision: &str, path: &str) -> Result<Option<String>> {
    let output = command(root)
        .args(["show", &format!("{revision}:{path}")])
        .output()
        .map_err(|error| error.to_string())?;
    if output.status.success() {
        decode_text(output.stdout).map(Some)
    } else {
        Ok(None)
    }
}

fn check_history_boundary(root: &Path, commit: &str) -> Result<()> {
    let is_shallow =
        text(root, &["rev-parse", "--is-shallow-repository"]).as_deref() == Some("true");
    if is_shallow && text(root, &["rev-parse", "--verify", &format!("{commit}^")]).is_none() {
        let commits = checked(root, &["cat-file", "commit", commit], false)?;
        if commits
            .lines()
            .take_while(|line| !line.is_empty())
            .any(|line| line.starts_with("parent "))
        {
            return Err("The parent commit is missing from this shallow clone. Fetch more history, then refresh.".into());
        }
    }
    Ok(())
}

pub fn sides(root: &Path, path: &str, mode: Comparison, commit: Option<&str>) -> Result<Sides> {
    let object_path = object_path(root, path)?;
    match mode {
        Comparison::Working => {
            let right = working_text(root, path)?;
            let index = object(root, "", &object_path)?;
            let can_stage_hunks =
                right.is_some() && index.is_some() && index_mode(root, path)?.is_some();
            let left = match index {
                Some(index) => index,
                None => object(root, "HEAD", &object_path)?.unwrap_or_default(),
            };
            let editable = right.is_some();
            Ok(Sides {
                left,
                right,
                editable,
                can_stage_hunks,
            })
        }
        Comparison::Staged => Ok(Sides {
            left: object(root, "HEAD", &object_path)?.unwrap_or_default(),
            right: object(root, "", &object_path)?,
            editable: false,
            can_stage_hunks: false,
        }),
        Comparison::History => {
            let commit = commit.ok_or("Choose a commit first.")?;
            valid_commit(commit)?;
            check_history_boundary(root, commit)?;
            Ok(Sides {
                left: object(root, &format!("{commit}^"), &object_path)?.unwrap_or_default(),
                right: object(root, commit, &object_path)?,
                editable: false,
                can_stage_hunks: false,
            })
        }
    }
}

fn working_text(root: &Path, path: &str) -> Result<Option<String>> {
    let file = root.join(path);
    match fs::symlink_metadata(&file) {
        Ok(metadata) if metadata.is_file() && !metadata.is_symlink() => {
            let canonical = file.canonicalize().map_err(|error| error.to_string())?;
            if !canonical.starts_with(root) {
                return Err("The file is outside the project.".into());
            }
            decode_text(fs::read(canonical).map_err(|error| error.to_string())?).map(Some)
        }
        Ok(_) => Err("The selected change is not a regular text file.".into()),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(error) => Err(error.to_string()),
    }
}

fn index_mode(root: &Path, path: &str) -> Result<Option<&'static str>> {
    let entries = checked(root, &["ls-files", "--stage", "-z", "--", path], false)?;
    let mut entries = entries.split_terminator('\0');
    let fields = entries
        .next()
        .and_then(|entry| entry.split_once('\t'))
        .map(|(fields, _)| fields);
    if entries.next().is_some() {
        return Ok(None);
    }
    let Some(fields) = fields else {
        return Ok(None);
    };
    let mut fields = fields.split_ascii_whitespace();
    let mode = fields.next();
    Ok(match (mode, fields.nth(1)) {
        (Some("100644"), Some("0")) => Some("100644"),
        (Some("100755"), Some("0")) => Some("100755"),
        _ => None,
    })
}

struct IndexLock {
    path: PathBuf,
    published: bool,
}

impl Drop for IndexLock {
    fn drop(&mut self) {
        if !self.published {
            let _ = fs::remove_file(&self.path);
        }
    }
}

fn normalized_text(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\r', "\n")
}

fn raw_index_offset(text: &str, mut offset: usize) -> usize {
    for (at, _) in text.match_indices("\r\n") {
        if at >= offset {
            break;
        }
        offset += 1;
    }
    offset
}

pub fn stage_hunk(root: &Path, path: &str, hunk: &Hunk) -> Result<()> {
    let object_path = object_path(root, path)?;
    if Path::new(path)
        .components()
        .any(|part| matches!(part.as_os_str().to_str(), Some(".git" | ".openseelion")))
    {
        return Err("Git and OpenSeeLion metadata are protected.".into());
    }
    let index_path = checked(
        root,
        &["rev-parse", "--path-format=absolute", "--git-path", "index"],
        false,
    )?;
    let index_path = Path::new(index_path.strip_suffix('\n').unwrap_or(&index_path));
    let mut lock_path = index_path.as_os_str().to_os_string();
    lock_path.push(".lock");
    let lock_path = PathBuf::from(lock_path);
    fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&lock_path)
        .map_err(|error| format!("Could not lock the Git index: {error}"))?;
    let mut lock = IndexLock {
        path: lock_path,
        published: false,
    };

    let mode =
        index_mode(root, path)?.ok_or("Choose a tracked file with a regular Git index entry.")?;
    let index = object(root, "", &object_path)?.ok_or("The file is missing from the Git index.")?;
    let working = working_text(root, path)?.ok_or("The file is missing from the working tree.")?;
    if normalized_text(&index) != hunk.index_text || normalized_text(&working) != hunk.working_text
    {
        return Err(
            "The displayed diff changed. Review the refreshed comparison and try again.".into(),
        );
    }
    let [start, end] = hunk.index_range;
    let [from, to] = hunk.working_range;
    let old = hunk
        .index_text
        .get(start..end)
        .ok_or("Invalid index change range.")?;
    let replacement = hunk
        .working_text
        .get(from..to)
        .ok_or("Invalid working tree change range.")?;
    if old == replacement {
        return Err("This change is already staged.".into());
    }
    let separator = if index.contains("\r\n") {
        "\r\n"
    } else if !index.contains('\n') && index.contains('\r') {
        "\r"
    } else {
        "\n"
    };
    let start = raw_index_offset(&index, start);
    let end = raw_index_offset(&index, end);
    let updated = format!(
        "{}{}{}",
        &index[..start],
        replacement.replace('\n', separator),
        &index[end..]
    );
    decode_text(updated.as_bytes().to_vec())?;

    let hash = checked_with_input(
        command(root).args(["hash-object", "-w", "--stdin", "--no-filters"]),
        "hash-object",
        updated.as_bytes(),
    )?;
    let hash = String::from_utf8(hash).map_err(|error| error.to_string())?;
    // Git edits the copy via its own lock while index.lock keeps the reviewed index stable.
    fs::copy(index_path, &lock.path).map_err(|error| error.to_string())?;
    let output = command(root)
        .env("GIT_INDEX_FILE", &lock.path)
        .args([
            "update-index",
            "--cacheinfo",
            &format!("{mode},{},{object_path}", hash.trim()),
        ])
        .output()
        .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(format!(
            "Could not stage the change: {}",
            String::from_utf8_lossy(&output.stderr).trim()
        ));
    }
    fs::rename(&lock.path, index_path).map_err(|error| error.to_string())?;
    lock.published = true;
    Ok(())
}

pub fn history(root: &Path) -> Result<Option<Vec<Commit>>> {
    if repository_prefix(root)?.is_none() {
        return Ok(None);
    }
    if text(root, &["rev-parse", "--verify", "HEAD"]).is_none() {
        return Ok(Some(Vec::new()));
    }
    let log = checked(
        root,
        &[
            "log",
            "-n",
            "100",
            "--format=%H%x00%an%x00%aI%x00%s",
            "--",
            ".",
        ],
        false,
    )?;
    Ok(Some(
        log.lines()
            .filter_map(|line| {
                let mut fields = line.splitn(4, '\0');
                Some(Commit {
                    id: fields.next()?.into(),
                    author: fields.next()?.into(),
                    date: fields.next()?.into(),
                    summary: fields.next()?.into(),
                })
            })
            .collect(),
    ))
}

pub fn commit_files(root: &Path, commit: &str) -> Result<Vec<String>> {
    valid_commit(commit)?;
    check_history_boundary(root, commit)?;
    let prefix = text(root, &["rev-parse", "--show-prefix"])
        .ok_or("This project has no local Git repository.")?;
    let files = checked(
        root,
        &[
            "diff-tree",
            "--first-parent",
            "-m",
            "--root",
            "--no-commit-id",
            "-r",
            "--name-only",
            "-z",
            commit,
            "--",
            ".",
        ],
        false,
    )?;
    Ok(files
        .split('\0')
        .filter_map(|path| path.strip_prefix(&prefix))
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .collect())
}

pub fn blame(root: &Path, path: &str, contents: String) -> Result<Vec<Attribution>> {
    valid_path(path)?;
    if contents.len() > 160_000 || text(root, &["rev-parse", "--show-prefix"]).is_none() {
        return Ok(Vec::new());
    }
    let object_path = object_path(root, path)?;
    let exists = command(root)
        .args(["cat-file", "-e", &format!("HEAD:{object_path}")])
        .output()
        .map_err(|error| error.to_string())?
        .status
        .success();
    if !exists {
        return Ok(contents
            .lines()
            .enumerate()
            .map(|(line, _)| Attribution {
                line,
                author: String::new(),
                time: 0,
                summary: String::new(),
                uncommitted: true,
            })
            .collect());
    }
    let mut child = command(root)
        .args(["blame", "--line-porcelain", "--contents", "-", "--", path])
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|error| error.to_string())?;
    let mut stdin = child.stdin.take().unwrap();
    let output = std::thread::scope(|scope| {
        scope.spawn(move || {
            let _ = stdin.write_all(contents.as_bytes());
        });
        child.wait_with_output()
    })
    .map_err(|error| error.to_string())?;
    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_owned());
    }
    let output = String::from_utf8_lossy(&output.stdout);
    let mut entries = Vec::new();
    let mut row: Option<Attribution> = None;
    for line in output.lines() {
        if let Some(active) = &mut row {
            if line.starts_with('\t') {
                entries.push(row.take().unwrap());
            } else if let Some(value) = line.strip_prefix("author ") {
                active.author = value.to_owned();
            } else if let Some(value) = line.strip_prefix("author-time ") {
                active.time = value.parse().unwrap_or_default();
            } else if let Some(value) = line.strip_prefix("summary ") {
                active.summary = value.to_owned();
            }
        } else {
            let mut parts = line.split_whitespace();
            let id = parts.next().unwrap_or_default();
            if let Some(number) = parts.nth(1).and_then(|value| value.parse::<usize>().ok()) {
                row = Some(Attribution {
                    line: number.saturating_sub(1),
                    author: String::new(),
                    time: 0,
                    summary: String::new(),
                    uncommitted: id.bytes().all(|b| b == b'0'),
                });
            }
        }
    }
    Ok(entries)
}

#[cfg(test)]
pub fn diff(root: &Path, path: &str) -> Result<String> {
    valid_path(path)?;
    let has_head = text(root, &["rev-parse", "--verify", "HEAD"]).is_some();
    let worktree_diff = |base| {
        let mut args = vec![
            "diff",
            "--no-ext-diff",
            "--no-textconv",
            "--no-color",
            "--no-renames",
        ];
        args.extend(base);
        args.extend(["--", path]);
        checked(root, &args, false)
    };
    let mut patch = if has_head {
        worktree_diff(Some("HEAD"))?
    } else {
        worktree_diff(Some("--cached"))? + &worktree_diff(None)?
    };
    if patch.is_empty()
        && text(
            root,
            &["ls-files", "--others", "--exclude-standard", "--", path],
        )
        .is_some_and(|files| !files.is_empty())
    {
        let file = root.join(path);
        if !file
            .canonicalize()
            .is_ok_and(|file| file.starts_with(root) && file.is_file())
        {
            return Err("This new file cannot be shown as a project diff.".into());
        }
        patch = checked(
            root,
            &[
                "diff",
                "--no-index",
                "--no-ext-diff",
                "--no-textconv",
                "--no-color",
                "--",
                "/dev/null",
                path,
            ],
            true,
        )?;
    }
    const PREVIEW_BYTES: usize = 256 * 1024;
    if patch.len() > PREVIEW_BYTES {
        let end = patch.floor_char_boundary(PREVIEW_BYTES);
        patch.truncate(end);
        patch.push_str("\n… Diff preview truncated.");
    }
    Ok(patch)
}

fn checked(root: &Path, args: &[&str], allow_difference: bool) -> Result<String> {
    let output = command(root)
        .args(args)
        .output()
        .map_err(|error| format!("Could not run Git: {error}"))?;
    if output.status.success() || (allow_difference && output.status.code() == Some(1)) {
        return Ok(String::from_utf8_lossy(&output.stdout).into_owned());
    }
    let error = String::from_utf8_lossy(&output.stderr);
    Err(format!("Git {} failed: {}", args[0], error.trim()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{
        fs,
        time::{SystemTime, UNIX_EPOCH},
    };

    #[test]
    fn stage_hunk_keeps_other_changes_and_rejects_stale_or_locked_index() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let repo = std::env::temp_dir().join(format!("openseelion-hunk-{nonce}"));
        fs::create_dir(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        checked(&repo, &["init", "--quiet"], false).unwrap();
        checked(&repo, &["config", "core.autocrlf", "false"], false).unwrap();
        let project = repo.join("project with spaces");
        fs::create_dir(&project).unwrap();
        let file = "source, file.cpp";
        let index = "起点\r\nold first\r\nkeep\r\nold last";
        let working = "起点\nnew first\nkeep\nnew last\n";
        fs::write(project.join(file), index).unwrap();
        fs::write(repo.join("unrelated.cpp"), "unrelated\n").unwrap();
        checked(&repo, &["add", "--", "."], false).unwrap();
        checked(&project, &["update-index", "--chmod=+x", "--", file], false).unwrap();
        fs::write(project.join(file), working).unwrap();
        let reviewed = sides(&project, file, Comparison::Working, None).unwrap();
        assert!(reviewed.can_stage_hunks);
        let hunk = Hunk {
            index_text: normalized_text(index),
            working_text: working.into(),
            index_range: ["起点\n".len(), "起点\nold first".len()],
            working_range: ["起点\n".len(), "起点\nnew first".len()],
        };
        let lock_path = repo.join(".git/index.lock");
        fs::write(&lock_path, "external lock").unwrap();
        let external = IndexLock {
            path: lock_path.clone(),
            published: false,
        };
        assert!(stage_hunk(&project, file, &hunk)
            .unwrap_err()
            .contains("lock the Git index"));
        assert_eq!(fs::read_to_string(&lock_path).unwrap(), "external lock");
        drop(external);

        let backend = crate::workspace::Backend::default();
        let root = project.to_str().unwrap();
        backend.open(root).unwrap();
        let workspace = backend.project(root).unwrap();
        workspace.stage_git_hunk(file, &hunk).unwrap();
        let object_path = object_path(&project, file).unwrap();
        let staged = "起点\r\nnew first\r\nkeep\r\nold last";
        assert_eq!(
            object(&project, "", &object_path).unwrap().as_deref(),
            Some(staged)
        );
        assert_eq!(index_mode(&project, file).unwrap(), Some("100755"));
        assert_eq!(
            object(&repo, "", "unrelated.cpp").unwrap().as_deref(),
            Some("unrelated\n")
        );
        assert_eq!(fs::read_to_string(project.join(file)).unwrap(), working);
        assert!(workspace
            .stage_git_hunk(file, &hunk)
            .unwrap_err()
            .contains("displayed diff changed"));
        assert!(!lock_path.exists());

        let mut final_hunk = Hunk {
            index_text: normalized_text(staged),
            working_text: working.into(),
            index_range: [
                "起点\nnew first\nkeep\n".len(),
                normalized_text(staged).len(),
            ],
            working_range: ["起点\nnew first\nkeep\n".len(), working.len()],
        };
        fs::write(project.join(file), format!("{working}external edit\n")).unwrap();
        assert!(workspace
            .stage_git_hunk(file, &final_hunk)
            .unwrap_err()
            .contains("displayed diff changed"));
        fs::write(project.join(file), working).unwrap();
        final_hunk.index_range[0] = 1; // Inside the first UTF-8 code point.
        assert!(workspace
            .stage_git_hunk(file, &final_hunk)
            .unwrap_err()
            .contains("Invalid index change range"));
        final_hunk.index_range[0] = "起点\nnew first\nkeep\n".len();
        workspace.stage_git_hunk(file, &final_hunk).unwrap();
        assert_eq!(
            object(&project, "", &object_path).unwrap().as_deref(),
            Some("起点\r\nnew first\r\nkeep\r\nnew last\r\n")
        );
    }

    #[test]
    fn branch_and_diffs_are_scoped_to_the_open_project() {
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let repo = std::env::temp_dir().join(format!("openseelion-git-{nonce}"));
        fs::create_dir(&repo).unwrap();
        let repo = repo.canonicalize().unwrap();
        assert_eq!(branch(&repo), None);
        assert!(changes(&repo).unwrap().is_none());
        assert!(history(&repo).unwrap().is_none());
        assert!(changes(&repo.join("missing")).is_err());
        checked(&repo, &["init", "--initial-branch=fixture"], false).unwrap();
        assert_eq!(branch(&repo).as_deref(), Some("fixture"));
        assert!(history(&repo).unwrap().unwrap().is_empty());

        let project = repo.join("nested project");
        fs::create_dir(&project).unwrap();
        fs::write(project.join("main file.cpp"), "original\n").unwrap();
        let untracked = changes(&project).unwrap().unwrap();
        assert_eq!(untracked[0].path, "main file.cpp");
        assert_eq!(untracked[0].status, "??");
        checked(&project, &["add", "--", "main file.cpp"], false).unwrap();
        assert!(diff(&project, "main file.cpp")
            .unwrap()
            .contains("+original"));
        let initial = command(&repo)
            .args([
                "-c",
                "user.name=OpenSeeLion fixture",
                "-c",
                "user.email=fixture@example.invalid",
                "-c",
                "commit.gpgsign=false",
                "-c",
                "core.hooksPath=/dev/null",
                "commit",
                "-m",
                "fixture baseline",
            ])
            .output()
            .unwrap();
        assert!(
            initial.status.success(),
            "{}",
            String::from_utf8_lossy(&initial.stderr)
        );

        assert!(changes(&project).unwrap().unwrap().is_empty());
        let backend = crate::workspace::Backend::default();
        let root = project.to_str().unwrap();
        backend.open(root).unwrap();
        let workspace = backend.project(root).unwrap();
        let file = workspace.read("main file.cpp").unwrap();
        workspace
            .save("main file.cpp", "updated\n", &file.revision)
            .unwrap();
        fs::write(repo.join("unrelated.cpp"), "outside\n").unwrap();
        fs::write(project.join("a[1].cpp"), "new file\n").unwrap();
        let changes = changes(&project).unwrap().unwrap();
        assert_eq!(
            changes
                .iter()
                .map(|file| (file.path.as_str(), file.status.as_str()))
                .collect::<Vec<_>>(),
            [("main file.cpp", " M"), ("a[1].cpp", "??")]
        );
        assert_eq!(
            change_paths(&project, ChangeAction::Reset, &changes[..1]).unwrap(),
            b"main file.cpp\0"
        );
        assert!(change_paths(&project, ChangeAction::Reset, &changes[1..]).is_err());
        assert_eq!(
            change_paths(&project, ChangeAction::Stage, &changes).unwrap(),
            b"main file.cpp\0a[1].cpp\0"
        );
        assert!(change_paths(&project, ChangeAction::Unstage, &changes[..1]).is_err());
        assert_eq!(
            change_arguments(ChangeAction::Reset, true),
            ["restore", "--worktree"]
        );
        assert_eq!(
            change_arguments(ChangeAction::Unstage, true),
            ["restore", "--staged"]
        );
        assert_eq!(
            change_arguments(ChangeAction::Unstage, false),
            ["rm", "--cached", "--force"]
        );
        let tracked = diff(&project, "main file.cpp").unwrap();
        assert!(tracked.contains("-original") && tracked.contains("+updated"));
        assert!(diff(&project, "a[1].cpp").unwrap().contains("+new file"));
        assert!(diff(&project, "../unrelated.cpp").is_err());
        let tracked = sides(&project, "main file.cpp", Comparison::Working, None).unwrap();
        assert_eq!(tracked.left, "original\n");
        assert_eq!(tracked.right.as_deref(), Some("updated\n"));
        assert!(tracked.editable);
        let commits = history(&project).unwrap().unwrap();
        assert_eq!(
            commit_files(&project, &commits[0].id).unwrap(),
            ["main file.cpp"]
        );
        let author = blame(&project, "main file.cpp", "original\nunsaved\n".into()).unwrap();
        assert_eq!(author[0].author, "OpenSeeLion fixture");
        assert!(author[1].uncommitted);
        apply_changes(&project, ChangeAction::Stage, &changes[1..]).unwrap();
        let after_staging = super::changes(&project).unwrap().unwrap();
        assert!(after_staging
            .iter()
            .any(|file| file.path == "a[1].cpp" && file.status == "A "));
        assert!(after_staging
            .iter()
            .any(|file| file.path == "main file.cpp" && file.status == " M"));
    }
}
