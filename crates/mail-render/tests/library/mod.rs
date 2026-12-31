//! Reads `samples/sorting`.

use std::fs;
use std::path::Path;

pub const KINDS: [&str; 3] = ["transaction", "promotion", "other"];
pub const SETS: [&str; 2] = ["tuning", "holdout"];

pub struct Sample {
    pub kind: &'static str,
    pub set: &'static str,
    /// Relative to the library, with `/` on every system.
    pub path: String,
    /// `zh-tricky-cart-01`
    pub name: String,
    pub raw: Vec<u8>,
}

impl Sample {
    pub fn language(&self) -> &str {
        self.name.split('-').next().unwrap()
    }
}

pub fn samples() -> Vec<Sample> {
    let library = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/samples/sorting");
    let mut samples = Vec::new();
    for kind in KINDS {
        for set in SETS {
            for entry in fs::read_dir(library.join(kind).join(set)).unwrap() {
                let file = entry.unwrap().path();
                let filename = file.file_name().unwrap().to_str().unwrap();
                let path = format!("{kind}/{set}/{filename}");
                let name = filename.strip_suffix(".eml");
                let name = name.unwrap_or_else(|| panic!("{path} is not an .eml file"));
                samples.push(Sample {
                    kind,
                    set,
                    name: name.to_owned(),
                    raw: fs::read(&file).unwrap(),
                    path,
                });
            }
        }
    }
    samples
}
