//! Accepted filters only. Never save partial edits, live data or credentials.
#[cfg(unix)]
use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt};
use std::{
    collections::VecDeque,
    env,
    fs::{self, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
};

const LIMIT: usize = 100;
const MAX_QUERY: usize = 4096;
const MAX_FILE: u64 = (LIMIT * (MAX_QUERY + 1)) as u64;

#[derive(Default)]
pub struct History {
    entries: VecDeque<String>,
    file: Option<PathBuf>,
    pending: VecDeque<String>,
}

fn state_dir(xdg: Option<PathBuf>, home: Option<PathBuf>) -> Option<PathBuf> {
    xdg.filter(|p| p.is_absolute())
        .or_else(|| {
            home.filter(|p| p.is_absolute())
                .map(|p| p.join(".local/state"))
        })
        .map(|p| p.join("iristop"))
}

fn valid(query: &str) -> bool {
    query.len() <= MAX_QUERY && !query.trim().is_empty() && !query.chars().any(char::is_control)
}

impl History {
    pub fn load(demo: bool) -> Self {
        let path = |name| env::var_os(name).map(PathBuf::from);
        let Some(dir) = state_dir(path("XDG_STATE_HOME"), path("HOME")) else {
            return Self::default();
        };
        let name = if demo {
            "demo_search_history"
        } else {
            "search_history"
        };
        Self::open(dir.join(name))
    }

    fn open(file: PathBuf) -> Self {
        let entries = Self::read(&file).unwrap_or_default();
        Self {
            entries,
            file: Some(file),
            pending: VecDeque::new(),
        }
    }

    fn read(path: &Path) -> io::Result<VecDeque<String>> {
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        options.custom_flags(
            (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32,
        );
        let file = match options.open(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(VecDeque::new()),
            other => other?,
        };
        if !file.metadata()?.is_file() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let mut data = String::new();
        file.take(MAX_FILE + 1).read_to_string(&mut data)?;
        if data.len() as u64 > MAX_FILE {
            return Err(io::ErrorKind::InvalidData.into());
        }
        Ok(data
            .lines()
            .filter(|q| valid(q))
            .take(LIMIT)
            .map(String::from)
            .collect())
    }

    pub fn get(&self, index: usize) -> Option<&str> {
        self.entries.get(index).map(String::as_str)
    }

    fn push(entries: &mut VecDeque<String>, query: &str) {
        entries.retain(|q| q != query);
        entries.push_front(query.into());
        entries.truncate(LIMIT);
    }

    pub fn record(&mut self, query: &str) -> io::Result<()> {
        if !valid(query) {
            return Ok(());
        }
        Self::push(&mut self.entries, query);
        if let Some(path) = &self.file {
            // Keep unsaved queries in memory and retry the batch on the next Enter.
            Self::push(&mut self.pending, query);
            self.entries = Self::save(path, &self.pending)?;
            self.pending.clear();
        }
        Ok(())
    }

    #[cfg(unix)]
    fn lock(dir: &Path) -> io::Result<fs::File> {
        use rustix::fs::{FlockOperation::NonBlockingLockExclusive, flock};
        let file = fs::File::open(dir)?;
        for _ in 0..5 {
            match flock(&file, NonBlockingLockExclusive) {
                Ok(()) => return Ok(file),
                Err(rustix::io::Errno::WOULDBLOCK) => {
                    std::thread::sleep(std::time::Duration::from_millis(5))
                }
                Err(e) => return Err(e.into()),
            }
        }
        flock(&file, NonBlockingLockExclusive)?;
        Ok(file)
    }

    fn save(path: &Path, pending: &VecDeque<String>) -> io::Result<VecDeque<String>> {
        let dir = path.parent().unwrap();
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        builder.mode(0o700);
        builder.recursive(true).create(dir)?;

        // Lock the directory because rename replaces the history inode.
        #[cfg(unix)]
        let _lock = Self::lock(dir)?;
        let mut entries = Self::read(path)?;
        for query in pending.iter().rev() {
            Self::push(&mut entries, query);
        }
        let tmp = path.with_extension(format!("{}.tmp", std::process::id()));
        // A crashed session can leave its private temporary file behind.
        #[cfg(unix)]
        if let Err(e) = fs::remove_file(&tmp)
            && e.kind() != io::ErrorKind::NotFound
        {
            return Err(e);
        }
        let mut opts = OpenOptions::new();
        #[cfg(unix)]
        opts.mode(0o600);
        let mut file = opts.write(true).create_new(true).open(&tmp)?;
        let result = (|| {
            for entry in &entries {
                writeln!(file, "{entry}")?;
            }
            fs::rename(&tmp, path)
        })();
        if result.is_err() {
            let _ = fs::remove_file(tmp);
        }
        result?;
        Ok(entries)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn xdg_state_paths_must_be_absolute() {
        let home = Some(PathBuf::from("/test"));
        for xdg in [None, Some("".into()), Some("relative".into())] {
            assert_eq!(
                state_dir(xdg, home.clone()).unwrap(),
                Path::new("/test/.local/state/iristop")
            );
        }
        assert_eq!(
            state_dir(Some("/state".into()), None).unwrap(),
            Path::new("/state/iristop")
        );
        assert!(state_dir(None, None).is_none());
    }

    #[test]
    fn bound_history_and_ignore_blank_or_multiline_queries() {
        let mut h = History::default();
        for i in 0..LIMIT + 1 {
            h.record(&i.to_string()).unwrap();
        }
        for q in ["  ", "first\nsecond", "a\r", &"a".repeat(MAX_QUERY + 1)] {
            h.record(q).unwrap();
        }
        h.record("1").unwrap();
        assert_eq!(h.get(0), Some("1"));
        assert_eq!(h.get(1), Some("100"));
        assert_eq!(h.get(LIMIT - 1), Some("2"));
        assert_eq!(h.get(LIMIT), None);
    }

    #[test]
    fn independent_sessions_merge_and_fall_back_if_unwritable() {
        let dir = env::temp_dir().join(format!(
            "iristop-history-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        fs::create_dir(&dir).unwrap();
        let path = dir.join("iristop/search_history");
        let mut a = History::open(path.clone());
        let mut b = History::open(path.clone());
        assert!(!path.exists());
        a.record("user:!^(ada|kai)$").unwrap();
        b.record("界").unwrap();
        a.record("user:!^(ada|kai)$").unwrap();
        let read = History::open(path.clone());
        assert_eq!(read.get(0), Some("user:!^(ada|kai)$"));
        assert_eq!(read.get(1), Some("界"));
        assert_eq!(read.get(2), None);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        #[cfg(unix)]
        {
            let lock = History::lock(path.parent().unwrap()).unwrap();
            assert_eq!(
                a.record("missed").unwrap_err().kind(),
                io::ErrorKind::WouldBlock
            );
            assert_eq!(a.get(0), Some("missed"));
            drop(lock);
            b.record("other").unwrap();
            fs::write(
                path.with_extension(format!("{}.tmp", std::process::id())),
                "interrupted",
            )
            .unwrap();
            a.record("later").unwrap();
            let saved = History::open(path.clone());
            assert_eq!(saved.get(0), Some("later"));
            assert_eq!(saved.get(1), Some("missed"));
            assert_eq!(saved.get(2), Some("other"));
        }
        let mut broken = History::open(path.join("child"));
        assert!(broken.record("abc").is_err());
        assert_eq!(broken.get(0), Some("abc"));
        fs::remove_dir_all(dir).unwrap();
    }
}
