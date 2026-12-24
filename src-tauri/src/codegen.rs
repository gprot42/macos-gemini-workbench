use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::fs;
use tokio::io::{AsyncRead, AsyncReadExt};
use tokio::process::Command;

/// Longest a single agent command may run before it is killed.
const COMMAND_TIMEOUT_SECS: u64 = 300;
/// Most output kept per stream from one command.
const MAX_COMMAND_OUTPUT: usize = 50_000;
/// Largest file read_file hands to the model.
const MAX_READ_FILE_BYTES: u64 = 1_000_000;
/// Tools available in plan mode: no shell, no in-place edits.
pub const PLAN_MODE_TOOLS: [&str; 3] = ["read_file", "write_file", "list_directory"];

/// The first `max_bytes` of `s`, shortened to end on a character boundary.
/// Slicing a `&str` at a raw byte offset panics inside a multi-byte character.
pub fn truncate_str(s: &str, max_bytes: usize) -> &str {
    if s.len() <= max_bytes {
        return s;
    }
    let mut end = max_bytes;
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s[..end]
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CommandResult {
    pub exit_code: i32,
    pub stdout: String,
    pub stderr: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DirEntry {
    pub name: String,
    #[serde(rename = "type")]
    pub entry_type: String,
    pub children: Option<Vec<DirEntry>>,
}

pub fn agent_tools_schema() -> Vec<Value> {
    vec![
        json!({
            "name": "read_file",
            "description": "Read the contents of a file at the given path.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Absolute or relative file path to read" }
                },
                "required": ["path"]
            }
        }),
        json!({
            "name": "write_file",
            "description": "Create or overwrite a file with the given content. Creates parent directories if needed.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to write to" },
                    "content": { "type": "string", "description": "Full file content to write" }
                },
                "required": ["path", "content"]
            }
        }),
        json!({
            "name": "edit_file",
            "description": "Replace a specific section of an existing file. Provide the exact text to find and the replacement text.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "File path to edit" },
                    "old_text": { "type": "string", "description": "Exact text to find in the file" },
                    "new_text": { "type": "string", "description": "Replacement text" }
                },
                "required": ["path", "old_text", "new_text"]
            }
        }),
        json!({
            "name": "run_command",
            "description": "Execute a shell command in the working directory. Returns stdout, stderr, and exit code.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "command": { "type": "string", "description": "Shell command to execute" }
                },
                "required": ["command"]
            }
        }),
        json!({
            "name": "list_directory",
            "description": "List the file tree of a directory recursively up to a given depth.",
            "input_schema": {
                "type": "object",
                "properties": {
                    "path": { "type": "string", "description": "Directory path to list" },
                    "max_depth": { "type": "integer", "description": "Maximum recursion depth (default 3)" }
                },
                "required": ["path"]
            }
        }),
    ]
}

/// Resolves a tool path and refuses anything outside the working directory,
/// including `..` escapes, absolute paths elsewhere, and symlinks leading out.
fn resolve_path(base_dir: &str, path: &str) -> Result<PathBuf, String> {
    let base = std::fs::canonicalize(base_dir)
        .map_err(|e| format!("Working directory {} is not accessible: {}", base_dir, e))?;
    let p = Path::new(path);
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        let joined = base.join(p);
        // Models sometimes repeat the working directory's own name as a prefix; strip it.
        match base.file_name().and_then(|n| n.to_str()) {
            Some(base_name) if !joined.exists() => match p.strip_prefix(base_name) {
                Ok(stripped) => base.join(stripped),
                Err(_) => joined,
            },
            _ => joined,
        }
    };

    let mut normalized = PathBuf::new();
    for component in joined.components() {
        match component {
            Component::ParentDir => {
                normalized.pop();
            }
            Component::CurDir => {}
            other => normalized.push(other.as_os_str()),
        }
    }

    // Resolve symlinks in the part that exists; the rest is yet to be created.
    let mut existing = normalized.clone();
    let mut pending = Vec::new();
    while !existing.exists() {
        match existing.file_name() {
            Some(name) => {
                pending.push(name.to_os_string());
                existing.pop();
            }
            None => break,
        }
    }
    let mut resolved = std::fs::canonicalize(&existing).unwrap_or(existing);
    for name in pending.into_iter().rev() {
        resolved.push(name);
    }

    if !resolved.starts_with(&base) {
        return Err(format!(
            "Path {} is outside the working directory {}. Only files inside the working directory can be accessed.",
            path,
            base.display()
        ));
    }
    Ok(resolved)
}

pub async fn exec_read_file(base_dir: &str, path: &str) -> Result<String, String> {
    let full = resolve_path(base_dir, path)?;
    let size = fs::metadata(&full)
        .await
        .map_err(|e| format!("Failed to read {}: {}", full.display(), e))?
        .len();
    if size > MAX_READ_FILE_BYTES {
        return Err(format!(
            "{} is too large to read whole ({} bytes, limit {}). Read part of it with run_command, e.g. head, tail or sed -n.",
            full.display(),
            size,
            MAX_READ_FILE_BYTES
        ));
    }
    fs::read_to_string(&full)
        .await
        .map_err(|e| format!("Failed to read {}: {}", full.display(), e))
}

pub async fn exec_write_file(base_dir: &str, path: &str, content: &str) -> Result<String, String> {
    let full = resolve_path(base_dir, path)?;

    // Safety: if the file already exists, create a backup
    if full.exists() {
        let backup = full.with_extension(
            format!("{}.bak", full.extension().and_then(|e| e.to_str()).unwrap_or(""))
        );
        if let Err(e) = fs::copy(&full, &backup).await {
            eprintln!("[CodingAgent] Warning: could not backup {}: {}", full.display(), e);
        } else {
            eprintln!("[CodingAgent] Backed up {} -> {}", full.display(), backup.display());
        }
    }
    if let Some(parent) = full.parent() {
        fs::create_dir_all(parent)
            .await
            .map_err(|e| format!("Failed to create directories: {}", e))?;
    }
    fs::write(&full, content)
        .await
        .map_err(|e| format!("Failed to write {}: {}", full.display(), e))?;
    Ok(format!("Wrote {} bytes to {}", content.len(), full.display()))
}

pub async fn exec_edit_file(
    base_dir: &str,
    path: &str,
    old_text: &str,
    new_text: &str,
) -> Result<String, String> {
    let full = resolve_path(base_dir, path)?;
    let existing = fs::read_to_string(&full)
        .await
        .map_err(|e| format!("Failed to read {}: {}", full.display(), e))?;

    let count = existing.matches(old_text).count();
    if count == 0 {
        return Err(format!(
            "Text not found in {}. No changes made.",
            full.display()
        ));
    }

    let updated = existing.replacen(old_text, new_text, 1);
    fs::write(&full, &updated)
        .await
        .map_err(|e| format!("Failed to write {}: {}", full.display(), e))?;

    Ok(format!(
        "Edited {} — replaced 1 occurrence ({} total found)",
        full.display(),
        count
    ))
}

/// Splits a shell command line into the simple commands it would run: on `;`, `&`,
/// `|`, newlines, subshell parentheses and command substitutions, ignoring separators
/// inside quotes (substitutions still run inside double quotes, so those split too).
fn split_shell_commands(command: &str) -> Vec<String> {
    let mut segments = Vec::new();
    let mut current = String::new();
    let mut in_single = false;
    let mut in_double = false;
    let mut chars = command.chars().peekable();
    while let Some(c) = chars.next() {
        if in_single {
            if c == '\'' {
                in_single = false;
            }
            current.push(c);
            continue;
        }
        match c {
            '\\' => {
                current.push(c);
                if let Some(next) = chars.next() {
                    current.push(next);
                }
            }
            '\'' if !in_double => {
                in_single = true;
                current.push(c);
            }
            '"' => {
                in_double = !in_double;
                current.push(c);
            }
            '`' => segments.push(std::mem::take(&mut current)),
            '$' if chars.peek() == Some(&'(') => {
                chars.next();
                segments.push(std::mem::take(&mut current));
            }
            ';' | '&' | '|' | '\n' | '(' | ')' | '{' | '}' if !in_double => {
                segments.push(std::mem::take(&mut current));
            }
            _ => current.push(c),
        }
    }
    segments.push(current);
    segments
}

/// Why a simple command is refused, if it deletes local files.
fn deletion_block_reason(segment: &str) -> Option<&'static str> {
    const WRAPPERS: [&str; 11] = ["sudo", "command", "exec", "time", "nohup", "env", "xargs", "builtin", "then", "do", "else"];
    const GENERIC: &str = "file deletion commands are not allowed";

    let words: Vec<String> = segment
        .split_whitespace()
        .map(|w| w.trim_matches(|c| c == '"' || c == '\'').to_lowercase())
        .collect();
    // Skip wrappers, their flags, and VAR=value prefixes to find the real command word.
    let start = words.iter().position(|w| {
        let name = w.rsplit('/').next().unwrap_or(w);
        !(WRAPPERS.contains(&name) || w.starts_with('-') || (w.contains('=') && !w.starts_with('=')))
    })?;
    let name = words[start].rsplit('/').next().unwrap_or("");
    let args = &words[start + 1..];

    match name {
        "rm" | "rmdir" | "shred" | "unlink" | "truncate" => Some(GENERIC),
        _ if name.starts_with("mkfs") => Some(GENERIC),
        ":" if args.first().is_some_and(|a| a.starts_with('>')) => Some(GENERIC),
        _ if name.starts_with(":>") => Some(GENERIC),
        "find" => {
            let deletes = args.iter().enumerate().any(|(i, a)| {
                a == "-delete"
                    || ((a == "-exec" || a == "-execdir" || a == "-ok")
                        && args.get(i + 1).is_some_and(|next| {
                            matches!(next.rsplit('/').next(), Some("rm" | "rmdir" | "shred" | "unlink"))
                        }))
            });
            deletes.then_some(GENERIC)
        }
        "git" => match args.iter().find(|a| !a.starts_with('-')).map(String::as_str) {
            Some("clean") => {
                let forced = args.iter().any(|a| {
                    a == "--force" || (a.starts_with('-') && !a.starts_with("--") && a.contains('f'))
                });
                forced.then_some(GENERIC)
            }
            Some("rm") if !args.iter().any(|a| a == "--cached") => Some(
                "'git rm' deletes local files. Use 'git rm --cached' to remove from repo only",
            ),
            _ => None,
        },
        _ => None,
    }
}

/// Reads a pipe to its end, keeping at most `cap` bytes so runaway output cannot
/// exhaust memory. The buffer is shared so partial output survives a kill.
async fn read_capped<R: AsyncRead + Unpin>(mut reader: R, sink: Arc<Mutex<(Vec<u8>, bool)>>, cap: usize) {
    let mut chunk = [0u8; 8192];
    loop {
        match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                let mut guard = sink.lock().unwrap_or_else(|e| e.into_inner());
                let room = cap.saturating_sub(guard.0.len());
                guard.0.extend_from_slice(&chunk[..n.min(room)]);
                if n > room {
                    guard.1 = true;
                }
            }
        }
    }
}

fn captured_output(sink: &Arc<Mutex<(Vec<u8>, bool)>>) -> String {
    let guard = sink.lock().unwrap_or_else(|e| e.into_inner());
    let mut text = String::from_utf8_lossy(&guard.0).to_string();
    if guard.1 {
        text.push_str("...[truncated]");
    }
    text
}

pub async fn exec_run_command(base_dir: &str, command: &str, cancel: &AtomicBool) -> Result<CommandResult, String> {
    // Guard against the agent deleting LOCAL files. This catches the obvious forms
    // only; it is not a sandbox (an interpreter or `mv` can still remove files).
    // Allowed: git rm --cached, gh repo delete, git push --force (none touch local files).
    for segment in split_shell_commands(command) {
        if let Some(reason) = deletion_block_reason(&segment) {
            return Err(format!("Blocked: {}. Command: {}", reason, command));
        }
    }

    let mut cmd = Command::new("bash");
    cmd.arg("-c")
        .arg(command)
        .current_dir(base_dir)
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true);
    // Own process group, so a timeout or Stop can also kill what the command started.
    #[cfg(unix)]
    cmd.process_group(0);

    let mut child = cmd.spawn().map_err(|e| format!("Failed to execute command: {}", e))?;
    let pid = child.id();

    let stdout_sink = Arc::new(Mutex::new((Vec::new(), false)));
    let stderr_sink = Arc::new(Mutex::new((Vec::new(), false)));
    let mut readers = Vec::new();
    if let Some(stdout) = child.stdout.take() {
        readers.push(tokio::spawn(read_capped(stdout, stdout_sink.clone(), MAX_COMMAND_OUTPUT)));
    }
    if let Some(stderr) = child.stderr.take() {
        readers.push(tokio::spawn(read_capped(stderr, stderr_sink.clone(), MAX_COMMAND_OUTPUT)));
    }

    enum Ended {
        Exited(Option<i32>),
        TimedOut,
        Cancelled,
    }
    let ended = tokio::select! {
        status = child.wait() => Ended::Exited(status.ok().and_then(|s| s.code())),
        _ = tokio::time::sleep(Duration::from_secs(COMMAND_TIMEOUT_SECS)) => Ended::TimedOut,
        _ = async {
            while !cancel.load(Ordering::SeqCst) {
                tokio::time::sleep(Duration::from_millis(200)).await;
            }
        } => Ended::Cancelled,
    };

    if !matches!(ended, Ended::Exited(_)) {
        #[cfg(unix)]
        if let Some(pid) = pid {
            let _ = std::process::Command::new("kill")
                .args(["-KILL", "--", &format!("-{}", pid)])
                .status();
        }
        let _ = child.kill().await;
    }

    // A backgrounded process can keep the pipes open after the shell exits; don't wait on it.
    for reader in readers {
        let abort = reader.abort_handle();
        if tokio::time::timeout(Duration::from_secs(2), reader).await.is_err() {
            abort.abort();
        }
    }

    let stdout = captured_output(&stdout_sink);
    let mut stderr = captured_output(&stderr_sink);
    match ended {
        Ended::Exited(code) => Ok(CommandResult {
            exit_code: code.unwrap_or(-1),
            stdout,
            stderr,
        }),
        Ended::TimedOut => {
            stderr.push_str(&format!(
                "\n[Command killed after {} seconds. Do not start long-running processes such as dev servers or watchers.]",
                COMMAND_TIMEOUT_SECS
            ));
            Ok(CommandResult { exit_code: -1, stdout, stderr })
        }
        Ended::Cancelled => Err("Command stopped by user".to_string()),
    }
}

pub async fn exec_list_directory(base_dir: &str, path: &str, max_depth: u32) -> Result<String, String> {
    let full = resolve_path(base_dir, path)?;
    let tree = build_tree(&full, max_depth, 0).await?;
    Ok(format_tree(&tree, "", true))
}

async fn build_tree(path: &Path, max_depth: u32, current_depth: u32) -> Result<DirEntry, String> {
    let name = path
        .file_name()
        .map(|n| n.to_string_lossy().to_string())
        .unwrap_or_else(|| path.to_string_lossy().to_string());

    let metadata = fs::metadata(path)
        .await
        .map_err(|e| format!("Cannot read {}: {}", path.display(), e))?;

    if !metadata.is_dir() {
        return Ok(DirEntry {
            name,
            entry_type: "file".to_string(),
            children: None,
        });
    }

    if current_depth >= max_depth {
        return Ok(DirEntry {
            name: format!("{}/", name),
            entry_type: "directory".to_string(),
            children: None,
        });
    }

    let skip_dirs = [
        "node_modules", ".git", "target", "dist", "build", ".next",
        "__pycache__", ".venv", "venv", ".verdent",
    ];

    let mut entries = Vec::new();
    let mut read_dir = fs::read_dir(path)
        .await
        .map_err(|e| format!("Cannot list {}: {}", path.display(), e))?;

    while let Some(entry) = read_dir
        .next_entry()
        .await
        .map_err(|e| format!("Read dir error: {}", e))?
    {
        let entry_name = entry.file_name().to_string_lossy().to_string();
        if entry_name.starts_with('.') && entry_name != ".env" && entry_name != ".gitignore" {
            continue;
        }
        if skip_dirs.contains(&entry_name.as_str()) {
            continue;
        }
        if let Ok(child) = Box::pin(build_tree(&entry.path(), max_depth, current_depth + 1)).await {
            entries.push(child);
        }
    }

    entries.sort_by(|a, b| {
        let a_is_dir = a.entry_type == "directory";
        let b_is_dir = b.entry_type == "directory";
        b_is_dir.cmp(&a_is_dir).then(a.name.cmp(&b.name))
    });

    Ok(DirEntry {
        name: format!("{}/", name),
        entry_type: "directory".to_string(),
        children: Some(entries),
    })
}

fn format_tree(entry: &DirEntry, prefix: &str, is_last: bool) -> String {
    let mut result = String::new();
    let connector = if prefix.is_empty() { "" } else if is_last { "└── " } else { "├── " };
    result.push_str(&format!("{}{}{}\n", prefix, connector, entry.name));

    if let Some(children) = &entry.children {
        let new_prefix = if prefix.is_empty() {
            String::new()
        } else if is_last {
            format!("{}    ", prefix)
        } else {
            format!("{}│   ", prefix)
        };
        for (i, child) in children.iter().enumerate() {
            result.push_str(&format_tree(child, &new_prefix, i == children.len() - 1));
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;

    fn blocked(command: &str) -> bool {
        split_shell_commands(command)
            .iter()
            .any(|segment| deletion_block_reason(segment).is_some())
    }

    #[test]
    fn truncate_str_stops_on_a_char_boundary() {
        assert_eq!(truncate_str("héllo", 2), "h");
        assert_eq!(truncate_str("日本語", 4), "日");
        assert_eq!(truncate_str("abc", 10), "abc");
        assert_eq!(truncate_str("✓✓", 0), "");
    }

    #[test]
    fn blocks_deletion_in_any_position() {
        for command in [
            "rm file.txt",
            "cd src && rm main.rs",
            "/bin/rm x",
            "echo hi\nrm foo",
            "sudo rm -rf build",
            "ls | xargs rm",
            "find . -name '*.ts' -delete",
            "find . -exec rm {} +",
            "git clean -fdx",
            "git rm old.rs",
            "echo \"$(rm x)\"",
            ":> notes.txt",
            "FOO=1 rmdir out",
            "for f in *.log; do rm $f; done",
        ] {
            assert!(blocked(command), "should block: {}", command);
        }
    }

    #[test]
    fn allows_harmless_commands() {
        for command in [
            "npm test > /dev/null 2>&1",
            "npm unlink foo",
            "terraform apply -f plan.out",
            "git commit -m \"fix; rm old stuff\"",
            "git rm --cached -r .",
            "git clean -n",
            "echo 'rm -rf /'",
            "cargo build && ls -la",
            "grep -rn 'rm ' src",
            "find . -name '*.rs'",
        ] {
            assert!(!blocked(command), "should allow: {}", command);
        }
    }

    #[test]
    fn resolve_path_stays_inside_the_working_directory() {
        let base = std::env::temp_dir().join(format!("gw-resolve-test-{}", std::process::id()));
        std::fs::create_dir_all(base.join("src")).unwrap();
        let base_str = base.to_str().unwrap();
        let real = std::fs::canonicalize(&base).unwrap();

        assert_eq!(resolve_path(base_str, "src/new.rs").unwrap(), real.join("src/new.rs"));
        assert_eq!(resolve_path(base_str, ".").unwrap(), real);
        assert_eq!(resolve_path(base_str, "src/../a.txt").unwrap(), real.join("a.txt"));
        assert!(resolve_path(base_str, real.join("src").to_str().unwrap()).is_ok());
        assert!(resolve_path(base_str, "../outside.txt").is_err());
        assert!(resolve_path(base_str, "src/../../outside.txt").is_err());
        assert!(resolve_path(base_str, "/etc/passwd").is_err());

        #[cfg(unix)]
        {
            std::os::unix::fs::symlink("/etc", base.join("link")).unwrap();
            assert!(resolve_path(base_str, "link/passwd").is_err());
        }
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[tokio::test]
    async fn run_command_returns_output_and_can_be_stopped() {
        let dir = std::env::temp_dir();
        let dir = dir.to_str().unwrap();
        let never = AtomicBool::new(false);
        let ok = exec_run_command(dir, "echo héllo; echo err >&2; exit 3", &never).await.unwrap();
        assert_eq!((ok.exit_code, ok.stdout.trim(), ok.stderr.trim()), (3, "héllo", "err"));

        // A backgrounded process holding the pipe must not hang the call.
        let started = std::time::Instant::now();
        let bg = exec_run_command(dir, "sleep 30 & echo started", &never).await.unwrap();
        assert_eq!(bg.stdout.trim(), "started");
        assert!(started.elapsed() < Duration::from_secs(10));

        let flag = Arc::new(AtomicBool::new(false));
        let setter = flag.clone();
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(300)).await;
            setter.store(true, Ordering::SeqCst);
        });
        let started = std::time::Instant::now();
        let stopped = exec_run_command(dir, "sleep 30", &flag).await;
        assert!(stopped.is_err());
        assert!(started.elapsed() < Duration::from_secs(10));

        let capped = exec_run_command(dir, "head -c 200000 /dev/zero | tr '\\0' 'a'", &never).await.unwrap();
        assert!(capped.stdout.ends_with("...[truncated]"));
        assert!(capped.stdout.len() < MAX_COMMAND_OUTPUT + 100);
    }
}
