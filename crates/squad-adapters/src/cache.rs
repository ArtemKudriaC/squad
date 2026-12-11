use crate::{FileStore, STATE_DIR};
use squad_core::json::Value;
use squad_core::{Engine, Store};
use std::cell::RefCell;
use std::collections::HashMap;
use std::io;
use std::path::Path;
use std::rc::Rc;

type Cached<T> = Result<T, (io::ErrorKind, String)>;

fn again<T>(c: &Cached<T>) -> io::Result<()> {
    c.as_ref()
        .map(|_| ())
        .map_err(|(k, m)| io::Error::new(*k, m.clone()))
}

fn keep<T>(r: io::Result<T>) -> Cached<T> {
    r.map_err(|e| (e.kind(), e.to_string()))
}

// ponytail: read-through cache for one short-lived read command; a change by another process is not seen until it ends.
pub struct CachedStore {
    inner: FileStore,
    files: RefCell<HashMap<String, Cached<Rc<Vec<u8>>>>>,
    lists: RefCell<HashMap<String, Cached<Vec<String>>>>,
    dirs: RefCell<HashMap<String, bool>>,
}

impl CachedStore {
    pub fn new(root: impl Into<std::path::PathBuf>) -> Self {
        CachedStore {
            inner: FileStore::new(root),
            files: RefCell::default(),
            lists: RefCell::default(),
            dirs: RefCell::default(),
        }
    }

    fn changed(&self, path: &str) {
        self.files.borrow_mut().remove(path);
        self.lists.borrow_mut().clear();
        self.dirs.borrow_mut().clear();
    }
}

impl Store for CachedStore {
    type Lock = <FileStore as Store>::Lock;

    fn lock(&self, path: &str) -> io::Result<Self::Lock> {
        let l = self.inner.lock(path)?;
        self.files.borrow_mut().clear();
        self.changed(path);
        Ok(l)
    }

    fn read(&self, path: &str) -> io::Result<Vec<u8>> {
        if let Some(c) = self.files.borrow().get(path) {
            again(c)?;
            return Ok(c.as_ref().map(|b| b.to_vec()).unwrap_or_default());
        }
        let r = keep(self.inner.read(path).map(Rc::new));
        let out = again(&r).map(|()| r.as_ref().map(|b| b.to_vec()).unwrap_or_default());
        self.files.borrow_mut().insert(path.to_string(), r);
        out
    }

    fn write(&self, path: &str, bytes: &[u8]) -> io::Result<()> {
        self.changed(path);
        self.inner.write(path, bytes)
    }

    fn take(&self, path: &str) -> io::Result<Option<Vec<u8>>> {
        self.changed(path);
        self.inner.take(path)
    }

    fn is_dir(&self, path: &str) -> bool {
        if let Some(d) = self.dirs.borrow().get(path) {
            return *d;
        }
        let d = self.inner.is_dir(path);
        self.dirs.borrow_mut().insert(path.to_string(), d);
        d
    }

    fn list(&self, dir: &str) -> io::Result<Vec<String>> {
        if let Some(c) = self.lists.borrow().get(dir) {
            again(c)?;
            return Ok(c.clone().unwrap_or_default());
        }
        let r = keep(self.inner.list(dir));
        self.lists.borrow_mut().insert(dir.to_string(), r.clone());
        again(&r)?;
        Ok(r.unwrap_or_default())
    }

    fn append(&self, path: &str, add: &mut dyn FnMut(&[u8]) -> Vec<u8>) -> io::Result<()> {
        self.changed(path);
        self.inner.append(path, add)
    }
}

pub fn needs_you(root: &Path) -> io::Result<Value> {
    let engine = Engine {
        store: CachedStore::new(root.join(STATE_DIR)),
        clock: crate::SystemClock,
        yaml: crate::yaml::node,
    };
    engine.needs_you()
}
