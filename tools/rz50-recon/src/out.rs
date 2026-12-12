//! Console output mirrored to a session log under `recon-out/`.

use std::fs::{self, File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use anyhow::Result;
use chrono::Local;

pub struct Out {
    dir: PathBuf,
    log: Mutex<File>,
    started: String,
}

impl Out {
    pub fn new(dir: &Path) -> Result<Self> {
        fs::create_dir_all(dir)?;
        let started = Local::now().format("%Y-%m-%d %H:%M:%S").to_string();
        let log = OpenOptions::new()
            .create(true)
            .append(true)
            .open(dir.join("session.log"))?;
        let out = Self {
            dir: dir.to_owned(),
            log: Mutex::new(log),
            started,
        };
        let args: Vec<String> = std::env::args().skip(1).collect();
        out.log_only(&format!(
            "\n=== {} rz50-recon {}",
            out.started,
            args.join(" ")
        ));
        Ok(out)
    }

    pub fn started(&self) -> &str {
        &self.started
    }

    pub fn now() -> String {
        Local::now().format("%H:%M:%S%.3f").to_string()
    }

    pub fn line(&self, text: &str) {
        println!("{text}");
        self.log_only(text);
    }

    pub fn section(&self, title: &str) {
        self.line(&format!("\n--- {title} ---"));
    }

    pub fn log_only(&self, text: &str) {
        if let Ok(mut f) = self.log.lock() {
            let _ = writeln!(f, "{text}");
        }
    }

    pub fn append(&self, name: &str, content: &str) -> Result<PathBuf> {
        let path = self.dir.join(name);
        let mut f = OpenOptions::new().create(true).append(true).open(&path)?;
        f.write_all(content.as_bytes())?;
        Ok(path)
    }

    pub fn write(&self, name: &str, content: &str) -> Result<PathBuf> {
        let path = self.dir.join(name);
        fs::write(&path, content)?;
        Ok(path)
    }
}
