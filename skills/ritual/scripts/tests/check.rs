//! `ritual-check` against a throwaway git repo and a stand-in `cn` on PATH
//! that prints a fixed task list; the real tracker is never touched.

use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

use ritual_check::sha256;
use tempfile::TempDir;

const DESIGN: &str = "docs/plans/2026-12-12-x-design.md";
const BRANCH: &str = "feat/x";

struct Fixture {
    _dir: TempDir,
    repo: PathBuf,
    origin: PathBuf,
    bin: PathBuf,
}

fn git(dir: &Path, args: &[&str]) -> String {
    let out = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args(args)
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@example.com")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@example.com")
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "git {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    String::from_utf8_lossy(&out.stdout).trim().to_owned()
}

fn commit_design(dir: &Path, text: &str) {
    let file = dir.join(DESIGN);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(&file, text).unwrap();
    git(dir, &["add", DESIGN]);
    git(dir, &["commit", "-q", "-m", text]);
}

impl Fixture {
    /// A repo on `main` with `origin` (bare) and the flow's branch, holding
    /// `design` in one commit, pushed.
    fn new(design: &str) -> Self {
        let dir = TempDir::new().unwrap();
        let repo = dir.path().join("repo");
        let origin = dir.path().join("origin.git");
        let bin = dir.path().join("bin");
        fs::create_dir_all(&repo).unwrap();
        fs::create_dir_all(&bin).unwrap();
        git(dir.path(), &["init", "-q", "--bare", "origin.git"]);
        git(&repo, &["init", "-q", "-b", "main"]);
        fs::write(repo.join("README.md"), "x\n").unwrap();
        git(&repo, &["add", "README.md"]);
        git(&repo, &["commit", "-q", "-m", "init"]);
        git(
            &repo,
            &["remote", "add", "origin", origin.to_str().unwrap()],
        );
        git(&repo, &["switch", "-q", "-c", BRANCH]);
        commit_design(&repo, design);
        git(&repo, &["push", "-q", "origin", BRANCH, "main"]);
        git(&repo, &["fetch", "-q", "origin"]);
        git(&repo, &["switch", "-q", "main"]);
        Fixture {
            _dir: dir,
            repo,
            origin,
            bin,
        }
    }

    /// The stand-in `cn`: prints one epic as `cn list --format json --all`.
    fn epic(&self, approved: bool, lines: &[String]) {
        let task = serde_json::json!([{
            "id": "t-epic",
            "status": "open",
            "task_type": "epic",
            "approved": approved,
            "description": format!("An epic.\n\n{}", lines.join("\n")),
        }]);
        let json = self.bin.join("tasks.json");
        fs::write(&json, task.to_string()).unwrap();
        let cn = self.bin.join("cn");
        fs::write(
            &cn,
            format!(
                "#!/bin/sh\n[ \"$1 $2 $3 $4\" = \"list --format json --all\" ] || exit 9\ncat '{}'\n",
                json.display()
            ),
        )
        .unwrap();
        fs::set_permissions(&cn, fs::Permissions::from_mode(0o755)).unwrap();
    }

    fn run(&self, cwd: &Path, args: &[&str]) -> Output {
        let path = format!(
            "{}:{}",
            self.bin.display(),
            std::env::var("PATH").unwrap_or_default()
        );
        Command::new(env!("CARGO_BIN_EXE_ritual-check"))
            .current_dir(cwd)
            .args(args)
            .env("PATH", path)
            .env("GIT_CONFIG_GLOBAL", "/dev/null")
            .env("GIT_CONFIG_NOSYSTEM", "1")
            .output()
            .unwrap()
    }

    fn check(&self) -> (i32, String) {
        let out = self.run(&self.repo, &["check", "t-epic"]);
        (
            out.status.code().unwrap(),
            String::from_utf8_lossy(&out.stdout).into_owned(),
        )
    }

    /// A second clone that pushes `text` as a new design commit to origin.
    fn push_from_elsewhere(&self, text: &str) {
        let other = self.repo.parent().unwrap().join("other");
        if !other.exists() {
            git(
                self.repo.parent().unwrap(),
                &["clone", "-q", self.origin.to_str().unwrap(), "other"],
            );
            git(&other, &["switch", "-q", BRANCH]);
        }
        commit_design(&other, text);
        git(&other, &["push", "-q", "origin", BRANCH]);
    }
}

fn approved_line(text: &str) -> String {
    format!(
        "ritual-approved: {DESIGN} sha256:{} by Owner",
        sha256(text.as_bytes())
    )
}

fn flow(text: &str) -> Vec<String> {
    vec![
        format!("ritual-branch: {BRANCH}"),
        format!("ritual-design: {DESIGN}"),
        approved_line(text),
    ]
}

#[test]
fn unapproved_epic_fails() {
    let f = Fixture::new("v1\n");
    f.epic(false, &flow("v1\n"));
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert!(out.starts_with("unapproved\n"), "{out}");
}

#[test]
fn approved_and_unchanged_passes() {
    let f = Fixture::new("v1\n");
    f.epic(true, &flow("v1\n"));
    let (code, out) = f.check();
    assert_eq!(code, 0, "{out}");
    assert_eq!(
        out,
        format!("approved: {DESIGN} is unchanged since approval\n")
    );
}

#[test]
fn newest_approved_line_wins() {
    let f = Fixture::new("v1\n");
    let mut lines = flow("v0\n");
    lines.push(approved_line("v1\n"));
    f.epic(true, &lines);
    assert_eq!(f.check().0, 0);
}

#[test]
fn edit_after_approval_is_changed() {
    let f = Fixture::new("v1\n");
    git(&f.repo, &["switch", "-q", BRANCH]);
    commit_design(&f.repo, "v2\n");
    git(&f.repo, &["switch", "-q", "main"]);
    f.epic(true, &flow("v1\n"));
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert!(
        out.starts_with(&format!("changed since approval: {DESIGN}\n")),
        "{out}"
    );
}

#[test]
fn no_approved_line_is_missing_design() {
    let f = Fixture::new("v1\n");
    f.epic(true, &[format!("ritual-branch: {BRANCH}")]);
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert_eq!(out, "missing design: no ritual-approved line names one\n");
}

#[test]
fn design_absent_from_branch_is_missing_design() {
    let f = Fixture::new("v1\n");
    let line = "ritual-approved: docs/plans/nope.md sha256:00 by Owner".to_owned();
    f.epic(true, &[format!("ritual-branch: {BRANCH}"), line]);
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert_eq!(out, "missing design: docs/plans/nope.md\n");
}

#[test]
fn stale_local_branch_reads_origin() {
    let f = Fixture::new("v1\n");
    f.push_from_elsewhere("v2\n");
    git(&f.repo, &["fetch", "-q", "origin"]);
    f.epic(true, &flow("v2\n"));
    let (code, out) = f.check();
    assert_eq!(code, 0, "{out}");
}

#[test]
fn local_ahead_of_origin_reads_local() {
    let f = Fixture::new("v1\n");
    git(&f.repo, &["switch", "-q", BRANCH]);
    commit_design(&f.repo, "v2\n");
    git(&f.repo, &["switch", "-q", "main"]);
    f.epic(true, &flow("v2\n"));
    assert_eq!(f.check().0, 0);
}

#[test]
fn diverged_branches_report_both_digests() {
    let f = Fixture::new("v1\n");
    f.push_from_elsewhere("remote\n");
    git(&f.repo, &["fetch", "-q", "origin"]);
    git(&f.repo, &["switch", "-q", BRANCH]);
    commit_design(&f.repo, "local\n");
    git(&f.repo, &["switch", "-q", "main"]);
    f.epic(true, &flow("local\n"));
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert!(out.starts_with("diverged: "), "{out}");
    assert!(out.contains(&sha256(b"local\n")), "{out}");
    assert!(out.contains(&sha256(b"remote\n")), "{out}");
}

#[test]
fn diverged_branches_fail_even_with_same_design() {
    let f = Fixture::new("v1\n");
    let other = f.repo.parent().unwrap().join("other");
    git(
        f.repo.parent().unwrap(),
        &["clone", "-q", f.origin.to_str().unwrap(), "other"],
    );
    git(&other, &["switch", "-q", BRANCH]);
    fs::write(other.join("code.rs"), "remote\n").unwrap();
    git(&other, &["add", "code.rs"]);
    git(&other, &["commit", "-q", "-m", "remote code"]);
    git(&other, &["push", "-q", "origin", BRANCH]);
    git(&f.repo, &["fetch", "-q", "origin"]);
    git(&f.repo, &["switch", "-q", BRANCH]);
    fs::write(f.repo.join("code.rs"), "local\n").unwrap();
    git(&f.repo, &["add", "code.rs"]);
    git(&f.repo, &["commit", "-q", "-m", "local code"]);
    git(&f.repo, &["switch", "-q", "main"]);
    f.epic(true, &flow("v1\n"));
    let (code, out) = f.check();
    assert_eq!(code, 1);
    assert!(out.starts_with("diverged: "), "{out}");
}

#[test]
fn merged_and_deleted_branch_reads_working_tree() {
    let f = Fixture::new("v1\n");
    git(&f.repo, &["merge", "-q", "--ff-only", BRANCH]);
    git(&f.repo, &["branch", "-q", "-D", BRANCH]);
    git(&f.repo, &["push", "-q", "origin", "--delete", BRANCH]);
    git(&f.repo, &["fetch", "-q", "--prune", "origin"]);
    f.epic(true, &flow("v1\n"));
    assert_eq!(f.check().0, 0);
}

#[test]
fn digest_prints_what_check_compares() {
    let f = Fixture::new("v1\n");
    f.epic(
        false,
        &[
            format!("ritual-branch: {BRANCH}"),
            format!("ritual-design: {DESIGN}"),
        ],
    );
    let out = f.run(&f.repo, &["digest", "t-epic"]);
    assert_eq!(out.status.code(), Some(0));
    assert_eq!(
        String::from_utf8_lossy(&out.stdout),
        format!("{DESIGN} sha256:{}\n", sha256(b"v1\n"))
    );
}

#[test]
fn digest_without_design_line_needs_flag() {
    let f = Fixture::new("v1\n");
    f.epic(false, &[format!("ritual-branch: {BRANCH}")]);
    assert_eq!(f.run(&f.repo, &["digest", "t-epic"]).status.code(), Some(2));
    let out = f.run(&f.repo, &["digest", "t-epic", "--design", DESIGN]);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn linked_worktree_finds_main_checkout() {
    let f = Fixture::new("v1\n");
    let wt = f.repo.parent().unwrap().join("wt");
    git(
        &f.repo,
        &["worktree", "add", "-q", wt.to_str().unwrap(), BRANCH],
    );
    f.epic(true, &flow("v1\n"));
    let out = f.run(&wt, &["check", "t-epic"]);
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn unknown_epic_is_an_error() {
    let f = Fixture::new("v1\n");
    f.epic(true, &flow("v1\n"));
    let out = f.run(&f.repo, &["check", "t-nope"]);
    assert_eq!(out.status.code(), Some(2));
}

#[test]
fn help_exits_zero() {
    let f = Fixture::new("v1\n");
    let out = f.run(&f.repo, &["--help"]);
    assert_eq!(out.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&out.stdout).contains("ritual-check check <epic>"));
}
