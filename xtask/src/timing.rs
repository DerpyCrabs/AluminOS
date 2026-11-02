use std::{fs, io, path::{Path, PathBuf}, time::Instant};
use serde_json::{json, Value};

/// Sequential host phases measured on one monotonic clock. Each checkpoint is
/// persisted immediately, so completed phases survive a later failed check.
pub struct Timings {
    path: PathBuf,
    started: Instant,
    previous: Instant,
    phases: Vec<Value>,
}

impl Timings {
    pub fn new(path: &Path) -> Self {
        let now = Instant::now();
        Self { path: path.into(), started: now, previous: now, phases: Vec::new() }
    }

    pub fn finish(&mut self, phase: &str) -> io::Result<()> {
        let now = Instant::now();
        self.phases.push(json!({
            "phase": phase,
            "seconds": now.duration_since(self.previous).as_secs_f64(),
            "elapsed_seconds": now.duration_since(self.started).as_secs_f64(),
        }));
        self.previous = now;
        fs::write(&self.path, serde_json::to_vec_pretty(&json!({"version": 1, "phases": self.phases}))?)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn checkpoints_preserve_order_and_account_for_total_time() {
        let path = std::env::temp_dir().join(format!("aluminos-timing-{}.json", std::process::id()));
        let mut timing = Timings::new(&path);
        timing.finish("prepare").unwrap();
        let first: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        assert_eq!(first["phases"].as_array().unwrap().len(), 1);
        timing.finish("guest").unwrap();
        let data: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
        let phases = data["phases"].as_array().unwrap();
        assert_eq!(phases[0]["phase"], "prepare");
        assert_eq!(phases[1]["phase"], "guest");
        let sum: f64 = phases.iter().map(|p| p["seconds"].as_f64().unwrap()).sum();
        assert!((sum - phases[1]["elapsed_seconds"].as_f64().unwrap()).abs() < 1e-9);
        fs::remove_file(path).unwrap();
    }
}
