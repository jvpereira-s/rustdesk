use super::{installer_shell::shortcut_bytes, validate_install_app_name, ResultType};
use hbb_common::{anyhow::anyhow, bail, log};
use std::{
    collections::HashSet,
    fs,
    io::ErrorKind,
    os::windows::fs::{MetadataExt, OpenOptionsExt},
    os::windows::process::CommandExt,
    path::{Component, Path, PathBuf},
    process::{Command, Stdio},
    time::{SystemTime, UNIX_EPOCH},
};
use windows::{
    core::GUID,
    Win32::{
        System::Com::CoTaskMemFree,
        UI::Shell::{
            FOLDERID_Desktop, FOLDERID_Programs, FOLDERID_UserProgramFiles, SHGetKnownFolderPath,
            KF_FLAG_CREATE, KF_FLAG_DEFAULT,
        },
    },
};
use winreg::{enums::*, RegKey};

const UNINSTALL_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall";
const RUN_KEY: &str = "Software\\Microsoft\\Windows\\CurrentVersion\\Run";
const TRAY_ARG: &str = "--usuario-bandeja";
const UNINSTALL_ARG: &str = "--uninstall-user";
// Proves a directory under Programs was created by this code; nothing without it is deleted.
const MARKER: &str = "user-install.marker";
const PORTABLE_META: &str = "meta.toml";
const PORTABLE_META_FILE_PREFIX: &str = "file = ";
const CUSTOM_TXT: &str = "custom.txt";
const FLUTTER_DATA_DIR: &str = "data";
const STAGING_INFIX: &str = ".staging-";
const TRASH_INFIX: &str = ".trash-";
const LOCK_SUFFIX: &str = ".user-install.lock";
const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
const FILE_FLAG_DELETE_ON_CLOSE: u32 = 0x0400_0000;
const CLEANUP_TOKEN: &str = "uninstall.token";
const CREATE_NO_WINDOW: u32 = 0x0800_0000;
// Constant script: every input arrives through named environment variables, never interpolated.
// It waits for the uninstaller PID (bounded, so PID reuse only delays it), checks once that the
// tree carries the marker and this run's token, then deletes it, re-checking before every attempt
// that the path is still the same non-reparse directory. Directory.Delete does not descend into
// junctions. Exit code: 0 ok, 2 not owned, 3 marker/token mismatch, 1 still locked.
const CLEANUP_SCRIPT: &str = "$ErrorActionPreference='Stop';$d=$env:USER_INSTALL_TRASH;\
try{[void](Get-Process -Id ([int]$env:USER_INSTALL_PID)).WaitForExit(120000)}catch{};\
function Owned{$i=Get-Item -LiteralPath $d -Force -EA SilentlyContinue;\
[bool]($i -and $i.PSIsContainer -and -not ($i.Attributes -band 1024) -and $i.FullName -eq $d)};\
if(-not (Owned)){exit 2};\
if(-not (Test-Path -LiteralPath (Join-Path $d $env:USER_INSTALL_MARKER) -PathType Leaf)){exit 3};\
if((Get-Content -LiteralPath (Join-Path $d $env:USER_INSTALL_TOKEN_FILE) -Raw) -ne $env:USER_INSTALL_TOKEN){exit 3};\
for($n=0;$n -lt 30;$n++){if(-not (Owned)){exit 2};try{[IO.Directory]::Delete($d,$true);exit 0}catch{Start-Sleep 1}};\
exit 1";
const GENERIC_WRITE: u32 = 0x4000_0000;
const DELETE: u32 = 0x0001_0000;

struct Layout {
    app_name: String,
    display_name: String,
    programs: PathBuf,
    dir: PathBuf,
    exe: PathBuf,
    links: [PathBuf; 2],
}

impl Layout {
    fn new(create_folders: bool) -> ResultType<Self> {
        let app_name = crate::get_app_name();
        validate_install_app_name(&app_name)?;
        if is_reserved_name(&app_name) {
            bail!("Application name is a reserved Windows name: {app_name}");
        }
        let display_name = crate::get_app_display_name();
        let display_name = shortcut_name(&display_name).unwrap_or_else(|| {
            log::warn!("Display name {display_name:?} is not a valid file name, using {app_name}");
            app_name.clone()
        });
        let programs = known_folder(&FOLDERID_UserProgramFiles, create_folders)?;
        let dir = programs.join(&app_name);
        let exe = dir.join(format!("{app_name}.exe"));
        let link = format!("{display_name}.lnk");
        let links = [
            known_folder(&FOLDERID_Programs, create_folders)?.join(&link),
            known_folder(&FOLDERID_Desktop, create_folders)?.join(&link),
        ];
        Ok(Self {
            app_name,
            display_name,
            programs,
            dir,
            exe,
            links,
        })
    }

    fn exe_str(&self) -> ResultType<&str> {
        self.exe
            .to_str()
            .ok_or_else(|| anyhow!("Install path is not valid Unicode: {:?}", self.exe))
    }

    fn uninstall_key(&self) -> String {
        format!("{UNINSTALL_KEY}\\{}", self.app_name)
    }

    fn run_value(&self) -> ResultType<String> {
        Ok(format!("\"{}\" {TRAY_ARG}", self.exe_str()?))
    }

    fn sibling(&self, infix: &str) -> PathBuf {
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or_default();
        self.programs.join(format!(
            "{}{infix}{}-{nanos}",
            self.app_name,
            std::process::id()
        ))
    }
}

/// Installs the running package into `%LOCALAPPDATA%\Programs\<app>` for the current user only.
/// Returns the installed executable path.
pub fn install_for_current_user() -> ResultType<PathBuf> {
    let layout = Layout::new(true)?;
    let _lock = acquire_lock(&layout)?;
    cleanup_leftovers_locked(&layout);

    let current_exe = std::env::current_exe()?;
    let src_dir = current_exe
        .parent()
        .ok_or_else(|| anyhow!("Executable has no parent directory: {:?}", current_exe))?;
    if same_path(src_dir, &layout.dir) {
        bail!("Already running from the per-user installation");
    }
    let exists = owned_install_dir_exists(&layout)?;
    let exe_name = format!("{}.exe", layout.app_name);
    let files = package_files(src_dir, &current_exe, &exe_name)?;

    let staging = layout.sibling(STAGING_INFIX);
    fs::create_dir(&staging)?;
    let size = match write_marker(&staging, &layout.app_name)
        .and_then(|_| copy_package(&files, &staging))
    {
        Ok(size) => size,
        Err(err) => {
            remove_owned_tree(&staging);
            return Err(err);
        }
    };

    let previous = if exists {
        match move_tree_aside(&layout.dir, layout.sibling(TRASH_INFIX), &layout.app_name) {
            Ok(moved) => Some(moved),
            Err(err) => {
                remove_owned_tree(&staging);
                return Err(err);
            }
        }
    } else {
        None
    };
    if let Err(err) = fs::rename(&staging, &layout.dir) {
        remove_owned_tree(&staging);
        restore_previous(previous);
        bail!("Failed to move the per-user installation into place: {err}");
    }

    let mut registration = Registration::default();
    if let Err(err) = register(&layout, size, &mut registration) {
        registration.rollback(&layout);
        match move_tree_aside(&layout.dir, layout.sibling(TRASH_INFIX), &layout.app_name) {
            Ok(failed) => {
                failed.discard();
                restore_previous(previous);
            }
            Err(move_err) => log::error!("Failed to remove incomplete installation: {move_err}"),
        }
        return Err(err);
    }
    if let Some(previous) = previous {
        previous.discard();
    }
    Ok(layout.exe)
}

/// Removes the per-user installation of the current profile. User config and any machine-wide
/// installation are left alone.
pub fn uninstall_for_current_user() -> ResultType<()> {
    let layout = Layout::new(true)?;
    let _lock = acquire_lock(&layout)?;
    cleanup_leftovers_locked(&layout);

    let exists = owned_install_dir_exists(&layout)?;
    if !exists && !registered_location_matches(&layout) {
        bail!("{} is not installed for the current user", layout.app_name);
    }
    // Files move first: if one is locked, nothing has been unregistered yet.
    let moved = if exists {
        Some(move_tree_aside(
            &layout.dir,
            layout.sibling(TRASH_INFIX),
            &layout.app_name,
        )?)
    } else {
        None
    };
    let result = unregister(&layout);
    if let Some(moved) = moved {
        let trash = moved.trash.clone();
        if runs_from(&layout.dir) || runs_from(&trash) {
            // This process's EXE is mapped and can't be deleted while it runs. Only this tree is
            // removed after we exit. Other processes running from it (such as the tray) are not
            // closed: their files stay locked, the script gives up, and cleanup_leftovers_locked
            // removes the tree on the next install.
            if let Err(err) = schedule_tree_removal(&trash) {
                log::error!("Failed to schedule removal of {:?}: {err}", trash);
                moved.discard();
            }
        } else {
            moved.discard();
        }
    }
    result
}

pub fn is_user_installed() -> bool {
    let Ok(layout) = Layout::new(false) else {
        return false;
    };
    registered_location_matches(&layout)
        && matches!(owned_install_dir_exists(&layout), Ok(true))
        && regular_file(&layout.exe)
}

pub fn user_install_build_date() -> Option<String> {
    if !is_user_installed() {
        return None;
    }
    let layout = Layout::new(false).ok()?;
    registered_value(&layout, "BuildDate")
}

pub fn is_current_user_install_exe() -> bool {
    let (Ok(layout), Ok(current)) = (Layout::new(false), std::env::current_exe()) else {
        return false;
    };
    match (fs::canonicalize(&current), fs::canonicalize(&layout.exe)) {
        (Ok(a), Ok(b)) => same_path(&a, &b),
        _ => same_path(&current, &layout.exe),
    }
}

/// Deletes staging and trash directories left by earlier runs, e.g. an executable that was still
/// running when it was uninstalled or replaced. Safe to call at every start.
pub fn cleanup_user_install_leftovers() {
    let Ok(layout) = Layout::new(false) else {
        return;
    };
    if let Ok(_lock) = acquire_lock(&layout) {
        cleanup_leftovers_locked(&layout);
    }
}

fn known_folder(id: &GUID, create: bool) -> ResultType<PathBuf> {
    let flags = if create { KF_FLAG_CREATE } else { KF_FLAG_DEFAULT };
    let value = unsafe { SHGetKnownFolderPath(id, flags, None) }?;
    let path = unsafe { value.to_string() };
    unsafe { CoTaskMemFree(Some(value.0.cast())) };
    Ok(PathBuf::from(path?))
}

fn acquire_lock(layout: &Layout) -> ResultType<fs::File> {
    let path = layout
        .programs
        .join(format!("{}{LOCK_SUFFIX}", layout.app_name));
    fs::OpenOptions::new()
        .write(true)
        .create(true)
        .access_mode(GENERIC_WRITE | DELETE)
        .share_mode(0)
        .custom_flags(FILE_FLAG_DELETE_ON_CLOSE)
        .open(&path)
        .map_err(|err| {
            anyhow!(
                "Another per-user install or uninstall of {} is in progress: {err}",
                layout.app_name
            )
        })
}

fn cleanup_leftovers_locked(layout: &Layout) {
    let Ok(entries) = fs::read_dir(&layout.programs) else {
        return;
    };
    let prefixes = [
        format!("{}{STAGING_INFIX}", layout.app_name),
        format!("{}{TRASH_INFIX}", layout.app_name),
    ];
    for entry in entries.flatten() {
        let name = entry.file_name();
        let name = name.to_string_lossy();
        if prefixes.iter().any(|p| name.starts_with(p.as_str())) {
            remove_owned_tree(&entry.path());
        }
    }
}

fn is_reparse(metadata: &fs::Metadata) -> bool {
    metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

fn regular_file(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok_and(|m| m.is_file() && !is_reparse(&m))
}

fn owned_install_dir_exists(layout: &Layout) -> ResultType<bool> {
    let metadata = match fs::symlink_metadata(&layout.dir) {
        Ok(metadata) => metadata,
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(false),
        Err(err) => return Err(err.into()),
    };
    if is_reparse(&metadata) || !metadata.is_dir() {
        bail!("{:?} is not a plain directory", layout.dir);
    }
    if !regular_file(&layout.dir.join(MARKER)) {
        bail!(
            "{:?} exists but was not created by the per-user installer",
            layout.dir
        );
    }
    Ok(true)
}

fn write_marker(dir: &Path, app_name: &str) -> ResultType<()> {
    fs::write(dir.join(MARKER), app_name)?;
    Ok(())
}

fn remove_owned_tree(path: &Path) -> bool {
    let owned = fs::symlink_metadata(path).is_ok_and(|m| m.is_dir() && !is_reparse(&m))
        && regular_file(&path.join(MARKER));
    if !owned {
        return false;
    }
    match fs::remove_dir_all(path) {
        Ok(()) => true,
        Err(err) => {
            log::info!("Deferred removal of {:?}: {err}", path);
            false
        }
    }
}

#[link(name = "kernel32")]
extern "system" {
    fn GetSystemDirectoryW(buffer: *mut u16, size: u32) -> u32;
}

fn runs_from(dir: &Path) -> bool {
    let dir = dir.to_string_lossy().trim_end_matches('\\').to_lowercase() + "\\";
    std::env::current_exe()
        .is_ok_and(|exe| exe.to_string_lossy().to_lowercase().starts_with(&dir))
}

// Per-user only: runs unelevated and touches nothing outside `trash`, so a per-machine install
// is unaffected. A spawn failure is returned to the caller and logged there. A failure inside the
// script leaves the tree to cleanup_leftovers_locked.
fn schedule_tree_removal(trash: &Path) -> ResultType<()> {
    let meta = fs::symlink_metadata(trash)?;
    if !meta.is_dir() || is_reparse(&meta) || !regular_file(&trash.join(MARKER)) {
        bail!("{:?} is not an owned directory", trash);
    }
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map(|d| d.as_nanos())
        .unwrap_or_default();
    let token = format!("{}-{nanos}", std::process::id());
    fs::write(trash.join(CLEANUP_TOKEN), &token)?;
    let mut buf = [0u16; 260];
    let len = unsafe { GetSystemDirectoryW(buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if len == 0 || len >= buf.len() {
        bail!("GetSystemDirectoryW failed");
    }
    let system = PathBuf::from(String::from_utf16(&buf[..len])?);
    Command::new(system.join("WindowsPowerShell\\v1.0\\powershell.exe"))
        .args(["-NoProfile", "-NonInteractive", "-Command", CLEANUP_SCRIPT])
        .env("USER_INSTALL_TRASH", trash)
        .env("USER_INSTALL_PID", std::process::id().to_string())
        .env("USER_INSTALL_MARKER", MARKER)
        .env("USER_INSTALL_TOKEN_FILE", CLEANUP_TOKEN)
        .env("USER_INSTALL_TOKEN", &token)
        // Keep the child's working directory outside the tree it deletes.
        .current_dir(&system)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    Ok(())
}

fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        p.to_string_lossy()
            .trim_end_matches('\\')
            .to_lowercase()
    };
    norm(a) == norm(b)
}

fn eq_ci(a: &Path, b: &Path) -> bool {
    a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

fn is_reserved_name(name: &str) -> bool {
    let stem = name.split('.').next().unwrap_or(name).trim_end();
    let stem = stem.to_ascii_uppercase();
    matches!(stem.as_str(), "CON" | "PRN" | "AUX" | "NUL")
        || (stem.len() == 4
            && (stem.starts_with("COM") || stem.starts_with("LPT"))
            && stem.as_bytes()[3].is_ascii_digit())
}

fn shortcut_name(name: &str) -> Option<String> {
    let name = name.trim();
    if name.is_empty()
        || name.ends_with('.')
        || name
            .chars()
            .any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
        || is_reserved_name(name)
    {
        return None;
    }
    Some(name.to_owned())
}

// meta.toml lives in a user-writable directory: rebuild each entry from plain components.
fn safe_relative(relative: &str) -> Option<PathBuf> {
    let mut path = PathBuf::new();
    for component in Path::new(&relative.replace('/', "\\")).components() {
        match component {
            Component::Normal(part) if !part.to_string_lossy().contains(':') => path.push(part),
            Component::CurDir => {}
            _ => return None,
        }
    }
    (!path.as_os_str().is_empty()).then_some(path)
}

fn checked_source(root: &Path, relative: &Path) -> ResultType<PathBuf> {
    let mut path = root.to_path_buf();
    for part in relative.components() {
        path.push(part);
        let metadata = fs::symlink_metadata(&path)?;
        if is_reparse(&metadata) {
            bail!("Refusing to install reparse point {:?}", path);
        }
    }
    if !fs::symlink_metadata(&path)?.is_file() {
        bail!("Package entry is not a regular file: {:?}", path);
    }
    Ok(path)
}

fn portable_listed_files(src_dir: &Path) -> ResultType<Option<Vec<PathBuf>>> {
    let meta = src_dir.join(PORTABLE_META);
    match fs::symlink_metadata(&meta) {
        Ok(m) if m.is_file() && !is_reparse(&m) => {}
        Ok(_) => bail!("{:?} is not a regular file", meta),
        Err(err) if err.kind() == ErrorKind::NotFound => return Ok(None),
        Err(err) => return Err(err.into()),
    }
    let mut files = Vec::new();
    for line in fs::read_to_string(&meta)?.lines() {
        if let Some(relative) = line.strip_prefix(PORTABLE_META_FILE_PREFIX) {
            let relative = relative.trim();
            files.push(
                safe_relative(relative)
                    .ok_or_else(|| anyhow!("Unsafe path in portable metadata: {relative}"))?,
            );
        }
    }
    Ok((!files.is_empty()).then_some(files))
}

fn flutter_release_files(src_dir: &Path) -> ResultType<Vec<PathBuf>> {
    let mut files = Vec::new();
    for entry in fs::read_dir(src_dir)? {
        let entry = entry?;
        let name = PathBuf::from(entry.file_name());
        let is_dll = name
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("dll"));
        if is_dll {
            let metadata = entry.metadata()?;
            if is_reparse(&metadata) || !metadata.is_file() {
                bail!("Refusing to install {:?}", entry.path());
            }
            files.push(name);
        }
    }
    match fs::symlink_metadata(src_dir.join(FLUTTER_DATA_DIR)) {
        Ok(m) if m.is_dir() && !is_reparse(&m) => {
            collect_tree(src_dir, Path::new(FLUTTER_DATA_DIR), &mut files)?
        }
        Ok(_) => bail!("{FLUTTER_DATA_DIR} is not a plain directory"),
        Err(err) if err.kind() == ErrorKind::NotFound && !cfg!(feature = "flutter") => {}
        Err(err) => bail!("Missing release directory {FLUTTER_DATA_DIR}: {err}"),
    }
    Ok(files)
}

fn collect_tree(root: &Path, relative: &Path, files: &mut Vec<PathBuf>) -> ResultType<()> {
    for entry in fs::read_dir(root.join(relative))? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        let child = relative.join(entry.file_name());
        if is_reparse(&metadata) {
            bail!("Refusing to install reparse point {:?}", entry.path());
        } else if metadata.is_dir() {
            collect_tree(root, &child, files)?;
        } else if metadata.is_file() {
            files.push(child);
        } else {
            bail!("Unsupported package entry {:?}", entry.path());
        }
    }
    Ok(())
}

fn package_files(
    src_dir: &Path,
    current_exe: &Path,
    exe_name: &str,
) -> ResultType<Vec<(PathBuf, PathBuf)>> {
    let current_name = current_exe
        .file_name()
        .map(PathBuf::from)
        .ok_or_else(|| anyhow!("Executable has no file name"))?;
    let mut relatives = match portable_listed_files(src_dir)? {
        Some(listed) => listed,
        None => flutter_release_files(src_dir)?,
    };
    let custom = PathBuf::from(CUSTOM_TXT);
    if !relatives.iter().any(|r| eq_ci(r, &custom)) && src_dir.join(CUSTOM_TXT).exists() {
        relatives.push(custom);
    }
    let skipped = [
        current_name,
        PathBuf::from(exe_name),
        PathBuf::from(MARKER),
        PathBuf::from(PORTABLE_META),
    ];
    let current = fs::symlink_metadata(current_exe)?;
    if is_reparse(&current) || !current.is_file() {
        bail!("Executable is not a regular file: {:?}", current_exe);
    }
    let mut files = vec![(current_exe.to_path_buf(), PathBuf::from(exe_name))];
    let mut seen = HashSet::new();
    for relative in relatives {
        if skipped.iter().any(|s| eq_ci(s, &relative))
            || !seen.insert(relative.to_string_lossy().to_lowercase())
        {
            continue;
        }
        files.push((checked_source(src_dir, &relative)?, relative));
    }
    Ok(files)
}

fn copy_package(files: &[(PathBuf, PathBuf)], staging: &Path) -> ResultType<u64> {
    let mut size = 0;
    for (src, relative) in files {
        let dst = staging.join(relative);
        if let Some(parent) = dst.parent() {
            fs::create_dir_all(parent)?;
        }
        size += fs::copy(src, &dst)
            .map_err(|err| anyhow!("Failed to copy {:?} to {:?}: {err}", src, dst))?;
    }
    Ok(size)
}

struct MovedTree {
    original: PathBuf,
    trash: PathBuf,
    // None when the whole directory was renamed at once.
    moved: Option<(Vec<PathBuf>, Vec<(PathBuf, PathBuf)>)>,
}

impl MovedTree {
    fn restore(self) -> ResultType<()> {
        match &self.moved {
            None => fs::rename(&self.trash, &self.original)?,
            Some((dirs, files)) => {
                fs::create_dir_all(&self.original)?;
                for dir in dirs {
                    fs::create_dir_all(dir)?;
                }
                for (from, to) in files.iter().rev() {
                    fs::rename(to, from)?;
                }
                remove_owned_tree(&self.trash);
            }
        }
        Ok(())
    }

    fn discard(self) {
        remove_owned_tree(&self.trash);
    }
}

fn restore_previous(previous: Option<MovedTree>) {
    if let Some(previous) = previous {
        if let Err(err) = previous.restore() {
            log::error!("Failed to restore the previous per-user installation: {err}");
        }
    }
}

fn list_tree(dir: &Path, dirs: &mut Vec<PathBuf>, files: &mut Vec<PathBuf>) -> ResultType<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let metadata = entry.metadata()?;
        if metadata.is_dir() && !is_reparse(&metadata) {
            dirs.push(entry.path());
            list_tree(&entry.path(), dirs, files)?;
        } else {
            // A reparse point is renamed itself; its target is never touched.
            files.push(entry.path());
        }
    }
    Ok(())
}

// A directory holding a running executable cannot be renamed, but the mapped image and loaded
// DLLs can, so fall back to moving files one by one into a trash directory on the same volume.
fn move_tree_aside(dir: &Path, trash: PathBuf, app_name: &str) -> ResultType<MovedTree> {
    if fs::rename(dir, &trash).is_ok() {
        return Ok(MovedTree {
            original: dir.to_path_buf(),
            trash,
            moved: None,
        });
    }
    let mut dirs = Vec::new();
    let mut files = Vec::new();
    list_tree(dir, &mut dirs, &mut files)?;
    fs::create_dir(&trash)?;
    let mut tree = MovedTree {
        original: dir.to_path_buf(),
        trash,
        moved: Some((dirs.clone(), Vec::new())),
    };
    let result = write_marker(&tree.trash, app_name).and_then(|_| {
        for (index, file) in files.into_iter().enumerate() {
            let to = tree.trash.join(format!("{index}.old"));
            fs::rename(&file, &to).map_err(|err| anyhow!("{:?} is in use: {err}", file))?;
            if let Some((_, moved)) = tree.moved.as_mut() {
                moved.push((file, to));
            }
        }
        for sub in dirs.iter().rev() {
            fs::remove_dir(sub)?;
        }
        fs::remove_dir(dir)?;
        Ok(())
    });
    if let Err(err) = result {
        let trash = tree.trash.clone();
        if let Err(restore_err) = tree.restore() {
            log::error!("Failed to restore {:?} from {:?}: {restore_err}", dir, trash);
        }
        bail!("Failed to move {:?} aside: {err}", dir);
    }
    Ok(tree)
}

#[derive(Default)]
struct Registration {
    created_links: Vec<PathBuf>,
    previous_run: Option<Option<String>>,
    uninstall_key: bool,
}

impl Registration {
    fn rollback(self, layout: &Layout) {
        let hkcu = RegKey::predef(HKEY_CURRENT_USER);
        if self.uninstall_key {
            allow_log(hkcu.delete_subkey_all(layout.uninstall_key()));
        }
        if let Some(previous) = self.previous_run {
            if let Ok((run, _)) = hkcu.create_subkey(RUN_KEY) {
                match previous {
                    Some(value) => allow_log(run.set_value(&layout.app_name, &value)),
                    None => allow_log(run.delete_value(&layout.app_name)),
                }
            }
        }
        for link in self.created_links {
            allow_log(fs::remove_file(link));
        }
    }
}

fn allow_log<T>(result: std::io::Result<T>) {
    if let Err(err) = result {
        log::warn!("Per-user install rollback step failed: {err}");
    }
}

fn link_references(link: &Path, exe: &Path) -> bool {
    let Ok(bytes) = fs::read(link) else {
        return false;
    };
    let target = exe.to_string_lossy().to_lowercase();
    let haystack: Vec<u8> = bytes.iter().map(u8::to_ascii_lowercase).collect();
    let wide: Vec<u8> = target
        .encode_utf16()
        .flat_map(u16::to_le_bytes)
        .map(|b| b.to_ascii_lowercase())
        .collect();
    let contains = |needle: &[u8]| {
        !needle.is_empty() && haystack.windows(needle.len()).any(|w| w == needle)
    };
    contains(&wide) || contains(target.as_bytes())
}

fn register(layout: &Layout, size: u64, registration: &mut Registration) -> ResultType<()> {
    let exe = layout.exe_str()?;
    let link_bytes = shortcut_bytes(exe, None, Some(exe))?;
    for link in &layout.links {
        match fs::symlink_metadata(link) {
            Ok(m) if is_reparse(&m) || !link_references(link, &layout.exe) => {
                log::warn!("Keeping existing shortcut not owned by this install: {:?}", link);
                continue;
            }
            Ok(_) => {}
            Err(err) if err.kind() == ErrorKind::NotFound => {
                registration.created_links.push(link.clone())
            }
            Err(err) => return Err(err.into()),
        }
        if let Some(parent) = link.parent() {
            fs::create_dir_all(parent)?;
        }
        fs::write(link, &link_bytes)?;
    }

    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let (run, _) = hkcu.create_subkey(RUN_KEY)?;
    registration.previous_run = Some(run.get_value::<String, _>(&layout.app_name).ok());
    run.set_value(&layout.app_name, &layout.run_value()?)?;

    // Written last: a present key means the files, shortcuts and Run entry are in place.
    let mut parts = crate::VERSION
        .split(|c| c == '.' || c == '-')
        .map(|p| p.parse::<u32>().unwrap_or(0));
    let (major, minor, build) = (
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
        parts.next().unwrap_or(0),
    );
    let location = layout
        .dir
        .to_str()
        .ok_or_else(|| anyhow!("Install path is not valid Unicode"))?;
    let uninstall = format!("\"{exe}\" {UNINSTALL_ARG}");
    let version = crate::VERSION.replace('-', ".");
    let size_kb = u32::try_from(size / 1024).unwrap_or(u32::MAX);
    registration.uninstall_key = true;
    let (key, _) = hkcu.create_subkey(layout.uninstall_key())?;
    key.set_value("DisplayName", &layout.display_name)?;
    key.set_value("DisplayIcon", &exe)?;
    key.set_value("DisplayVersion", &version)?;
    key.set_value("Version", &version)?;
    key.set_value("BuildDate", &crate::BUILD_DATE)?;
    key.set_value("InstallLocation", &location)?;
    key.set_value("Publisher", &layout.display_name)?;
    key.set_value("UninstallString", &uninstall)?;
    key.set_value("QuietUninstallString", &uninstall)?;
    key.set_value("VersionMajor", &major)?;
    key.set_value("VersionMinor", &minor)?;
    key.set_value("VersionBuild", &build)?;
    key.set_value("EstimatedSize", &size_kb)?;
    key.set_value("NoModify", &1u32)?;
    key.set_value("NoRepair", &1u32)?;
    Ok(())
}

fn registered_value(layout: &Layout, name: &str) -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER)
        .open_subkey(layout.uninstall_key())
        .ok()?
        .get_value(name)
        .ok()
}

fn registered_location_matches(layout: &Layout) -> bool {
    registered_value(layout, "InstallLocation")
        .is_some_and(|location| same_path(Path::new(&location), &layout.dir))
}

fn unregister(layout: &Layout) -> ResultType<()> {
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    let mut first_error = None;
    if registered_location_matches(layout) {
        if let Err(err) = hkcu.delete_subkey_all(layout.uninstall_key()) {
            first_error.get_or_insert(anyhow!("Failed to remove uninstall entry: {err}"));
        }
    }
    if let (Ok(run), Ok(expected)) = (
        hkcu.open_subkey_with_flags(RUN_KEY, KEY_READ | KEY_SET_VALUE),
        layout.run_value(),
    ) {
        let current = run.get_value::<String, _>(&layout.app_name);
        if current.is_ok_and(|value| value.eq_ignore_ascii_case(&expected)) {
            if let Err(err) = run.delete_value(&layout.app_name) {
                first_error.get_or_insert(anyhow!("Failed to remove Run entry: {err}"));
            }
        }
    }
    for link in &layout.links {
        if regular_file(link) && link_references(link, &layout.exe) {
            if let Err(err) = fs::remove_file(link) {
                first_error.get_or_insert(anyhow!("Failed to remove {:?}: {err}", link));
            }
        }
    }
    match first_error {
        Some(err) => Err(err),
        None => Ok(()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn portable_metadata_paths_stay_inside_the_package() {
        assert_eq!(
            safe_relative("data/flutter_assets/a.bin"),
            Some(PathBuf::from("data\\flutter_assets\\a.bin"))
        );
        for bad in ["../x.dll", "C:\\x.dll", "\\x.dll", "C:x.dll", "", "."] {
            assert_eq!(safe_relative(bad), None, "{bad}");
        }
    }

    #[test]
    fn shortcut_names_reject_unsafe_file_names() {
        assert_eq!(shortcut_name(" Cibox Remoto "), Some("Cibox Remoto".to_owned()));
        for bad in ["a\\b", "a:b", "NUL", "com1.txt", "x.", ""] {
            assert_eq!(shortcut_name(bad), None, "{bad}");
        }
    }
}
