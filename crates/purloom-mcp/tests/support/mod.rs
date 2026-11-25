use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

pub struct Directory {
    path: PathBuf,
    retain: bool,
}

impl Directory {
    pub fn new(label: &str) -> Self {
        static SERIAL: AtomicU64 = AtomicU64::new(0);
        let root = std::env::var_os("PURLOOM_MCP_EVIDENCE_DIR").map(PathBuf::from);
        let parent = root.clone().unwrap_or_else(std::env::temp_dir);
        let nonce = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let path = parent.join(format!(
            "purloom-mcp-{label}-{}-{nonce}-{}",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        ));
        let mut builder = fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            builder.mode(0o700);
        }
        builder.create(&path).unwrap();
        println!("fixture={label} evidence={}", path.display());
        Self {
            path,
            retain: root.is_some(),
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    pub fn verify_sha256(&self, name: &str, bytes: &[u8], expected: &str) {
        let path = self.path.join(name);
        fs::write(&path, bytes).unwrap();
        let result = Command::new("shasum")
            .args(["-a", "256", name])
            .current_dir(&self.path)
            .output()
            .unwrap();
        fs::write(
            path.with_file_name(format!("{name}.shasum.stdout")),
            &result.stdout,
        )
        .unwrap();
        fs::write(
            path.with_file_name(format!("{name}.shasum.stderr")),
            &result.stderr,
        )
        .unwrap();
        fs::write(
            path.with_file_name(format!("{name}.shasum.exit")),
            format!("{:?}\n", result.status.code()),
        )
        .unwrap();
        assert!(result.status.success());
        assert_eq!(
            std::str::from_utf8(&result.stdout)
                .unwrap()
                .split_whitespace()
                .next(),
            Some(expected)
        );
    }
}

impl Drop for Directory {
    fn drop(&mut self) {
        if !self.retain {
            let _ = fs::remove_dir_all(&self.path);
        }
    }
}
