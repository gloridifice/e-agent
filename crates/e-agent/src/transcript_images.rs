use std::path::Path;

use e_tui::runtime::terminal::MAX_IMAGE_SOURCE_BYTES;

pub(super) fn load(workspace: &str, target: &str, markdown: bool) -> Option<Vec<u8>> {
    let target = if markdown {
        let path = target.split(['#', '?']).next()?;
        percent_encoding::percent_decode_str(path)
            .decode_utf8()
            .ok()?
    } else {
        target.into()
    };
    e_runtime::transcript_image::load(Path::new(workspace), &target, MAX_IMAGE_SOURCE_BYTES)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn transcript_images_load_ordinary_local_files_outside_workspace() {
        let root = tempfile::tempdir().unwrap();
        let workspace = root.path().join("workspace");
        fs::create_dir(&workspace).unwrap();
        fs::write(workspace.join("shot #1.png"), b"contained").unwrap();
        let outside = root.path().join("outside.png");
        fs::write(&outside, b"outside").unwrap();
        let scope = workspace.to_str().unwrap();
        assert_eq!(
            load(scope, "shot%20%231.png", true).as_deref(),
            Some(b"contained".as_slice())
        );
        assert_eq!(
            load(scope, "shot #1.png", false).as_deref(),
            Some(b"contained".as_slice())
        );
        assert_eq!(
            load(scope, "%2e%2e/outside.png", true).as_deref(),
            Some(b"outside".as_slice())
        );
        for markdown in [true, false] {
            assert_eq!(
                load(scope, outside.to_str().unwrap(), markdown).as_deref(),
                Some(b"outside".as_slice())
            );
        }
        assert!(load(scope, "%2f%2fnetwork.invalid/image.png", true).is_none());
        assert!(load(scope, "https://example.invalid/image.png", true).is_none());
        assert!(load(scope, scope, false).is_none());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(&outside, workspace.join("linked.png")).unwrap();
            assert_eq!(
                load(scope, "linked.png", true).as_deref(),
                Some(b"outside".as_slice())
            );
        }
    }
}
