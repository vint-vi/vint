//! Build the three matched Windows walk executables or merge one training
//! snapshot. The indoor runner also uses the output guard before staging.
//! Run with cargo run -p vint-core --example walk_build -- MODE.
//! See docs/engineering/walking.md. This helper never starts the title.

use anyhow::{Context, Result, bail, ensure};
use std::env;
use std::path::{Path, PathBuf};
use std::process::Command;
use vint_core::ensure_outside_repo;

const TARGET: &str = "x86_64-pc-windows-msvc";

fn private(path: PathBuf) -> Result<PathBuf> {
    ensure!(path.is_absolute(), "expected an absolute path");
    let text = path.to_str().context("expected a Unicode path")?;
    ensure!(
        !text.contains(['%', '\x1f']),
        "profile path contains a pattern or flag separator"
    );
    ensure_outside_repo(&path)?;
    Ok(path)
}

fn setting(key: &str) -> Result<PathBuf> {
    let value = env::var_os(key).with_context(|| format!("set {key} first"))?;
    private(PathBuf::from(value)).with_context(|| format!("checking {key}"))
}

fn complete(path: &Path) -> Result<()> {
    let info = path
        .metadata()
        .with_context(|| format!("missing {}", path.display()))?;
    ensure!(
        info.is_file() && info.len() > 0,
        "empty or invalid {}",
        path.display()
    );
    Ok(())
}

fn run(command: &mut Command) -> Result<()> {
    let status = command
        .status()
        .with_context(|| format!("starting {:?}", command.get_program()))?;
    ensure!(
        status.success(),
        "{:?} exited with {status}",
        command.get_program()
    );
    Ok(())
}

fn merge(root: &Path, profile: &Path) -> Result<()> {
    let drive = setting("VINT_TRAIN_DIR")?;
    let raw = private(drive.join("walk.profraw"))?;
    complete(&private(drive.join("walk.json"))?)?;
    complete(&raw)?;
    let tools = env::var_os("VINT_PROFDATA").context("set VINT_PROFDATA to llvm-profdata.exe")?;
    ensure!(
        !profile.try_exists()?,
        "use a fresh build directory for a new training profile"
    );
    // Verify the merge before publishing it. A prior snapshot is never overwritten.
    let temp = private(root.join(format!("walk-{}.tmp", std::process::id())))?;
    let reserve = std::fs::File::create_new(&temp)?;
    drop(reserve);
    let result = (|| {
        run(Command::new(&tools)
            .arg("merge")
            .arg(raw)
            .arg("-o")
            .arg(&temp))?;
        complete(&temp)?;
        run(Command::new(tools).arg("show").arg(&temp))?;
        std::fs::hard_link(&temp, profile)?;
        Ok::<_, anyhow::Error>(())
    })();
    std::fs::remove_file(&temp)?;
    result
}

fn flags(mode: &str, discard: &Path, profile: &Path) -> Result<String> {
    match mode {
        "baseline" => Ok(String::new()),
        "train" => Ok(format!(
            "--cfg=vint_pgo_train\x1f-Cprofile-generate={}",
            discard.display()
        )),
        "use" => Ok(format!("-Cprofile-use={}", profile.display())),
        _ => bail!("expected baseline, train, merge or use"),
    }
}

fn main() -> Result<()> {
    let mut args = env::args().skip(1);
    let mode = args
        .next()
        .context("expected baseline, train, merge or use")?;
    if mode == "guard" {
        let paths = args.collect::<Vec<_>>();
        ensure!(!paths.is_empty(), "missing output paths");
        for name in paths {
            private(PathBuf::from(name))?;
        }
        return Ok(());
    }
    ensure!(args.next().is_none(), "supply exactly one mode");
    let root = setting("VINT_PGO_DIR")?;
    let profile = private(root.join("walk.profdata"))?;
    if mode == "merge" {
        std::fs::create_dir_all(&root)?;
        return merge(&root, &profile);
    }
    let discard = private(root.join("discard"))?;
    let flags = flags(&mode, &discard, &profile)?;
    let output = private(root.join(&mode))?;
    let exe = private(output.join(TARGET).join("release/vint.exe"))?;
    if mode == "train" {
        std::fs::create_dir_all(discard)?;
    } else if mode == "use" {
        complete(&profile)?;
    }
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    run(Command::new(env!("CARGO"))
        .current_dir(workspace)
        .env_remove("RUSTFLAGS")
        .env("CARGO_ENCODED_RUSTFLAGS", flags)
        .args([
            "build",
            "--locked",
            "--offline",
            "--release",
            "-p",
            "vint",
            "--features",
            "bench",
            "--target",
            TARGET,
            "--target-dir",
        ])
        .arg(output))?;
    complete(&exe)?;
    println!("{}", exe.display());
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_instrumentation_in_control_or_scoring_build() {
        let file = Path::new("private space/walk.profdata");
        let discard = Path::new("private space/discard");
        assert_eq!(flags("baseline", discard, file).unwrap(), "");
        assert_eq!(
            flags("train", discard, file).unwrap(),
            "--cfg=vint_pgo_train\x1f-Cprofile-generate=private space/discard"
        );
        assert_eq!(
            flags("use", discard, file).unwrap(),
            "-Cprofile-use=private space/walk.profdata"
        );
        assert!(flags("../other", discard, file).is_err());
    }

    #[test]
    fn rejects_relative_patterns_and_checkouts_even_for_missing_paths() {
        assert!(private(PathBuf::from("relative")).is_err());
        assert!(private(env::temp_dir().join("walk-%p")).is_err());
        assert!(private(Path::new(env!("CARGO_MANIFEST_DIR")).join("absent/walk")).is_err());
    }
}
