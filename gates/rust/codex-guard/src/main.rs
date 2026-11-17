//! codex-guard — the guard-rail hooks as one binary.
//!
//! ```text
//! codex-guard infra-guard        # PreToolUse, Bash
//! codex-guard bash-hygiene       # PreToolUse, Bash
//! codex-guard pr-guard           # PreToolUse, Bash
//! codex-guard stack-guard        # PreToolUse, Bash
//! codex-guard prompt-number      # PreToolUse, apply_patch
//! codex-guard rule-scope         # PreToolUse, apply_patch and Bash
//! codex-guard comment-hygiene    # PostToolUse, apply_patch
//! codex-guard trust '<command>'  # vet a wrapper chain, record the judgement
//! ```
//!
//! Each hook subcommand reads one JSON payload on stdin. Exit 0 with no output
//! is an allow, which is the common case and costs the model nothing.
//!
//! An unparseable payload allows. A guard that crashed on a surprising field
//! shape would fail closed on every tool call, and that blast radius is worse
//! than the miss.

mod bash_hygiene;
mod comment_hygiene;
mod hook;
mod infra;
mod pr_guard;
mod prompt_number;
mod rule_scope;
mod session_state;
mod stack_guard;
mod stop_guard;
mod trust;
mod worktree_guard;

#[cfg(test)]
#[path = "payload_size_tests.rs"]
mod payload_size_tests;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let sub = args.first().map(String::as_str).unwrap_or("");

    if sub == "trust" {
        return trust::run(args.get(1).map(String::as_str).unwrap_or(""));
    }

    let hookish = matches!(
        sub,
        "infra-guard"
            | "bash-hygiene"
            | "pr-guard"
            | "stack-guard"
            | "prompt-number"
            | "rule-scope"
            | "comment-hygiene"
            | "worktree-guard"
            | "stop-guard"
    );
    if !hookish {
        eprintln!(
            "usage: codex-guard <infra-guard|bash-hygiene|pr-guard|stack-guard|prompt-number|rule-scope|comment-hygiene|worktree-guard|stop-guard|trust>"
        );
        return ExitCode::from(2);
    }

    let Some(payload) = hook::read_payload() else {
        return ExitCode::SUCCESS;
    };

    match sub {
        "infra-guard" => infra::run(&payload),
        "bash-hygiene" => bash_hygiene::run(&payload),
        "pr-guard" => pr_guard::run(&payload),
        "stack-guard" => stack_guard::run(&payload),
        "prompt-number" => prompt_number::run(&payload),
        "rule-scope" => rule_scope::run(&payload),
        "comment-hygiene" => comment_hygiene::run(&payload),
        "worktree-guard" => worktree_guard::run(&payload),
        "stop-guard" => stop_guard::run(&payload),
        _ => unreachable!("checked above"),
    }
}
