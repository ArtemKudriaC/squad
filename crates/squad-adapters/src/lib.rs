use squad_core::json::{dumps, Value};
use squad_core::{Clock, Store};
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

pub const STATE_DIR: &str = ".claude/squad";

pub struct FileStore {
    pub root: PathBuf,
}

impl FileStore {
    pub fn new(root: impl Into<PathBuf>) -> Self {
        FileStore { root: root.into() }
    }

    fn sibling(&self, path: &str, suffix: &str) -> io::Result<(PathBuf, PathBuf)> {
        let f = self.root.join(path);
        let dir = f.parent().unwrap_or(Path::new(".")).to_path_buf();
        fs::create_dir_all(&dir)?;
        let name = f.file_name().unwrap_or_default().to_string_lossy();
        let other = dir.join(format!("{name}{suffix}"));
        Ok((f, other))
    }
}

impl Store for FileStore {
    type Lock = File;

    fn lock(&self, path: &str) -> io::Result<File> {
        let (_, lock) = self.sibling(path, ".lock")?;
        let f = OpenOptions::new().append(true).create(true).open(lock)?;
        f.lock()?;
        Ok(f)
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        fs::read(self.root.join(path))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        let (f, tmp) = self.sibling(path, &format!(".{}.tmp", std::process::id()))?;
        let mut out = File::create(&tmp)?;
        out.write_all(bytes)?;
        out.sync_all()?;
        fs::rename(&tmp, &f)
    }

    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        let f = self.root.join(path);
        if !f.is_file() {
            return Ok(None);
        }
        let stem = f.file_stem().unwrap_or_default().to_string_lossy();
        let taken = f.with_file_name(format!("{stem}.taken-{}", std::process::id()));
        if fs::rename(&f, &taken).is_err() {
            return Ok(None);
        }
        match fs::read(&taken) {
            Ok(bytes) => {
                let _ = fs::remove_file(&taken);
                Ok(Some(bytes))
            }
            Err(e) => {
                let _ = fs::rename(&taken, &f);
                Err(e)
            }
        }
    }

    fn is_dir(&self, path: &str) -> bool {
        self.root.join(path).is_dir()
    }
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now(&self) -> f64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0.0, |d| d.as_secs_f64())
    }
}

pub fn lease_hook_output(p: &str, key: &str, words: &str) -> String {
    let context = format!(
        "squad: words were added to your card {STATE_DIR}/{p}/cards/{key}.md since your last step, and your \
         contract is not frozen yet: re-read the card and follow them.\n{words}"
    );
    let inner = Value::Obj(vec![
        ("hookEventName".into(), Value::str("PostToolUse")),
        ("additionalContext".into(), Value::Str(context)),
    ]);
    dumps(
        &Value::Obj(vec![("hookSpecificOutput".into(), inner)]),
        None,
    )
}
