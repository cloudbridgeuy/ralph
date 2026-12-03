use std::ffi::OsStr;
use std::path::{Path, PathBuf};

pub fn find_in(name: &str, path: &OsStr, is_executable: impl Fn(&Path) -> bool) -> Option<PathBuf> {
    std::env::split_paths(path)
        .map(|dir| dir.join(name))
        .find(|candidate| is_executable(candidate))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn find_in_returns_the_first_executable_in_path_order() {
        let path = OsStr::new("/missing:/second:/third");
        let found = find_in("sh", path, |candidate| {
            candidate == Path::new("/second/sh") || candidate == Path::new("/third/sh")
        });
        assert_eq!(found, Some(PathBuf::from("/second/sh")));
    }

    #[test]
    fn find_in_is_none_when_no_candidate_is_executable() {
        assert_eq!(find_in("sh", OsStr::new("/a:/b"), |_| false), None);
    }
}
