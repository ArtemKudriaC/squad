use squad_core::epoch;
use squad_core::json::{parse, Value};
use std::collections::BTreeMap;
use std::fs::{self, File, FileTimes};
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant, SystemTime};

const TOKEN: &str = "@ROOT@";
const WAIT: Duration = Duration::from_secs(120);
const PENDING: [&str; 0] = [];
const ORPHANED_RUN: &str = r#"(/usr/bin/env -i "$@" <"$T/in" >"$T/out" 2>"$T/err"; echo $? >"$T/rc.t"; mv "$T/rc.t" "$T/rc") &"#;

fn obj(v: &Value) -> &[(String, Value)] {
    match v {
        Value::Obj(m) => m,
        _ => &[],
    }
}

fn s<'a>(v: &'a Value, k: &str) -> &'a str {
    v.get(k).and_then(Value::as_str).unwrap_or("")
}

fn base64_decode(t: &str) -> Vec<u8> {
    let val = |c: u8| match c {
        b'A'..=b'Z' => c - b'A',
        b'a'..=b'z' => c - b'a' + 26,
        b'0'..=b'9' => c - b'0' + 52,
        b'+' => 62,
        _ => 63,
    };
    let digits: Vec<u8> = t.bytes().filter(|c| *c != b'=').map(val).collect();
    let mut out = Vec::new();
    for c in digits.chunks(4) {
        let n = c
            .iter()
            .enumerate()
            .fold(0u32, |n, (i, d)| n | u32::from(*d) << (18 - 6 * i));
        out.extend(&n.to_be_bytes()[1..c.len()]);
    }
    out
}

fn bytes_and_mode(v: &Value) -> (Vec<u8>, u32) {
    match v {
        Value::Str(t) => (t.clone().into_bytes(), 0o644),
        v => {
            let bytes = match v.get("text") {
                Some(Value::Str(t)) => t.clone().into_bytes(),
                _ => base64_decode(s(v, "base64")),
            };
            let mode = v.get("mode").and_then(Value::as_str).unwrap_or("644");
            (bytes, u32::from_str_radix(mode, 8).unwrap_or(0o644))
        }
    }
}

fn replace(b: &[u8], from: &[u8], to: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if !from.is_empty() && b[i..].starts_with(from) {
            out.extend_from_slice(to);
            i += from.len();
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    out
}

fn walk(d: &Path, out: &mut Vec<PathBuf>) {
    let mut es: Vec<PathBuf> = fs::read_dir(d)
        .unwrap()
        .map(|e| e.unwrap().path())
        .collect();
    es.sort();
    for p in es {
        out.push(p.clone());
        if p.is_dir() && !p.is_symlink() {
            walk(&p, out);
        }
    }
}

fn materialize(before: &Value, r: &Path, now: SystemTime) {
    for (rel, v) in obj(before) {
        let (bytes, mode) = bytes_and_mode(v);
        let f = r.join(rel);
        fs::create_dir_all(f.parent().unwrap()).unwrap();
        let root = r.to_str().unwrap().as_bytes();
        fs::write(&f, replace(&bytes, TOKEN.as_bytes(), root)).unwrap();
        fs::set_permissions(&f, fs::Permissions::from_mode(mode)).unwrap();
    }
    let mut all = vec![r.to_path_buf()];
    walk(r, &mut all);
    for p in all {
        let times = FileTimes::new().set_accessed(now).set_modified(now);
        File::open(&p).unwrap().set_times(times).unwrap();
    }
}

fn snapshot(r: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut all = Vec::new();
    walk(r, &mut all);
    all.iter()
        .filter(|f| f.is_file() || f.is_symlink())
        .map(|f| {
            let rel = f.strip_prefix(r).unwrap().to_string_lossy().into_owned();
            let bytes = if f.is_symlink() {
                format!("-> {}", fs::read_link(f).unwrap().display()).into_bytes()
            } else {
                fs::read(f).unwrap()
            };
            (rel, as_token(&bytes, r))
        })
        .collect()
}

fn as_token(b: &[u8], r: &Path) -> Vec<u8> {
    let real = fs::canonicalize(r).unwrap_or_else(|_| r.to_path_buf());
    let mut paths = vec![
        r.to_string_lossy().into_owned(),
        real.to_string_lossy().into_owned(),
    ];
    paths.sort_by_key(|p| std::cmp::Reverse(p.len()));
    paths.dedup();
    paths.iter().fold(b.to_vec(), |b, p| {
        replace(&b, p.as_bytes(), TOKEN.as_bytes())
    })
}

struct Run {
    after: BTreeMap<String, Vec<u8>>,
    stdout: Vec<u8>,
    stderr: Vec<u8>,
    exit: Vec<u8>,
}

fn run_case(case: &Value, t: &Path, squad: &str) -> Run {
    let cmd = case.get("cmd").unwrap();
    let r = t.join("w");
    fs::create_dir_all(&r).unwrap();
    let env = cmd.get("env").unwrap();
    let at = epoch(s(env, "SQUAD_NOW")).expect("a case sets SQUAD_NOW");
    let now = SystemTime::UNIX_EPOCH + Duration::from_secs_f64(at);
    materialize(case.get("before").unwrap(), &r, now);
    let root = r.to_str().unwrap();
    let sub = |v: &str| v.replace(TOKEN, root);
    let argv: Vec<String> = match cmd.get("argv") {
        Some(Value::Arr(a)) => a
            .iter()
            .skip(1)
            .map(|x| x.as_str().unwrap().into())
            .collect(),
        _ => panic!("a case has an argv"),
    };
    fs::write(t.join("in"), s(cmd, "stdin")).unwrap();
    let vars = obj(env)
        .iter()
        .map(|(k, v)| format!("{k}={}", sub(v.as_str().unwrap_or(""))));
    let started = Command::new("/bin/sh")
        .arg("-c")
        .arg(ORPHANED_RUN)
        .arg("sh")
        .args(vars)
        .arg(squad)
        .args(&argv)
        .env_clear()
        .env("T", t)
        .env("PATH", "/usr/bin:/bin")
        .current_dir(sub(s(cmd, "cwd")))
        .stdin(Stdio::null())
        .status()
        .unwrap();
    assert!(started.success(), "sh could not start the case");
    let end = Instant::now() + WAIT;
    let rc = t.join("rc");
    // ponytail: a case past WAIT fails and its process keeps running; no subcommand the binary has waits.
    while !rc.is_file() && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(10));
    }
    let timeout = format!("timeout after {} s\n", WAIT.as_secs()).into_bytes();
    Run {
        after: snapshot(&r),
        stdout: as_token(&fs::read(t.join("out")).unwrap_or_default(), &r),
        stderr: as_token(&fs::read(t.join("err")).unwrap_or_default(), &r),
        exit: fs::read(&rc).unwrap_or(timeout),
    }
}

fn first_diff(name: &str, want: &[u8], got: &[u8]) -> Option<String> {
    if want == got {
        return None;
    }
    let (a, b) = (String::from_utf8_lossy(want), String::from_utf8_lossy(got));
    let (a, b): (Vec<&str>, Vec<&str>) = (a.lines().collect(), b.lines().collect());
    let n = a.len().min(b.len());
    let i = (0..n).find(|&i| a[i] != b[i]).unwrap_or(n);
    let line = |l: &[&str]| l.get(i).map_or("<end>".to_string(), |x| format!("{x:?}"));
    Some(format!(
        "{name} line {}: want {}, got {}",
        i + 1,
        line(&a),
        line(&b)
    ))
}

fn diffs(case: &Value, run: &Run) -> Vec<String> {
    let want: BTreeMap<String, Vec<u8>> = obj(case.get("after").unwrap())
        .iter()
        .map(|(k, v)| (k.clone(), bytes_and_mode(v).0))
        .collect();
    let mut out: Vec<String> = Vec::new();
    for k in want.keys().filter(|k| !run.after.contains_key(*k)) {
        out.push(format!("after/ has {k} only in the recording"));
    }
    for k in run.after.keys().filter(|k| !want.contains_key(*k)) {
        out.push(format!("after/ has {k} only in this run"));
    }
    for (k, w) in &want {
        let got = run.after.get(k);
        if let Some(d) = got.and_then(|g| first_diff(&format!("after/{k}"), w, g)) {
            out.push(d);
        }
    }
    let streams = [
        ("stdout", &run.stdout),
        ("stderr", &run.stderr),
        ("exit", &run.exit),
    ];
    for (k, got) in streams {
        if let Some(d) = first_diff(k, &bytes_and_mode(case.get(k).unwrap()).0, got) {
            out.push(d);
        }
    }
    out
}

fn subcommand(case: &Value) -> String {
    match case.get("cmd").and_then(|c| c.get("argv")) {
        Some(Value::Arr(a)) => a.get(1).and_then(Value::as_str).unwrap_or("").into(),
        _ => String::new(),
    }
}

#[test]
fn the_binary_replays_every_recorded_case_byte_for_byte() {
    replay("contract");
}

#[test]
fn the_binary_replays_every_recorded_board_case_byte_for_byte() {
    replay("board");
}

fn replay(suite: &str) {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests")
        .join(suite);
    let mut files: Vec<PathBuf> = fs::read_dir(&dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .filter(|p| p.extension().is_some_and(|x| x == "json"))
        .collect();
    files.sort();
    assert!(!files.is_empty(), "no case in {}", dir.display());
    let stamp = SystemTime::now()
        .duration_since(SystemTime::UNIX_EPOCH)
        .unwrap();
    let tmp = fs::canonicalize(std::env::temp_dir())
        .unwrap()
        .join(format!(
            "squad-{suite}-{}-{}",
            std::process::id(),
            stamp.as_nanos()
        ));
    let (mut pending, mut bad, mut same) = (Vec::new(), Vec::new(), 0);
    for f in &files {
        let name = f.file_stem().unwrap().to_string_lossy().into_owned();
        let text = fs::read_to_string(f).unwrap();
        let case = parse(&text).unwrap_or_else(|e| panic!("{name}: {e}"));
        if PENDING.contains(&subcommand(&case).as_str()) {
            pending.push(name);
            continue;
        }
        let run = run_case(&case, &tmp.join(&name), env!("CARGO_BIN_EXE_squad"));
        let d = diffs(&case, &run);
        if d.is_empty() {
            same += 1;
            println!("ok   {name}");
        } else {
            println!("FAIL {name}\n       {}", d.join("\n       "));
            bad.push(name);
        }
    }
    let _ = fs::remove_dir_all(&tmp);
    for name in &pending {
        println!("pending {name}");
    }
    println!(
        "squad {suite}: {same} replayed the same, {} differ, {} pending",
        bad.len(),
        pending.len()
    );
    assert!(bad.is_empty(), "cases that differ: {}", bad.join(", "));
    assert!(pending.is_empty(), "pending cases: {}", pending.join(", "));
}
