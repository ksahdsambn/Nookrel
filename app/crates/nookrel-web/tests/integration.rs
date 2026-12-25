#![recursion_limit = "256"]
//! Unified integration test binary for `nookrel-web` (consolidating 119 test suites).

pub mod test_support {
    use std::ops::Deref;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::{Duration, SystemTime, UNIX_EPOCH};

    static COUNTER: AtomicU64 = AtomicU64::new(1);

    /// RAII temporary directory guard that automatically cleans up its directory on drop
    /// (including on test panic) and derefs to `Path` for drop-in ergonomics.
    #[derive(Debug)]
    pub struct TempDirGuard(pub PathBuf);

    impl TempDirGuard {
        #[allow(dead_code)]
        pub fn new(prefix: &str) -> Self {
            let seq = COUNTER.fetch_add(1, Ordering::Relaxed);
            let nanos = SystemTime::now()
                .duration_since(UNIX_EPOCH)
                .map(|d| d.as_nanos())
                .unwrap_or(0);
            let dir = std::env::temp_dir().join(format!(
                "nookrel-{prefix}-{}-{nanos}-{seq}",
                std::process::id()
            ));
            std::fs::create_dir_all(&dir).expect("create test temp dir");
            Self(dir)
        }

        pub fn from_existing(path: PathBuf) -> Self {
            Self(path)
        }
    }

    impl Deref for TempDirGuard {
        type Target = Path;
        fn deref(&self) -> &Self::Target {
            &self.0
        }
    }

    impl AsRef<Path> for TempDirGuard {
        fn as_ref(&self) -> &Path {
            &self.0
        }
    }

    impl Drop for TempDirGuard {
        fn drop(&mut self) {
            if std::fs::remove_dir_all(&self.0).is_err() {
                std::thread::sleep(Duration::from_millis(15));
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
    }
}

mod suites;
