use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;

pub struct Redact;

impl Redact {
    pub fn line(line: &str, secrets: &[&str]) -> String {
        let mut text = line.to_string();
        for secret in secrets {
            if !secret.is_empty() {
                text = text.replace(secret, "***");
            }
        }
        prw_core::redact::Redact::redact(&text)
    }

    pub fn copy(from: impl Read, to: &Path, secrets: &[String]) {
        let Ok(mut file) = OpenOptions::new().create(true).append(true).open(to) else {
            return;
        };
        let refs: Vec<&str> = secrets.iter().map(String::as_str).collect();
        let mut lines = BufReader::new(from);
        let mut raw = Vec::new();
        while lines.read_until(b'\n', &mut raw).is_ok_and(|read| read > 0) {
            let text = String::from_utf8_lossy(&raw).into_owned();
            if let Err(err) = file.write_all(Self::line(&text, &refs).as_bytes()) {
                eprintln!("redact: could not write redacted line: {err}");
                break;
            }
            raw.clear();
        }
    }
}
