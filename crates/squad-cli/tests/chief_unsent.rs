use std::fs;
use std::process::Command;

#[test]
fn chief_once_exits_1_when_the_owner_list_was_not_sent() {
    let root = std::env::temp_dir().join(format!("squad-chief-unsent-{}", std::process::id()));
    let _ = fs::remove_dir_all(&root);
    fs::create_dir_all(root.join(".claude/squad/p")).unwrap();
    fs::write(
        root.join("machine.yaml"),
        "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: m\nspec:\n  chief:\n    notify: [false]\n",
    )
    .unwrap();
    let squad = |args: &[&str]| {
        Command::new(env!("CARGO_BIN_EXE_squad"))
            .args(args)
            .env("SQUAD_ROOT", &root)
            .env("SQUAD_MACHINE", root.join("machine.yaml"))
            .env("SQUAD_CHIEF_RULES", root.join("no-rules.yaml"))
            .output()
            .unwrap()
    };
    assert!(squad(&["ask", "p", "sent?", "--card", "k"])
        .status
        .success());
    let out = squad(&["chief", "--once"]);
    assert_eq!(out.status.code(), Some(1));
    assert_eq!(
        String::from_utf8_lossy(&out.stderr),
        "squad: chief: owner list not sent: false exited 1\n"
    );
    assert!(!root.join(".claude/squad/chief-owner.txt").exists());
    let _ = fs::remove_dir_all(&root);
}
