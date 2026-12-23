//! Symbolic links in the image store that point at an absolute path of another machine or container.
//!
//! EXACT (Django) makes "copies" of an image in another image set as symbolic links, and wrote the target as an absolute path of its
//! own container (`/home/app/web/images/<set>/<file>`). Seen from another container, or from the host, that path does not exist and
//! the file is "not found". Two things deal with it: `resolve` finds the file anyway (the last folder and the file name of the target,
//! looked up under the image root), and `fix` rewrites such links to relative ones, which work wherever the image store is mounted.
//! New links are made relative too (`move_image.rs`).

use std::path::{Component, Path, PathBuf};

/// The last `n` normal components of an (absolute) link target.
fn tail(target: &Path, n: usize) -> Option<PathBuf> {
    let comps: Vec<_> = target
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s),
            _ => None,
        })
        .collect();
    if comps.len() < n {
        return None;
    }
    Some(comps[comps.len() - n..].iter().collect())
}

/// Where the target of a dangling link with an absolute target is under `root`: `root/<set folder>/<file>`.
fn rebase(root: &Path, target: &Path) -> Option<PathBuf> {
    if !target.is_absolute() {
        return None;
    }
    let cand = root.join(tail(target, 2)?);
    cand.exists().then_some(cand)
}

/// `path` itself, or, if it is a symbolic link whose absolute target does not exist here, the file of that name in the same image
/// set folder of this machine's image root. Anything else is returned unchanged.
pub fn resolve(root: &Path, path: PathBuf) -> PathBuf {
    if path.exists() {
        return path;
    }
    match std::fs::read_link(&path) {
        Ok(target) => rebase(root, &target).unwrap_or(path),
        Err(_) => path,
    }
}

/// A link that was (or would be) rewritten: the link, its old target, its new (relative) target.
pub struct Fixed {
    pub link: PathBuf,
    pub old: PathBuf,
    pub new: PathBuf,
}

/// The result of `fix`: the links rewritten, and the broken links (link, target) that are not in this image store.
pub struct Report {
    pub fixed: Vec<Fixed>,
    pub missing: Vec<(PathBuf, PathBuf)>,
}

/// Looks through the image set folders under `root` for broken links with an absolute target that exist under `root` after all and
/// returns them; with `apply` the links are rewritten to relative targets (`../<set folder>/<file>`). Links that cannot be matched are
/// returned in the second list and left alone.
pub fn fix(root: &Path, apply: bool) -> std::io::Result<Report> {
    let (mut fixed, mut missing) = (vec![], vec![]);
    for set in std::fs::read_dir(root)? {
        let set = set?.path();
        if !set.is_dir() {
            continue;
        }
        let Ok(files) = std::fs::read_dir(&set) else {
            continue;
        };
        for f in files.flatten() {
            let link = f.path();
            let Ok(target) = std::fs::read_link(&link) else {
                continue;
            };
            if !target.is_absolute() || link.exists() {
                continue;
            }
            let Some(real) = rebase(root, &target) else {
                missing.push((link, target));
                continue;
            };
            let (Some(set_name), Some(file)) =
                (real.parent().and_then(|p| p.file_name()), real.file_name())
            else {
                continue;
            };
            let new: PathBuf = Path::new("..").join(set_name).join(file);
            if apply {
                #[cfg(unix)]
                {
                    std::fs::remove_file(&link)?;
                    std::os::unix::fs::symlink(&new, &link)?;
                }
            }
            fixed.push(Fixed {
                link,
                old: target,
                new,
            });
        }
    }
    Ok(Report { fixed, missing })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_link_to_a_path_of_another_container_is_found_and_made_relative() {
        let root = std::env::temp_dir().join(format!("exact-links-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("exactdb_1_902")).unwrap();
        std::fs::create_dir_all(root.join("exactdb_1_953")).unwrap();
        let real = root.join("exactdb_1_902/a seg.nrrd");
        std::fs::write(&real, b"x").unwrap();
        let link = root.join("exactdb_1_953/a seg.nrrd");
        std::os::unix::fs::symlink("/home/app/web/images/exactdb_1_902/a seg.nrrd", &link).unwrap();
        let gone = root.join("exactdb_1_953/gone.nrrd");
        std::os::unix::fs::symlink("/home/app/web/images/exactdb_1_902/gone.nrrd", &gone).unwrap();
        assert!(!link.exists());
        assert_eq!(resolve(&root, link.clone()), real);
        assert_eq!(resolve(&root, real.clone()), real);
        // what is not there stays as it is
        assert_eq!(resolve(&root, gone.clone()), gone);
        let dry = fix(&root, false).unwrap();
        assert_eq!((dry.fixed.len(), dry.missing.len()), (1, 1));
        assert!(!link.exists(), "a dry run changes nothing");
        let done = fix(&root, true).unwrap();
        assert_eq!(done.fixed[0].new, Path::new("../exactdb_1_902/a seg.nrrd"));
        assert!(link.exists());
        assert_eq!(std::fs::read(&link).unwrap(), b"x");
        let _ = std::fs::remove_dir_all(&root);
    }
}
