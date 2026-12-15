use std::fs;
use std::path::Path;

use vint_core::{Config, PolicyError, ensure_outside_repo, policy::ROOT_MARKER};

fn with_directory(name: &str, run: impl FnOnce(&Path)) {
    let root = std::env::temp_dir().join(format!("vint-core-{name}-{}", std::process::id()));
    fs::create_dir(&root).unwrap();
    run(&root);
    fs::remove_dir_all(root).unwrap();
}

#[test]
fn subdirectories_stay_under_their_configured_roots() {
    with_directory("outputs", |root| {
        let cfg = Config {
            cache_dir: root.join("cache"),
            data_dir: root.join("data"),
            ..Config::default()
        };
        assert_eq!(
            cfg.cache_subdir("shaders").unwrap(),
            root.join("cache/shaders")
        );
        assert_eq!(
            cfg.data_subdir("ABCDEF01/storage").unwrap(),
            root.join("data/ABCDEF01/storage")
        );
        assert!(cfg.cache_dir.join("shaders").is_dir());
        assert!(cfg.data_dir.join("ABCDEF01/storage").is_dir());
        let outside = root.join("elsewhere");
        assert!(cfg.cache_subdir("../elsewhere").is_err());
        assert!(cfg.data_subdir(outside.to_str().unwrap()).is_err());
        assert!(!outside.exists());
    });
}

#[test]
fn marker_protects_existing_and_future_outputs_before_creation() {
    with_directory("marker", |root| {
        let repo = root.join("clone");
        fs::create_dir(&repo).unwrap();
        fs::write(repo.join(ROOT_MARKER), "").unwrap();
        let cfg = Config {
            cache_dir: repo.join("cache"),
            ..Config::default()
        };
        for path in [&repo, &repo.join(ROOT_MARKER), &repo.join("cache/shaders")] {
            assert!(matches!(
                ensure_outside_repo(path),
                Err(PolicyError::InsideRepo { .. })
            ));
        }
        assert!(cfg.cache_subdir("shaders").is_err());
        assert!(!cfg.cache_dir.exists());
        ensure_outside_repo(&root.join("clone-2/cache")).unwrap();
        ensure_outside_repo(&repo.join("../out")).unwrap();
    });
}

#[test]
fn resolution_failures_are_not_treated_as_missing_directories() {
    let invalid = std::env::temp_dir().join("bad\0path/file");
    assert!(matches!(
        ensure_outside_repo(&invalid),
        Err(PolicyError::Io { .. })
    ));
}

#[test]
#[cfg(any(unix, windows))]
fn markers_on_either_side_of_a_link_protect_the_tree() {
    #[cfg(unix)]
    use std::os::unix::fs::symlink as link;
    #[cfg(windows)]
    use std::os::windows::fs::symlink_dir as link;

    with_directory("links", |root| {
        let target = root.join("target");
        let alias = root.join("alias");
        fs::create_dir(&target).unwrap();
        fs::create_dir(&alias).unwrap();
        let link_path = alias.join("link");
        let result = link(&target, &link_path);
        // Windows may require Developer Mode or an elevated token to create a symlink.
        #[cfg(windows)]
        if result
            .as_ref()
            .is_err_and(|e| e.raw_os_error() == Some(1314))
        {
            eprintln!("Skipping link checks because Windows denied symlink creation");
            return;
        }
        result.unwrap();
        let output = link_path.join("new/output");
        ensure_outside_repo(&output).unwrap();
        for dir in [&target, &alias] {
            let marker = dir.join(ROOT_MARKER);
            fs::write(&marker, "").unwrap();
            assert!(matches!(
                ensure_outside_repo(&output),
                Err(PolicyError::InsideRepo { .. })
            ));
            fs::remove_file(marker).unwrap();
        }
        fs::remove_dir(target).unwrap();
        assert!(matches!(
            ensure_outside_repo(&link_path),
            Err(PolicyError::Io { .. })
        ));
    });
}
