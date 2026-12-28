//! The files a recording writes: free names, a rename that never replaces a file, free disk
//! space, the hidden working files an export writes before it takes its final name, and an
//! export that takes the recording's place.

use std::collections::hash_map::RandomState;
use std::hash::BuildHasher;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

/// Below this much free space a recording does not start, and a running one stops while the
/// file can still be finished.
pub const LOW_DISK_BYTES: u64 = 512 * 1024 * 1024;

/// `dir/stem.ext`, or `dir/stem 2.ext`, `dir/stem 3.ext` … for the first name no file has.
pub fn free_path(dir: &Path, stem: &str, ext: &str) -> PathBuf {
    free_path_with_sidecar(dir, stem, ext, None)
}

fn free_path_with_sidecar(dir: &Path, stem: &str, ext: &str, sidecar: Option<&str>) -> PathBuf {
    let free = |p: &PathBuf| !exists(p) && sidecar.is_none_or(|s| !exists(&p.with_extension(s)));
    let first = dir.join(format!("{stem}.{ext}"));
    if free(&first) {
        return first;
    }
    (2..).map(|n| dir.join(format!("{stem} {n}.{ext}"))).find(free).unwrap_or(first)
}

fn exists(path: &Path) -> bool {
    path.symlink_metadata().is_ok()
}

/// Marks the working files as Glimpsfy's own, for [`remove_stale_parts`].
const PART_MARK: &str = ".glimpsfy-";

/// A random number drawn once per run, which names the run's working files. A process id would
/// not do: after a crash a new run can get the same one back and meet the old run's files.
fn run_nonce() -> u64 {
    static NONCE: OnceLock<u64> = OnceLock::new();
    *NONCE.get_or_init(|| RandomState::new().hash_one(std::process::id()))
}

/// A hidden working path next to `final_path`, which an export writes first; the dot keeps it
/// out of Finder and the `.part` tells a person what it is if they see it. Every call names a
/// new file, so one an earlier run left behind is never in the way.
pub fn part_path(final_path: &Path, job: &str) -> PathBuf {
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let dir = final_path.parent().unwrap_or(Path::new("."));
    let name = final_path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let n = NEXT.fetch_add(1, Ordering::Relaxed);
    dir.join(format!(".{name}.{job}{PART_MARK}{:016x}-{n}.part", run_nonce()))
}

/// Removes the working files in `dir` that a run which died left behind and nothing has written
/// to for `age`. Only the names [`part_path`] makes are touched, and those with the `.sb-…` that
/// macOS' MP4 writer adds to the file it holds the data in until it is finished.
pub fn remove_stale_parts(dir: &Path, age: Duration) {
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let part = match name.rsplit_once(".sb-") {
            Some((part, tail)) if tail.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') => part,
            _ => &name,
        };
        let Some((prefix, run)) =
            part.strip_prefix('.').and_then(|n| n.strip_suffix(".part")).and_then(|n| n.rsplit_once(PART_MARK))
        else {
            continue;
        };
        let Some((file, job)) = prefix.rsplit_once('.') else { continue };
        let Some((nonce, n)) = run.split_once('-') else { continue };
        let (Ok(nonce), Ok(n)) = (u64::from_str_radix(nonce, 16), n.parse::<u64>()) else { continue };
        if file.is_empty() || job.is_empty() || nonce == run_nonce() || run != format!("{nonce:016x}-{n}") {
            continue;
        }
        let stale = entry.metadata().ok().filter(|m| m.is_file()).and_then(|m| m.modified().ok());
        if stale.and_then(|t| t.elapsed().ok()).is_some_and(|idle| idle >= age) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

/// Moves `from` to `to` only if no file has the name `to`; refuses with `AlreadyExists`
/// otherwise. The check and the move are one step, so a file created in between is not
/// replaced either.
pub fn rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    if exclusive_rename(from, to)? {
        return Ok(());
    }
    link_then_unlink(from, to)
}

/// The system's own rename that refuses an existing name. `Ok(false)` says the file system does
/// not offer it (network shares, FAT), and the caller falls back to a hard link, which also
/// refuses an existing name.
#[cfg(target_os = "macos")]
fn exclusive_rename(from: &Path, to: &Path) -> io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from_c = CString::new(from.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let to_c = CString::new(to.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both are valid NUL-terminated paths for the duration of the call.
    let rc = unsafe { libc::renamex_np(from_c.as_ptr(), to_c.as_ptr(), libc::RENAME_EXCL) };
    if rc == 0 {
        return Ok(true);
    }
    let err = io::Error::last_os_error();
    if matches!(err.raw_os_error(), Some(libc::ENOTSUP) | Some(libc::EINVAL)) {
        Ok(false)
    } else {
        Err(err)
    }
}

/// `renameat2(RENAME_NOREPLACE)`, through the system call itself, so it works with a C library
/// older than the call's wrapper (glibc 2.28). File systems and kernels without it (before 3.15,
/// some network and FUSE file systems) answer `EINVAL`, `ENOSYS` or `EOPNOTSUPP`, and the hard
/// link takes over.
#[cfg(target_os = "linux")]
fn exclusive_rename(from: &Path, to: &Path) -> io::Result<bool> {
    use std::ffi::CString;
    use std::os::unix::ffi::OsStrExt;
    let from_c = CString::new(from.as_os_str().as_bytes()).map_err(io::Error::other)?;
    let to_c = CString::new(to.as_os_str().as_bytes()).map_err(io::Error::other)?;
    // SAFETY: both are valid NUL-terminated paths for the duration of the call, and the
    // arguments are the ones `renameat2(2)` takes.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_renameat2,
            libc::AT_FDCWD,
            from_c.as_ptr(),
            libc::AT_FDCWD,
            to_c.as_ptr(),
            libc::RENAME_NOREPLACE,
        )
    };
    if rc == 0 {
        return Ok(true);
    }
    // `EEXIST` already reads as `ErrorKind::AlreadyExists`.
    let err = io::Error::last_os_error();
    if matches!(err.raw_os_error(), Some(libc::EINVAL) | Some(libc::ENOSYS) | Some(libc::EOPNOTSUPP)) {
        Ok(false)
    } else {
        Err(err)
    }
}

/// `MoveFileExW` without `MOVEFILE_REPLACE_EXISTING`: the file system refuses an existing name in
/// the same step as the move. A file system or a volume that cannot move the file there answers
/// with an error that hands over to the hard link.
#[cfg(target_os = "windows")]
fn exclusive_rename(from: &Path, to: &Path) -> io::Result<bool> {
    use windows::core::PCWSTR;
    use windows::Win32::Foundation::{
        ERROR_ALREADY_EXISTS, ERROR_CALL_NOT_IMPLEMENTED, ERROR_FILE_EXISTS, ERROR_INVALID_FUNCTION,
        ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED,
    };
    use windows::Win32::Storage::FileSystem::{MoveFileExW, MOVE_FILE_FLAGS};
    let (from_w, to_w) = (wide_path(from), wide_path(to));
    // SAFETY: both are NUL-terminated UTF-16 paths that outlive the call, and no flag lets the
    // move replace a file.
    let Err(error) = (unsafe { MoveFileExW(PCWSTR(from_w.as_ptr()), PCWSTR(to_w.as_ptr()), MOVE_FILE_FLAGS(0)) })
    else {
        return Ok(true);
    };
    let code = win32_code(&error);
    if code == Some(ERROR_ALREADY_EXISTS.0) || code == Some(ERROR_FILE_EXISTS.0) {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, format!("{} exists already", to.display())));
    }
    let unsupported = [ERROR_NOT_SAME_DEVICE, ERROR_NOT_SUPPORTED, ERROR_INVALID_FUNCTION, ERROR_CALL_NOT_IMPLEMENTED];
    if unsupported.iter().any(|e| code == Some(e.0)) {
        return Ok(false);
    }
    Err(win32_io(&error))
}

/// `path` as a NUL-terminated UTF-16 string.
#[cfg(target_os = "windows")]
fn wide_path(path: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    path.as_os_str().encode_wide().chain(std::iter::once(0)).collect()
}

/// The Win32 error code behind a failed call; the bindings report it as `HRESULT_FROM_WIN32`.
#[cfg(target_os = "windows")]
fn win32_code(error: &windows::core::Error) -> Option<u32> {
    let hresult = error.code().0 as u32;
    (hresult & 0xFFFF_0000 == 0x8007_0000).then_some(hresult & 0xFFFF)
}

#[cfg(target_os = "windows")]
fn win32_io(error: &windows::core::Error) -> io::Error {
    match win32_code(error) {
        Some(code) => io::Error::from_raw_os_error(code as i32),
        None => io::Error::other(error.message()),
    }
}

fn link_then_unlink(from: &Path, to: &Path) -> io::Result<()> {
    match std::fs::hard_link(from, to) {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(e),
        Err(_) => {
            // No hard links here either (FAT): create the name exclusively, then copy into it.
            let mut input = std::fs::File::open(from)?;
            let mut out = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
            if let Err(e) = io::copy(&mut input, &mut out).and_then(|_| out.sync_all()) {
                drop(out);
                let _ = std::fs::remove_file(to);
                return Err(e);
            }
            std::fs::remove_file(from)
        }
    }
}

/// Moves `from` to the first free name based on `wanted`, never replacing a file, and returns
/// the name it took.
pub fn place_without_replacing(from: &Path, wanted: &Path) -> io::Result<PathBuf> {
    place_with_sidecar(from, wanted, None)
}

/// Choose a stem free for both files so the player cannot pick up another export's subtitles.
pub(crate) fn place_with_sidecar(from: &Path, wanted: &Path, sidecar: Option<&str>) -> io::Result<PathBuf> {
    let dir = wanted.parent().unwrap_or(Path::new("."));
    let stem = wanted.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "Recording".into());
    let ext = wanted.extension().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    for _ in 0..32 {
        let target = free_path_with_sidecar(dir, &stem, &ext, sidecar);
        match rename_no_replace(from, &target) {
            Ok(()) => return Ok(target),
            // Someone took the name between the check and the move; try the next one.
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free file name was found"))
}

/// The free bytes on the volume that holds `path` (or its nearest existing parent).
pub fn free_bytes(path: &Path) -> io::Result<u64> {
    let mut probe = path;
    while !probe.exists() {
        probe = probe.parent().ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no existing folder"))?;
    }
    // Linux counts the free blocks in fragments (`f_frsize`), which `statvfs` reports; its
    // `statfs` block size is only the preferred transfer size, which differs on some file systems.
    #[cfg(target_os = "linux")]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(probe.as_os_str().as_bytes()).map_err(io::Error::other)?;
        // SAFETY: `stat` is plain old data and is fully written by a successful call.
        let mut stat: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid path and `stat` a valid out pointer.
        if unsafe { libc::statvfs(c.as_ptr(), &mut stat) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok((stat.f_bavail as u64).saturating_mul(stat.f_frsize as u64))
    }
    #[cfg(all(unix, not(target_os = "linux")))]
    {
        use std::ffi::CString;
        use std::os::unix::ffi::OsStrExt;
        let c = CString::new(probe.as_os_str().as_bytes()).map_err(io::Error::other)?;
        // SAFETY: `stat` is plain old data and is fully written by a successful call.
        let mut stat: libc::statfs = unsafe { std::mem::zeroed() };
        // SAFETY: `c` is a valid path and `stat` a valid out pointer.
        if unsafe { libc::statfs(c.as_ptr(), &mut stat) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(stat.f_bavail as u64 * stat.f_bsize as u64)
    }
    // The bytes this user may still write: quotas count, as they do for the recording.
    #[cfg(target_os = "windows")]
    {
        use windows::core::PCWSTR;
        use windows::Win32::Storage::FileSystem::GetDiskFreeSpaceExW;
        // The call takes a folder; a file's own folder is on the same volume.
        let folder = if probe.is_dir() { probe } else { probe.parent().unwrap_or(probe) };
        let folder = if folder.as_os_str().is_empty() { Path::new(".") } else { folder };
        let wide = wide_path(folder);
        let mut available = 0u64;
        // SAFETY: the path is NUL-terminated and outlives the call, which writes one u64.
        unsafe { GetDiskFreeSpaceExW(PCWSTR(wide.as_ptr()), Some(&mut available as *mut u64), None, None) }
            .map_err(|e| win32_io(&e))?;
        Ok(available)
    }
    #[cfg(not(any(unix, target_os = "windows")))]
    {
        Ok(u64::MAX)
    }
}

/// Whether two paths name the same folder, also when one of them goes through a link.
pub fn same_folder(a: &Path, b: &Path) -> bool {
    a == b || matches!((std::fs::canonicalize(a), std::fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b)
}

/// Where an export that took a recording's place ended up.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Replaced {
    pub path: PathBuf,
    pub captions_path: Option<PathBuf>,
}

/// Lets a finished `export` take the place of the `original` recording it was made from. The
/// recording goes to the Trash first, while the export is already complete on disk, so the user
/// never has neither file. Then the export takes the recording's name (and its subtitles the
/// matching one), when the two share a folder and the name is still free; a file that took the
/// name in between is never replaced, and the export keeps its own name instead. When the Trash
/// refuses, nothing changed and both files stay.
pub fn replace_original(
    original: &Path,
    export: &Path,
    captions: Option<&Path>,
    trash: &dyn Trash,
) -> io::Result<Replaced> {
    let finished = std::fs::metadata(export).is_ok_and(|m| m.is_file() && m.len() > 0);
    if !finished || original == export {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "the export is not a finished file of its own"));
    }
    let beside = matches!((original.parent(), export.parent()), (Some(a), Some(b)) if same_folder(a, b));
    // A recording the user already removed has nothing to go to the Trash.
    if exists(original) {
        trash.trash(original)?;
    }
    let mut placed = Replaced { path: export.to_path_buf(), captions_path: captions.map(Path::to_path_buf) };
    let named_as = |path: &Path, like: &Path| path.extension().map(|ext| like.with_extension(ext));
    let Some(target) = named_as(export, original).filter(|_| beside) else {
        return Ok(placed);
    };
    if captions.and_then(|p| named_as(p, &target)).is_some_and(|name| exists(&name)) {
        return Ok(placed);
    }
    if rename_no_replace(export, &target).is_err() {
        return Ok(placed);
    }
    placed.path = target;
    if let Some(captions) = captions {
        if let Some(name) = named_as(captions, &placed.path) {
            if rename_no_replace(captions, &name).is_ok() {
                placed.captions_path = Some(name);
            }
        }
    }
    Ok(placed)
}

/// Moves a file to the Trash, where the user can still get it back. It is never unlinked.
pub trait Trash: Send + Sync {
    fn trash(&self, path: &Path) -> io::Result<()>;
}

/// The system's Trash (`NSFileManager.trashItemAtURL` on macOS).
pub struct SystemTrash;

impl Trash for SystemTrash {
    fn trash(&self, path: &Path) -> io::Result<()> {
        crate::platform::trash(path)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn cleanup_only_removes_parts_from_other_runs() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let nonce = run_nonce() ^ 1;
        let stale = root.join(format!(".clip.mp4.job.glimpsfy-{nonce:016x}-3.part"));
        // What macOS' writer leaves beside it, with the data.
        let data = root.join(format!(".clip.mp4.job.glimpsfy-{nonce:016x}-3.part.sb-1a2b3c4d-Xy12Zq"));
        let keep = [
            part_path(&root.join("clip.mp4"), "job"),
            root.join(".notes.glimpsfy-a-3.part"),
            root.join(format!(".notes.glimpsfy-{nonce:016x}-3.part")),
            root.join(format!(".clip.mp4.job.glimpsfy-{nonce:016x}-03.part")),
            root.join(".notes.txt.sb-1a2b3c4d-Xy12Zq"),
            root.join(format!(".clip.mp4.job.glimpsfy-{nonce:016x}-3.part.sb-my notes")),
            part_path(&root.join("clip.mp4"), "job").with_extension("part.sb-1a2b3c4d-Xy12Zq"),
        ];
        for path in keep.iter().chain([&stale, &data]) {
            std::fs::write(path, b"data").unwrap();
        }
        remove_stale_parts(root, Duration::ZERO);
        assert!(!stale.exists() && !data.exists());
        assert!(keep.iter().all(|p| p.exists()));
    }

    #[test]
    fn a_missing_source_leaves_no_empty_copy() {
        let dir = tempfile::tempdir().unwrap();
        let target = dir.path().join("clip.mp4");
        assert!(link_then_unlink(&dir.path().join("missing"), &target).is_err());
        assert!(!target.exists());
    }

    #[test]
    fn a_taken_subtitle_name_keeps_the_video_and_subtitles_together() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let original = root.join("Take.mp4");
        let old_text = root.join("Take.srt");
        let part = root.join("video.part");
        std::fs::write(&old_text, b"keep me").unwrap();
        std::fs::write(&part, b"smaller").unwrap();
        let export = place_with_sidecar(&part, &original, Some("srt")).unwrap();
        assert_eq!(export, root.join("Take 2.mp4"));
        let captions = export.with_extension("srt");
        std::fs::write(&captions, b"new").unwrap();
        std::fs::write(&original, b"master").unwrap();
        let placed = replace_original(&original, &export, Some(&captions), &fake_trash(root, false, false)).unwrap();
        assert_eq!(placed, Replaced { path: export, captions_path: Some(captions) });
        assert_eq!(std::fs::read(old_text).unwrap(), b"keep me");
    }

    #[test]
    fn never_replaces_an_existing_file() {
        let dir = tempfile::tempdir().unwrap();
        let taken = dir.path().join("Clip.mp4");
        std::fs::write(&taken, b"keep me").unwrap();
        let from = dir.path().join(".Clip.mp4.job.part");
        std::fs::write(&from, b"new").unwrap();

        let err = rename_no_replace(&from, &taken).unwrap_err();
        assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
        assert!(link_then_unlink(&from, &taken).is_err());
        assert_eq!(std::fs::read(&taken).unwrap(), b"keep me");

        let placed = place_without_replacing(&from, &taken).unwrap();
        assert_eq!(placed, dir.path().join("Clip 2.mp4"));
        assert_eq!(std::fs::read(&taken).unwrap(), b"keep me");
        assert_eq!(std::fs::read(&placed).unwrap(), b"new");
        assert!(!from.exists());
    }

    /// A Trash that moves files into a folder of its own, or refuses, and can drop a file under
    /// the name it just freed, as another app might.
    struct FakeTrash {
        bin: PathBuf,
        refuse: bool,
        squatter: bool,
        moved: std::sync::Mutex<Vec<PathBuf>>,
    }

    impl Trash for FakeTrash {
        fn trash(&self, path: &Path) -> io::Result<()> {
            if self.refuse {
                return Err(io::Error::other("the Trash refused"));
            }
            std::fs::rename(path, self.bin.join(path.file_name().unwrap()))?;
            self.moved.lock().unwrap().push(path.to_path_buf());
            if self.squatter {
                std::fs::write(path, b"someone else's")?;
            }
            Ok(())
        }
    }

    fn fake_trash(dir: &Path, refuse: bool, squatter: bool) -> FakeTrash {
        let bin = dir.join("Trash");
        std::fs::create_dir_all(&bin).unwrap();
        FakeTrash { bin, refuse, squatter, moved: Default::default() }
    }

    /// The recording goes to the Trash (never unlinked) and the export with its subtitles takes
    /// its name; a refused Trash, an unfinished export, a name taken in between and another
    /// folder all leave every file the user had.
    #[test]
    fn an_export_takes_the_recordings_place_without_losing_a_file() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        let setup = || {
            let original = root.join("Take.mp4");
            let export = root.join("Take (exported).mp4");
            let captions = root.join("Take (exported).srt");
            for (path, bytes) in [(&original, &b"master"[..]), (&export, b"smaller"), (&captions, b"1")] {
                std::fs::write(path, bytes).unwrap();
            }
            let _ = std::fs::remove_dir_all(root.join("Trash"));
            (original, export, captions)
        };

        let (original, export, captions) = setup();
        let trash = fake_trash(root, false, false);
        let placed = replace_original(&original, &export, Some(&captions), &trash).unwrap();
        assert_eq!(placed, Replaced { path: original.clone(), captions_path: Some(root.join("Take.srt")) });
        assert_eq!(std::fs::read(&original).unwrap(), b"smaller");
        assert_eq!(std::fs::read(root.join("Trash/Take.mp4")).unwrap(), b"master");
        assert!(!export.exists() && !captions.exists());
        std::fs::remove_file(root.join("Take.srt")).unwrap();

        let (original, export, captions) = setup();
        let refused = replace_original(&original, &export, Some(&captions), &fake_trash(root, true, false));
        assert!(refused.is_err());
        assert_eq!(std::fs::read(&original).unwrap(), b"master");
        assert_eq!(std::fs::read(&export).unwrap(), b"smaller");

        std::fs::write(&export, b"").unwrap();
        let trash = fake_trash(root, false, false);
        assert!(replace_original(&original, &export, None, &trash).is_err(), "an empty export is not finished");
        assert!(replace_original(&original, &root.join("gone.mp4"), None, &trash).is_err());
        assert!(replace_original(&original, &original, None, &trash).is_err());
        assert!(trash.moved.lock().unwrap().is_empty());
        assert_eq!(std::fs::read(&original).unwrap(), b"master");

        let (original, export, captions) = setup();
        let placed = replace_original(&original, &export, Some(&captions), &fake_trash(root, false, true)).unwrap();
        assert_eq!(placed, Replaced { path: export.clone(), captions_path: Some(captions.clone()) });
        assert_eq!(std::fs::read(&original).unwrap(), b"someone else's");
        assert_eq!(std::fs::read(&export).unwrap(), b"smaller");
        assert_eq!(std::fs::read(root.join("Trash/Take.mp4")).unwrap(), b"master");

        let (original, _, _) = setup();
        let elsewhere = root.join("Elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        let away = elsewhere.join("Take.mp4");
        std::fs::write(&away, b"smaller").unwrap();
        let placed = replace_original(&original, &away, None, &fake_trash(root, false, false)).unwrap();
        assert_eq!(placed.path, away);
        assert!(!original.exists() && away.exists());
        assert_eq!(std::fs::read(root.join("Trash/Take.mp4")).unwrap(), b"master");
    }
}
