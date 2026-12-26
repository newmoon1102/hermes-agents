//! How much disk the agent's own folders use (read only: nothing here changes or removes a file).

use std::path::Path;

const MAX_ENTRIES: u64 = 5_000_000;

/// Files and bytes under `path` (0, 0 when it does not exist). Symlinks are not followed; a folder it cannot read
/// counts as empty; after 5 million entries it stops and `truncated` is true.
pub fn dir_usage(path: &Path) -> (u64, u64, bool) {
    let (mut files, mut bytes, mut seen) = (0u64, 0u64, 0u64);
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.flatten() {
            seen += 1;
            if seen > MAX_ENTRIES {
                return (files, bytes, true);
            }
            let Ok(ft) = e.file_type() else { continue };
            if ft.is_symlink() {
                continue;
            }
            if ft.is_dir() {
                stack.push(e.path());
            } else if ft.is_file() {
                files += 1;
                bytes += e.metadata().map(|m| m.len()).unwrap_or(0);
            }
        }
    }
    (files, bytes, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn counts_files_and_bytes_in_nested_folders_and_ignores_missing_ones() {
        let t = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(t.path().join("a/b")).unwrap();
        std::fs::write(t.path().join("a/x.json"), vec![0u8; 1000]).unwrap();
        std::fs::write(t.path().join("a/b/y.json"), vec![0u8; 24]).unwrap();
        assert_eq!(dir_usage(t.path()), (2, 1024, false));
        assert_eq!(dir_usage(&t.path().join("none")), (0, 0, false));
    }
}
