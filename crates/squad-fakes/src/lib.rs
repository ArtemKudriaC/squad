use squad_core::{Clock, Store};
use std::collections::BTreeMap;
use std::io;
use std::sync::Mutex;

#[derive(Default)]
pub struct MemStore {
    files: Mutex<BTreeMap<String, Vec<u8>>>,
    seen: Mutex<Vec<String>>,
}

impl MemStore {
    pub fn new() -> Self {
        Self::default()
    }

    pub fn put(&self, path: &str, bytes: impl AsRef<[u8]>) {
        let mut files = self.files.lock().unwrap();
        files.insert(path.to_string(), bytes.as_ref().to_vec());
    }

    pub fn get(&self, path: &str) -> Option<Vec<u8>> {
        self.files.lock().unwrap().get(path).cloned()
    }

    pub fn text(&self, path: &str) -> String {
        String::from_utf8_lossy(&self.get(path).unwrap_or_default()).into_owned()
    }

    pub fn opened(&self) -> Vec<String> {
        self.seen.lock().unwrap().clone()
    }

    pub fn forget(&self) {
        self.seen.lock().unwrap().clear();
    }

    fn saw(&self, path: &str) {
        self.seen.lock().unwrap().push(path.to_string());
    }
}

fn missing(path: &str) -> io::Error {
    io::Error::new(io::ErrorKind::NotFound, path.to_string())
}

impl Store for MemStore {
    type Lock = ();

    fn lock(&self, path: &str) -> io::Result<()> {
        self.saw(path);
        Ok(())
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        self.saw(path);
        self.get(path).ok_or_else(|| missing(path))
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.saw(path);
        self.put(path, bytes);
        Ok(())
    }

    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.saw(path);
        Ok(self.files.lock().unwrap().remove(path))
    }

    fn is_dir(&self, path: &str) -> bool {
        self.saw(path);
        let dir = format!("{}/", path.trim_end_matches('/'));
        self.files
            .lock()
            .unwrap()
            .keys()
            .any(|k| k.starts_with(&dir))
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        self.saw(dir);
        let dir = format!("{}/", dir.trim_end_matches('/'));
        let files = self.files.lock().unwrap();
        let mut names: Vec<String> = files
            .keys()
            .filter_map(|k| k.strip_prefix(&dir))
            .map(|rest| rest.split('/').next().unwrap_or(rest).to_string())
            .collect();
        names.dedup();
        Ok(names)
    }
}

pub struct FixedClock(pub f64);

impl Clock for FixedClock {
    fn now(&self) -> f64 {
        self.0
    }
}
