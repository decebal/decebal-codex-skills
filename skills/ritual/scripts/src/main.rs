use std::path::PathBuf;
use std::process::ExitCode;

use ritual_check::{judge, marker, read_design, read_epic, resolve_repo, sha256, Design};

const USAGE: &str = "\
ritual-check: the ritual's approval gate, read from Chronis

Usage:
  ritual-check check <epic> [--repo <dir>]
      exit 0 + `approved`; exit 1 + `unapproved`, `changed since approval`,
      `missing design` or `diverged`
  ritual-check digest <epic> [--repo <dir>] [--design <path>]
      print `<design> sha256:<hex>`, the digest `check` compares; the design
      defaults to the epic's newest ritual-design line

The design is read from the epic's ritual-branch (the newer of the local
branch and origin's), else from the repo's working tree. --repo is the
checkout holding .chronis/; default: the main checkout of the current
directory. Exit 2 on a usage or read error.";

struct Args {
    command: String,
    epic: String,
    repo: Option<PathBuf>,
    design: Option<String>,
}

fn parse(mut argv: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut positional = Vec::new();
    let (mut repo, mut design) = (None, None);
    while let Some(arg) = argv.next() {
        match arg.as_str() {
            "-h" | "--help" | "help" => return Err(String::new()),
            "--repo" => repo = Some(PathBuf::from(argv.next().ok_or("--repo needs a dir")?)),
            "--design" => design = Some(argv.next().ok_or("--design needs a path")?),
            flag if flag.starts_with('-') => return Err(format!("unknown flag {flag}")),
            _ => positional.push(arg),
        }
    }
    let [command, epic] = <[String; 2]>::try_from(positional)
        .map_err(|_| "expected a command and an epic id".to_owned())?;
    if command == "check" && design.is_some() {
        return Err("--design applies to digest only".into());
    }
    Ok(Args {
        command,
        epic,
        repo,
        design,
    })
}

fn main() -> ExitCode {
    let args = match parse(std::env::args().skip(1)) {
        Ok(args) => args,
        Err(e) if e.is_empty() => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(e) => {
            eprintln!("{e}\n\n{USAGE}");
            return ExitCode::from(2);
        }
    };
    match run(&args) {
        Ok(code) => code,
        Err(e) => {
            eprintln!("ritual-check: {e}");
            ExitCode::from(2)
        }
    }
}

fn run(args: &Args) -> Result<ExitCode, String> {
    let here = std::env::current_dir().map_err(|e| format!("reading the current dir: {e}"))?;
    let repo = resolve_repo(args.repo.clone(), &here)?;
    let epic = read_epic(&repo, &args.epic)?;
    match args.command.as_str() {
        "check" => {
            let verdict = judge(&repo, &epic);
            println!("{}", verdict.describe());
            if let Some(next) = verdict.next() {
                println!("{next}");
            }
            Ok(if verdict.ok() {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        "digest" => {
            let design = match &args.design {
                Some(d) => d.clone(),
                None => marker(&epic.description, "design")
                    .ok_or_else(|| {
                        format!("{} has no ritual-design line; pass --design", args.epic)
                    })?
                    .to_owned(),
            };
            let branch = marker(&epic.description, "branch");
            match read_design(&repo, branch, &design)? {
                Design::Bytes(bytes) => {
                    println!("{design} sha256:{}", sha256(&bytes));
                    Ok(ExitCode::SUCCESS)
                }
                Design::Diverged { local, remote } => {
                    let branch = branch.unwrap_or_default();
                    println!(
                        "diverged: {branch} differs from origin/{branch}; {design} local sha256:{}, origin sha256:{}",
                        local.as_deref().unwrap_or("missing"),
                        remote.as_deref().unwrap_or("missing"),
                    );
                    Ok(ExitCode::from(1))
                }
            }
        }
        other => Err(format!("unknown command {other}; see --help")),
    }
}
