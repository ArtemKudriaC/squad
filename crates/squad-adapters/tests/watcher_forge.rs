use squad_adapters::ops::SystemOps;
use std::fs;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

fn ops(root: &Path) -> SystemOps {
    let _ = fs::remove_dir_all(root);
    fs::create_dir_all(root.join("state/p")).unwrap();
    SystemOps {
        state: root.join("state"),
        root: root.to_path_buf(),
    }
}

fn stub(dir: &Path) -> PathBuf {
    let f = dir.join("squad");
    fs::write(
        &f,
        "#!/bin/sh\nprintf '%s|%s\\n' \"$*\" \"$SQUAD_FORGE_COMMAND\" > \"$PWD/seen\"\n",
    )
    .unwrap();
    fs::set_permissions(&f, fs::Permissions::from_mode(0o755)).unwrap();
    f
}

fn seen(root: &Path) -> String {
    let f = root.join("seen");
    let end = Instant::now() + Duration::from_secs(10);
    while Instant::now() < end && fs::read_to_string(&f).map_or(true, |t| !t.ends_with('\n')) {
        std::thread::sleep(Duration::from_millis(25));
    }
    fs::read_to_string(f).unwrap_or_default()
}

#[test]
fn the_watcher_gets_the_callers_forge_command_else_the_corrections_adapter() {
    let root = std::env::temp_dir().join(format!("squad-watcher-forge-{}", std::process::id()));
    let ops = ops(&root);
    let exe = stub(&root);

    std::env::set_var("SQUAD_FORGE_COMMAND", "fake/forge --json");
    ops.watcher_of("p", &exe).expect("a watcher starts");
    assert_eq!(seen(&root), "watch p --loop|fake/forge --json\n");

    fs::remove_file(root.join("seen")).unwrap();
    fs::remove_file(root.join("state/p/watch.pid")).unwrap();
    std::env::remove_var("SQUAD_FORGE_COMMAND");
    ops.watcher_of("p", &exe).expect("a second watcher starts");
    assert_eq!(seen(&root), "watch p --loop|bin/corrections adapter\n");
}
