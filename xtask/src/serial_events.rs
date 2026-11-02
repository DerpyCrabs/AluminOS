use std::{fs::File, io::{self, Read, Write}, path::{Path, PathBuf}, time::Instant};
use serde_json::json;

/// Host receipt times, not guest timestamps. Raw serial.log remains authoritative.
/// Read appended bytes only; cap each pump so a noisy guest cannot starve QMP.
pub struct SerialEvents {
    source: PathBuf,
    input: Option<File>,
    output: File,
    pending: Vec<u8>,
    started: Instant,
}
impl SerialEvents {
    pub fn new(source: &Path, output: &Path) -> io::Result<Self> {
        Ok(Self { source: source.into(), input: None,
            output: File::create(output)?,
            pending: Vec::new(), started: Instant::now() })
    }
    pub fn pump(&mut self) -> io::Result<usize> {
        if self.input.is_none() {
            match File::open(&self.source) {
                Ok(file) => self.input = Some(file),
                Err(error) if error.kind() == io::ErrorKind::NotFound => return Ok(0),
                Err(error) => return Err(error),
            }
        }
        let mut bytes = [0; 65536];
        let count = self.input.as_mut().unwrap().read(&mut bytes)?;
        self.pending.extend_from_slice(&bytes[..count]);
        while let Some(end) = self.pending.iter().position(|&byte| byte == b'\n') {
            let line: Vec<_> = self.pending.drain(..=end).collect();
            self.line(&line, false)?;
        }
        if self.pending.len() >= 65536 {
            let fragment = std::mem::take(&mut self.pending);
            self.line(&fragment, true)?;
        }
        Ok(count)
    }
    fn line(&mut self, bytes: &[u8], partial: bool) -> io::Result<()> {
        let text = String::from_utf8_lossy(bytes);
        writeln!(self.output, "{}", json!({"host_elapsed_seconds": self.started.elapsed().as_secs_f64(),
            "line": text.trim_end_matches(['\r', '\n']), "partial": partial}))
    }
    pub fn finish(&mut self) -> io::Result<()> {
        while self.pump()? != 0 {}
        if !self.pending.is_empty() {
            let fragment = std::mem::take(&mut self.pending);
            self.line(&fragment, true)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn appended_split_lines_and_final_fragment_are_preserved_once() {
        let root = std::env::temp_dir().join(format!("aluminos-serial-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        let source = root.join("serial.log");
        let output = root.join("serial-events.jsonl");
        let mut observer = SerialEvents::new(&source, &output).unwrap();
        assert_eq!(observer.pump().unwrap(), 0);
        let mut writer = File::create(&source).unwrap();
        writer.write_all(b"boot\r\nAluminOS: TEST ").unwrap();
        observer.pump().unwrap();
        writer.write_all(b"PASS\nlast").unwrap();
        observer.pump().unwrap();
        observer.finish().unwrap();
        let rows: Vec<serde_json::Value> = std::fs::read_to_string(&output).unwrap().lines()
            .map(|line| serde_json::from_str(line).unwrap()).collect();
        assert_eq!(rows.len(), 3);
        assert_eq!(rows[0]["line"], "boot");
        assert_eq!(rows[1]["line"], "AluminOS: TEST PASS");
        assert_eq!(rows[2]["line"], "last");
        assert_eq!(rows[2]["partial"], true);
        assert!(rows.windows(2).all(|p| p[0]["host_elapsed_seconds"].as_f64() <= p[1]["host_elapsed_seconds"].as_f64()));
        std::fs::remove_dir_all(root).unwrap();
    }
}
