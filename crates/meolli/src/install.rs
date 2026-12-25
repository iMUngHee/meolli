//! Publishes the generated skill and connects the two supported agent tools to it.

use std::error::Error;
use std::fs;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

use meolli_agent::{MANAGED_SKILL, SkillFiles, SkillSet, discord_skill};

const FILE: &str = "SKILL.md";

pub(crate) fn install() -> Result<PathBuf, Box<dyn Error>> {
    let home = crate::home()?;
    let data = std::env::var_os("XDG_DATA_HOME")
        .map(PathBuf::from)
        .filter(|path| path.is_absolute())
        .unwrap_or_else(|| home.join(".local/share"));
    let parent = data.join("meolli/skills");
    let canonical = parent.join("meolli");
    let destinations = [
        home.join(".claude/skills/meolli"),
        home.join(".agents/skills/meolli"),
    ];
    let reinstall = preflight_skill(&canonical)?;
    for path in &destinations {
        preflight_link(path, &canonical)?;
    }

    let mut skills = SkillSet::default();
    skills.add(discord_skill()?);
    fs::create_dir_all(&parent)?;
    let stage = tempfile::tempdir_in(&parent)?;
    skills.export_plan().apply(stage.path(), &mut Files)?;
    let generated = stage.path().join("meolli");
    publish(&generated, &canonical, reinstall)?;
    for path in &destinations {
        fs::create_dir_all(path.parent().expect("skill links have a parent"))?;
        ensure_link(path, &canonical)?;
    }
    Ok(canonical.join(FILE))
}

fn preflight_skill(dir: &Path) -> io::Result<bool> {
    let metadata = match fs::symlink_metadata(dir) {
        Ok(metadata) => metadata,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e),
    };
    #[cfg(windows)]
    if reparse_point(&metadata) {
        return Err(collision(dir));
    }
    if !metadata.is_dir() {
        return Err(collision(dir));
    }
    let skill = dir.join(FILE);
    if !fs::symlink_metadata(&skill).is_ok_and(|m| m.is_file())
        || !fs::read_to_string(&skill)?
            .lines()
            .any(|line| line == MANAGED_SKILL)
    {
        return Err(collision(dir));
    }
    for entry in fs::read_dir(dir)? {
        if entry?.file_name() != FILE {
            return Err(collision(dir));
        }
    }
    Ok(true)
}

fn collision(path: &Path) -> io::Error {
    io::Error::new(
        ErrorKind::AlreadyExists,
        format!("unmanaged skill path: {}", path.display()),
    )
}

#[cfg(windows)]
fn reparse_point(metadata: &fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt as _;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn preflight_link(path: &Path, canonical: &Path) -> io::Result<()> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.is_symlink() && fs::read_link(path)? == canonical => Ok(()),
        #[cfg(windows)]
        Ok(meta)
            if meta.is_dir()
                && reparse_point(&meta)
                && junction::get_target(path)? == canonical =>
        {
            Ok(())
        }
        Ok(_) => Err(collision(path)),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

fn ensure_link(path: &Path, canonical: &Path) -> io::Result<()> {
    match link_dir(canonical, path) {
        Err(e) if e.kind() == ErrorKind::AlreadyExists => preflight_link(path, canonical),
        result => result,
    }
}

#[cfg(unix)]
fn link_dir(source: &Path, target: &Path) -> io::Result<()> {
    std::os::unix::fs::symlink(source, target)
}

#[cfg(windows)]
fn link_dir(source: &Path, target: &Path) -> io::Result<()> {
    junction::create(source, target)
}

fn publish(source: &Path, target: &Path, reinstall: bool) -> io::Result<()> {
    if reinstall {
        preflight_skill(target)?;
        return fs::rename(source.join(FILE), target.join(FILE));
    }
    publish_new(source, target)
}

#[cfg(any(target_os = "linux", target_os = "macos"))]
fn publish_new(source: &Path, target: &Path) -> io::Result<()> {
    use rustix::fs::{CWD, RenameFlags, renameat_with};
    renameat_with(CWD, source, CWD, target, RenameFlags::NOREPLACE).map_err(Into::into)
}

#[cfg(windows)]
fn publish_new(source: &Path, target: &Path) -> io::Result<()> {
    // A rename can replace an empty directory created since preflight.
    fs::create_dir(target)?;
    fs::hard_link(source.join(FILE), target.join(FILE)).inspect_err(|_| {
        // Only our empty directory can be removed, never a competing install.
        let _ = fs::remove_dir(target);
    })
}

struct Files;

impl SkillFiles for Files {
    fn exists(&self, path: &Path) -> bool {
        fs::symlink_metadata(path).is_ok()
    }

    fn real_path(&self, path: &Path) -> io::Result<PathBuf> {
        fs::canonicalize(path)
    }

    fn remove(&mut self, path: &Path) -> io::Result<()> {
        if fs::symlink_metadata(path)?.is_dir() {
            fs::remove_dir_all(path)
        } else {
            fs::remove_file(path)
        }
    }

    fn create_dirs(&mut self, path: &Path) -> io::Result<()> {
        fs::create_dir_all(path)
    }

    fn write(&mut self, path: &Path, contents: &str) -> io::Result<()> {
        fs::write(path, contents)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_unmanaged_directory_created_after_preflight_survives() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staged");
        let active = dir.path().join("active");
        fs::create_dir(&staging).unwrap();
        fs::write(staging.join(FILE), MANAGED_SKILL).unwrap();
        assert!(!preflight_skill(&active).unwrap());
        fs::create_dir(&active).unwrap();
        assert!(publish(&staging, &active, false).is_err());
        assert_eq!(fs::read_dir(&active).unwrap().count(), 0);
    }

    #[test]
    fn a_failed_reinstall_leaves_the_previous_file_readable() {
        let dir = tempfile::tempdir().unwrap();
        let staging = dir.path().join("staged");
        let active = dir.path().join("active");
        fs::create_dir(&staging).unwrap();
        fs::create_dir(&active).unwrap();
        let old = format!("{MANAGED_SKILL}\nold skill");
        fs::write(active.join(FILE), &old).unwrap();
        assert!(publish(&staging, &active, true).is_err());
        assert_eq!(fs::read_to_string(active.join(FILE)).unwrap(), old);
        let new = format!("{MANAGED_SKILL}\nnew skill");
        fs::write(staging.join(FILE), &new).unwrap();
        publish(&staging, &active, true).unwrap();
        assert_eq!(fs::read_to_string(active.join(FILE)).unwrap(), new);
    }
}
