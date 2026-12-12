//! The ritual's one gate, a person's approval of a design, read from Chronis.
//!
//! The approval itself is two `cn` writes made on the owner's instruction: a
//! `ritual-approved: <design> sha256:<digest> by <name>` line on the epic and
//! `cn approve <epic>`. This crate only reads them, with the same verdicts as
//! `cos ritual check`, and prints the digest the approve step records.

use std::fmt::Write as _;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::thread;
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};

/// `cn` honours `CN_TIMEOUT` itself (default 30 s); this bound outlives it so
/// cn's own message wins when both fire.
const CN_CALL: Duration = Duration::from_secs(35);
const GIT_CALL: Duration = Duration::from_secs(10);

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Verdict {
    Approved {
        design: String,
    },
    Unapproved,
    Changed {
        design: String,
    },
    MissingDesign {
        design: Option<String>,
    },
    /// The flow's branch has commits locally and on origin that the other
    /// lacks, so neither side is the flow's current state.
    Diverged {
        design: String,
        branch: String,
        local: String,
        remote: String,
    },
}

impl Verdict {
    pub fn ok(&self) -> bool {
        matches!(self, Verdict::Approved { .. })
    }

    pub fn describe(&self) -> String {
        match self {
            Verdict::Approved { design } => {
                format!("approved: {design} is unchanged since approval")
            }
            Verdict::Unapproved => "unapproved".into(),
            Verdict::Changed { design } => format!("changed since approval: {design}"),
            Verdict::MissingDesign { design: Some(d) } => format!("missing design: {d}"),
            Verdict::MissingDesign { design: None } => {
                "missing design: no ritual-approved line names one".into()
            }
            Verdict::Diverged {
                design,
                branch,
                local,
                remote,
            } => format!(
                "diverged: {branch} differs from origin/{branch}; {design} local sha256:{local}, origin sha256:{remote}"
            ),
        }
    }

    /// What the person does next, when it is theirs to do.
    pub fn next(&self) -> Option<&'static str> {
        match self {
            Verdict::Unapproved | Verdict::Changed { .. } => Some(
                "approval is made in Chronis on the owner's instruction (the ritual skill's Approve step)",
            ),
            Verdict::Diverged { .. } => {
                Some("reconcile the local branch with origin, then check again")
            }
            _ => None,
        }
    }
}

/// The `ritual-<key>: <value>` lines of an epic's description; the newest
/// line of each key wins.
pub fn marker<'d>(description: &'d str, key: &str) -> Option<&'d str> {
    let mut found = None;
    for line in description.lines() {
        let Some(rest) = line.trim().strip_prefix("ritual-") else {
            continue;
        };
        let Some((k, value)) = rest.split_once(':') else {
            continue;
        };
        if k == key {
            found = Some(value.trim());
        }
    }
    found
}

/// `<path> sha256:<hex> by <name>` split into the design path and digest.
pub fn approval(value: &str) -> Option<(String, String)> {
    let mut words = value.split_whitespace();
    let design = words.next()?.to_owned();
    let sha = words.find_map(|w| w.strip_prefix("sha256:"))?.to_owned();
    Some((design, sha))
}

/// sha256 as `shasum -a 256` prints it.
pub fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .fold(String::with_capacity(64), |mut hex, b| {
            let _ = write!(hex, "{b:02x}");
            hex
        })
}

pub struct Epic {
    pub approved: bool,
    pub description: String,
}

/// The epic as `cn list --format json --all` in `repo` prints it.
pub fn read_epic(repo: &Path, id: &str) -> Result<Epic, String> {
    let out = run(
        Command::new("cn")
            .current_dir(repo)
            .args(["list", "--format", "json", "--all"]),
        CN_CALL,
    )?;
    if !out.ok {
        return Err(format!("cn list failed: {}", out.stderr.trim()));
    }
    let tasks: serde_json::Value = serde_json::from_slice(&out.stdout)
        .map_err(|e| format!("cn list printed something other than JSON: {e}"))?;
    let task = tasks
        .as_array()
        .and_then(|all| all.iter().find(|t| t["id"] == id))
        .ok_or_else(|| format!("no task {id} in {}'s .chronis store", repo.display()))?;
    Ok(Epic {
        approved: task["approved"].as_bool().unwrap_or(false),
        description: task["description"].as_str().unwrap_or("").to_owned(),
    })
}

/// The design's bytes as the flow holds them.
#[derive(Debug)]
pub enum Design {
    Bytes(Vec<u8>),
    /// Local and origin branches each have commits the other lacks: the
    /// design's digest on each side, `None` where a side lacks the file.
    Diverged {
        local: Option<String>,
        remote: Option<String>,
    },
}

/// Read `path` from the flow's branch: the newer of `refs/heads/<branch>` and
/// `refs/remotes/origin/<branch>` (a stale local branch must not read as a
/// changed design), else the working tree of `repo` once neither ref exists.
pub fn read_design(repo: &Path, branch: Option<&str>, path: &str) -> Result<Design, String> {
    let path = path.trim_start_matches("./");
    let Some(branch) = branch else {
        return read_tree(repo, path).map(Design::Bytes);
    };
    let local = rev(repo, &format!("refs/heads/{branch}"));
    let remote = rev(repo, &format!("refs/remotes/origin/{branch}"));
    let pick = match (local, remote) {
        (None, None) => return read_tree(repo, path).map(Design::Bytes),
        (Some(l), None) => l,
        (None, Some(r)) => r,
        (Some(l), Some(r)) if l == r || ancestor(repo, &r, &l)? => l,
        (Some(l), Some(r)) if ancestor(repo, &l, &r)? => r,
        (Some(l), Some(r)) => {
            return Ok(Design::Diverged {
                local: show(repo, &l, path).ok().as_deref().map(sha256),
                remote: show(repo, &r, path).ok().as_deref().map(sha256),
            });
        }
    };
    show(repo, &pick, path)
        .map(Design::Bytes)
        .map_err(|e| format!("{path} is not committed on {branch}: {e}"))
}

/// Whether the epic is approved and its design unchanged since.
pub fn judge(repo: &Path, epic: &Epic) -> Verdict {
    if !epic.approved {
        return Verdict::Unapproved;
    }
    let Some((design, sha)) = marker(&epic.description, "approved").and_then(approval) else {
        return Verdict::MissingDesign { design: None };
    };
    let branch = marker(&epic.description, "branch");
    match read_design(repo, branch, &design) {
        Err(_) => Verdict::MissingDesign {
            design: Some(design),
        },
        Ok(Design::Bytes(bytes)) if sha256(&bytes) == sha => Verdict::Approved { design },
        Ok(Design::Bytes(_)) => Verdict::Changed { design },
        Ok(Design::Diverged { local, remote }) => Verdict::Diverged {
            design,
            branch: branch.unwrap_or_default().to_owned(),
            local: local.unwrap_or_else(|| "missing".into()),
            remote: remote.unwrap_or_else(|| "missing".into()),
        },
    }
}

/// `--repo`, or the main checkout of `dir`: the flow's `.chronis/` store
/// lives there even when the work runs in a linked worktree.
pub fn resolve_repo(explicit: Option<PathBuf>, dir: &Path) -> Result<PathBuf, String> {
    if let Some(repo) = explicit {
        return Ok(repo);
    }
    let out = git(
        dir,
        &["rev-parse", "--path-format=absolute", "--git-common-dir"],
    )?;
    let common = PathBuf::from(String::from_utf8_lossy(&out).trim());
    common
        .parent()
        .map(Path::to_path_buf)
        .ok_or_else(|| "the git common dir has no parent".into())
}

fn read_tree(repo: &Path, path: &str) -> Result<Vec<u8>, String> {
    let file = repo.join(path);
    std::fs::read(&file).map_err(|e| format!("reading {}: {e}", file.display()))
}

fn rev(repo: &Path, reference: &str) -> Option<String> {
    let spec = format!("{reference}^{{commit}}");
    git(repo, &["rev-parse", "--verify", "--quiet", &spec])
        .ok()
        .map(|out| String::from_utf8_lossy(&out).trim().to_owned())
}

fn ancestor(repo: &Path, older: &str, newer: &str) -> Result<bool, String> {
    let out = run(
        Command::new("git")
            .arg("-C")
            .arg(repo)
            .args(["merge-base", "--is-ancestor", older, newer]),
        GIT_CALL,
    )?;
    match out.code {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        _ => Err(format!("git merge-base failed: {}", out.stderr.trim())),
    }
}

fn show(repo: &Path, commit: &str, path: &str) -> Result<Vec<u8>, String> {
    git(repo, &["show", &format!("{commit}:{path}")])
}

fn git(repo: &Path, args: &[&str]) -> Result<Vec<u8>, String> {
    let out = run(Command::new("git").arg("-C").arg(repo).args(args), GIT_CALL)?;
    if out.ok {
        Ok(out.stdout)
    } else {
        Err(format!(
            "git {} failed: {}",
            args.join(" "),
            out.stderr.trim()
        ))
    }
}

struct Output {
    ok: bool,
    code: Option<i32>,
    stdout: Vec<u8>,
    stderr: String,
}

/// Runs `cmd`, killing and reaping it at `budget`. Pipes drain on threads so
/// a child filling one cannot stall the deadline poll.
fn run(cmd: &mut Command, budget: Duration) -> Result<Output, String> {
    let name = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("starting {name}: {e}"))?;
    let mut out = child.stdout.take().expect("piped stdout");
    let mut err = child.stderr.take().expect("piped stderr");
    let stdout = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = out.read_to_end(&mut buf);
        buf
    });
    let stderr = thread::spawn(move || {
        let mut buf = Vec::new();
        let _ = err.read_to_end(&mut buf);
        buf
    });
    let until = Instant::now() + budget;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() >= until => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} gave no answer in {}s", budget.as_secs()));
            }
            Ok(None) => thread::sleep(Duration::from_millis(20)),
            Err(e) => return Err(format!("waiting on {name}: {e}")),
        }
    };
    Ok(Output {
        ok: status.success(),
        code: status.code(),
        stdout: stdout.join().unwrap_or_default(),
        stderr: String::from_utf8_lossy(&stderr.join().unwrap_or_default()).into_owned(),
    })
}
