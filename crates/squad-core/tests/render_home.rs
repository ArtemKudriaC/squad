use squad_core::config::{parse_machine, parse_wake, render_machine, Machine};

#[test]
fn render_machine_reads_wake_keys_only_from_the_machine_it_renders() {
    let home = std::env::temp_dir().join(format!("squad-render-home-{}", std::process::id()));
    let dir = home.join(".config/squad");
    std::fs::create_dir_all(&dir).unwrap();
    let owner = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: box\nspec:\n  notify:\n    command: [tell, \"{text}\"]\n    maxPerHour: 3\n  coordinator:\n    command: [coord]\n";
    std::fs::write(dir.join("machine.yaml"), owner).unwrap();
    std::env::set_var("HOME", &home);
    std::env::remove_var("SQUAD_MACHINE");

    assert_eq!(
        render_machine(&Machine::default()),
        "apiVersion: squad/v1\nkind: Machine\nspec:\n"
    );
    let plain = "apiVersion: squad/v1\nkind: Machine\nmetadata:\n  name: app\nspec:\n";
    assert_eq!(render_machine(&parse_machine(plain).unwrap()), plain);

    let m = parse_machine(owner).unwrap();
    let out = render_machine(&m);
    assert_eq!(
        parse_wake(&out).unwrap(),
        parse_wake(owner).unwrap(),
        "{out}"
    );
    assert_eq!(parse_machine(&out).unwrap(), m);
    let _ = std::fs::remove_dir_all(&home);
}
