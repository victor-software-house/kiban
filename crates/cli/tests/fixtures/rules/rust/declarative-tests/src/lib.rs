use std::fs;
use std::path::Path;

pub fn write_production_file(path: &Path) -> std::io::Result<()> {
    fs::create_dir_all(path)?;
    std::fs::write(path.join("out.txt"), "ok")
}

#[cfg(test)]
mod tests {
    use std::fs;

    #[test]
    fn inline_imperative_fs() {
        let _ = std::fs::write("a", "b");
        let _ = fs::create_dir("d");
        let _ = std::fs::create_dir_all("e/f");
        let _ = tempfile::TempDir::new();
        let _ = tempfile::tempdir();
    }

    fn helper_with_many_contains(out: &str) {
        assert!(out.contains("a"));
        assert!(out.contains("b"));
        assert!(out.contains("c"));
    }
}
