//! Windows: an AppContainer limits files and the network, a Job Object holds the process tree.
//!
//! An AppContainer can only open what grants access to it by name, so the folders of a build get an
//! entry in their access lists:
//!
//! - Each project has its own container, named after its folder, and another for builds that trust it.
//!   Its entry on the project, output and temporary folders is worth nothing to any other's builds.
//! - The TeX installation is granted once, to a capability that every build has. Changing hundreds of
//!   thousands of files takes a while, so it isn't repeated. The user's own packages use it too.
//! - The same capability may list the folders above it, up to the drive's root: names only, nothing in
//!   other subfolders. TeX's programs look up their own path one folder at a time when they start, and
//!   exit when that fails.
//!
//! Windows' own files and `Program Files` are readable to every AppContainer already. The TeX Live that the
//! app installed is used through a drive letter instead, so that nothing is above it (see [`drive`]).

use super::{Access, IsolationCapability, Job, Limits, OPEN_TO_BUILDS, Unavailable, Usage, drive, plain_path};
use crate::error::{CoreError, ErrorCode};
use std::collections::BTreeMap;
use std::ffi::{OsStr, OsString, c_void};
use std::io::{self, PipeReader, PipeWriter, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::io::{AsRawHandle, FromRawHandle, OwnedHandle};
use std::os::windows::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::ExitStatus;
use std::ptr::{null, null_mut};
use std::sync::{Mutex, MutexGuard};
use std::time::{Duration, Instant};
use windows_sys::Win32::Foundation::{
    ERROR_ALREADY_EXISTS, ERROR_SUCCESS, GENERIC_EXECUTE, GENERIC_READ, HANDLE, HANDLE_FLAG_INHERIT, LocalFree,
    SetHandleInformation, WAIT_OBJECT_0, WAIT_TIMEOUT,
};
use windows_sys::Win32::Security::Authorization::{
    EXPLICIT_ACCESS_W, GetNamedSecurityInfoW, SE_FILE_OBJECT, SET_ACCESS, SetEntriesInAclW, SetNamedSecurityInfoW,
    TRUSTEE_IS_SID, TRUSTEE_IS_UNKNOWN, TRUSTEE_W,
};
use windows_sys::Win32::Security::Isolation::{
    CreateAppContainerProfile, DeleteAppContainerProfile, DeriveAppContainerSidFromAppContainerName,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACE_HEADER, ACL, CreateWellKnownSid, DACL_SECURITY_INFORMATION, DeriveCapabilitySidsFromName,
    EqualSid, FreeSid, GetAce, GetSecurityDescriptorControl, InitializeSecurityDescriptor, NO_INHERITANCE,
    PSECURITY_DESCRIPTOR, PSID, SE_DACL_AUTO_INHERIT_REQ, SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED,
    SECURITY_CAPABILITIES, SECURITY_DESCRIPTOR, SECURITY_MAX_SID_SIZE, SID_AND_ATTRIBUTES,
    SUB_CONTAINERS_AND_OBJECTS_INHERIT, SetFileSecurityW, SetSecurityDescriptorControl, SetSecurityDescriptorDacl,
    WinBuiltinAnyPackageSid,
};
use windows_sys::Win32::Storage::FileSystem::{
    CreateFileW, FILE_DELETE_CHILD, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_LIST_DIRECTORY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, OPEN_EXISTING,
    READ_CONTROL, SYNCHRONIZE, WRITE_DAC,
};
use windows_sys::Win32::System::JobObjects::{
    CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION,
    JOB_OBJECT_LIMIT_JOB_MEMORY, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_UILIMIT_DESKTOP,
    JOB_OBJECT_UILIMIT_DISPLAYSETTINGS, JOB_OBJECT_UILIMIT_EXITWINDOWS, JOB_OBJECT_UILIMIT_GLOBALATOMS,
    JOB_OBJECT_UILIMIT_HANDLES, JOB_OBJECT_UILIMIT_READCLIPBOARD, JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS,
    JOB_OBJECT_UILIMIT_WRITECLIPBOARD, JOBOBJECT_BASIC_ACCOUNTING_INFORMATION, JOBOBJECT_BASIC_UI_RESTRICTIONS,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicAccountingInformation, JobObjectBasicUIRestrictions,
    JobObjectExtendedLimitInformation, QueryInformationJobObject, SetInformationJobObject, TerminateJobObject,
};
use windows_sys::Win32::System::SystemServices::SECURITY_DESCRIPTOR_REVISION;
use windows_sys::Win32::System::Threading::{
    CREATE_NO_WINDOW, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetExitCodeProcess, InitializeProcThreadAttributeList, LPPROC_THREAD_ATTRIBUTE_LIST,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROC_THREAD_ATTRIBUTE_JOB_LIST, PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
    PROCESS_INFORMATION, STARTF_USESTDHANDLES, STARTUPINFOEXW, UpdateProcThreadAttribute, WaitForSingleObject,
};

/// What a build may do in the project and the TeX installation. Running programs is included:
/// Windows needs the same right to enter a folder.
const READ_AND_RUN: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
/// What a build may do in its writable folders. Deleting is only allowed for what is inside
/// (`FILE_DELETE_CHILD`), so the folder itself can't be replaced.
const WRITE: u32 = READ_AND_RUN | FILE_GENERIC_WRITE | FILE_DELETE_CHILD;
const PROGRAMS_CAPABILITY: &str = "pendulumTexInstallation";
const SE_GROUP_ENABLED: u32 = 4;

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// A security identifier and how to free it.
struct Sid {
    raw: PSID,
    free: unsafe fn(PSID),
}

impl Drop for Sid {
    fn drop(&mut self) {
        // SAFETY: `raw` came from the call that `free` belongs to, and is freed once.
        unsafe { (self.free)(self.raw) }
    }
}

unsafe fn free_sid(sid: PSID) {
    // SAFETY: the caller passes a SID that the AppContainer functions allocated.
    unsafe { FreeSid(sid) };
}

unsafe fn free_local(sid: PSID) {
    // SAFETY: the caller passes memory from LocalAlloc.
    unsafe { LocalFree(sid) };
}

impl Sid {
    /// The capability that gives access to TeX installations.
    fn programs() -> Result<Self, Unavailable> {
        let name = wide(PROGRAMS_CAPABILITY);
        let (mut groups, mut group_count) = (null_mut::<PSID>(), 0u32);
        let (mut sids, mut count) = (null_mut::<PSID>(), 0u32);
        // SAFETY: the name is NUL-terminated and the others are valid to write to.
        let ok = unsafe {
            DeriveCapabilitySidsFromName(name.as_ptr(), &mut groups, &mut group_count, &mut sids, &mut count)
        };
        if ok == 0 || count == 0 {
            return Err(files(format!("Windows couldn't name the capability ({}).", io::Error::last_os_error())));
        }
        // SAFETY: both arrays hold as many SIDs as reported. Everything but the first capability SID,
        // which is returned, is freed here.
        unsafe {
            for i in 0..group_count as usize {
                LocalFree(*groups.add(i));
            }
            for i in 1..count as usize {
                LocalFree(*sids.add(i));
            }
            let raw = *sids;
            LocalFree(groups.cast());
            LocalFree(sids.cast());
            Ok(Self { raw, free: free_local })
        }
    }
}

fn files(why: impl Into<String>) -> Unavailable {
    Unavailable::new(IsolationCapability::Files, why)
}

/// The AppContainer of one project (see above). Windows' record of it, and the folder Windows makes for it, are
/// removed when the last build using it ends. Two copies of the app must not build one project at the
/// same time, as they'd also overwrite each other's output.
struct Container {
    id: u64,
    name: Vec<u16>,
    sid: Sid,
}

/// How many builds use each container right now.
fn containers() -> MutexGuard<'static, BTreeMap<u64, usize>> {
    static IN_USE: Mutex<BTreeMap<u64, usize>> = Mutex::new(BTreeMap::new());
    IN_USE.lock().unwrap_or_else(|e| e.into_inner())
}

impl Container {
    fn new(access: &Access) -> Result<Self, Unavailable> {
        // Without a project (when checking an installation), the writable folders tell builds apart.
        let folders = if access.inputs.is_empty() { &access.writable } else { &access.inputs };
        // Entries stay on a folder, so a trusted build must not share what they are for.
        let id = identity(folders, access.run_inputs);
        let name = wide(format!("Pendulum.Build.{id:016x}"));
        let mut in_use = containers();
        let title = wide("Pendulum LaTeX build");
        let mut raw: PSID = null_mut();
        // SAFETY: the strings are NUL-terminated and `raw` is valid to write to. No capabilities.
        let mut result =
            unsafe { CreateAppContainerProfile(name.as_ptr(), title.as_ptr(), title.as_ptr(), null(), 0, &mut raw) };
        const EXISTS: i32 = (0x8007_0000 | ERROR_ALREADY_EXISTS) as i32;
        if result == EXISTS {
            // SAFETY: as above.
            result = unsafe { DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut raw) };
        }
        if result < 0 {
            return Err(files(format!("Windows couldn't create an AppContainer (error {result:#010x}).")));
        }
        *in_use.entry(id).or_default() += 1;
        Ok(Self { id, name, sid: Sid { raw, free: free_sid } })
    }
}

impl Drop for Container {
    fn drop(&mut self) {
        let mut in_use = containers();
        let left = in_use.get(&self.id).map_or(0, |count| count - 1);
        if left > 0 {
            in_use.insert(self.id, left);
            return;
        }
        in_use.remove(&self.id);
        // SAFETY: the name is NUL-terminated.
        unsafe { DeleteAppContainerProfile(self.name.as_ptr()) };
    }
}

/// A number that stays the same for the same project folders and trust (64-bit FNV-1a).
fn identity(folders: &[PathBuf], trusted: bool) -> u64 {
    let folders: String = folders.iter().map(|f| f.to_string_lossy().to_lowercase() + "\n").collect();
    let text = format!("{folders}{trusted}");
    text.bytes().fold(0xcbf2_9ce4_8422_2325, |hash, byte| (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3))
}

/// A file or folder's access list.
struct AccessList {
    descriptor: PSECURITY_DESCRIPTOR,
    list: *mut ACL,
}

impl Drop for AccessList {
    fn drop(&mut self) {
        // SAFETY: GetNamedSecurityInfoW allocated it for us.
        unsafe { LocalFree(self.descriptor) };
    }
}

impl AccessList {
    fn of(path: &[u16]) -> io::Result<Self> {
        let mut this = Self { descriptor: null_mut(), list: null_mut() };
        // SAFETY: the path is NUL-terminated and the outputs are valid to write to.
        let error = unsafe {
            GetNamedSecurityInfoW(
                path.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut this.list,
                null_mut(),
                &mut this.descriptor,
            )
        };
        if error == ERROR_SUCCESS { Ok(this) } else { Err(io::Error::from_raw_os_error(error as i32)) }
    }

    /// Whether an entry gives `sid` at least this access.
    fn grants(&self, sid: PSID, access: Reach) -> bool {
        let rights = access.rights();
        const ALLOWED: u8 = 0;
        const INHERIT_ONLY: u8 = 8;
        if self.list.is_null() {
            return false;
        }
        // SAFETY: `list` is a valid access list, GetAce only returns entries inside it, and allow
        // entries hold a SID from `SidStart` on.
        unsafe {
            (0..u32::from((*self.list).AceCount)).any(|index| {
                let mut entry: *mut c_void = null_mut();
                if GetAce(self.list, index, &mut entry) == 0 {
                    return false;
                }
                let header = &*entry.cast::<ACE_HEADER>();
                let everything = header.AceFlags & 3 == 3;
                if header.AceType != ALLOWED
                    || header.AceFlags & INHERIT_ONLY != 0
                    || (access == Reach::Everything && !everything)
                {
                    return false;
                }
                let allowed = entry.cast::<ACCESS_ALLOWED_ACE>();
                let mask = (*allowed).Mask;
                // Installers often use the generic names for the same rights.
                let generic = mask & (GENERIC_READ | GENERIC_EXECUTE) == GENERIC_READ | GENERIC_EXECUTE;
                (mask & rights == rights || generic) && EqualSid((&raw mut (*allowed).SidStart).cast(), sid) != 0
            })
        }
    }
}

/// `current` with an entry that gives `sid` these rights, replacing an earlier one for it.
fn with_entry(current: &AccessList, sid: &Sid, rights: u32, inheritance: u32) -> io::Result<NewList> {
    let entry = EXPLICIT_ACCESS_W {
        grfAccessPermissions: rights,
        grfAccessMode: SET_ACCESS,
        grfInheritance: inheritance,
        Trustee: TRUSTEE_W {
            pMultipleTrustee: null_mut(),
            MultipleTrusteeOperation: 0,
            TrusteeForm: TRUSTEE_IS_SID,
            TrusteeType: TRUSTEE_IS_UNKNOWN,
            ptstrName: sid.raw.cast(),
        },
    };
    let mut list = NewList(null_mut());
    // SAFETY: the entry and the current list are valid, and `list` is valid to write to.
    match unsafe { SetEntriesInAclW(1, &entry, current.list, &mut list.0) } {
        ERROR_SUCCESS => Ok(list),
        error => Err(io::Error::from_raw_os_error(error as i32)),
    }
}

struct NewList(*mut ACL);

impl Drop for NewList {
    fn drop(&mut self) {
        // SAFETY: SetEntriesInAclW allocated it for us.
        unsafe { LocalFree(self.0.cast()) };
    }
}

/// Give `sid` these rights to a folder and everything in it, now and later.
fn grant(dir: &Path, sid: &Sid, rights: u32) -> io::Result<()> {
    let path = wide(dir);
    let list = with_entry(&AccessList::of(&path)?, sid, rights, SUB_CONTAINERS_AND_OBJECTS_INHERIT)?;
    // SAFETY: the path is NUL-terminated and the list is valid.
    let error = unsafe {
        SetNamedSecurityInfoW(
            path.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            list.0,
            null_mut(),
        )
    };
    if error == ERROR_SUCCESS { Ok(()) } else { Err(io::Error::from_raw_os_error(error as i32)) }
}

/// Let `sid` list this one folder. Unlike [`grant`], this doesn't visit what is inside, which could be
/// the whole drive.
fn grant_names(dir: &Path, sid: &Sid) -> io::Result<()> {
    let path = wide(dir);
    let current = AccessList::of(&path)?;
    let list = with_entry(&current, sid, Reach::Names.rights(), NO_INHERITANCE)?;
    let (mut control, mut revision) = (0, 0);
    // SAFETY: a plain struct, valid as zeros until it is initialized below.
    let mut descriptor: SECURITY_DESCRIPTOR = unsafe { std::mem::zeroed() };
    let new: PSECURITY_DESCRIPTOR = (&raw mut descriptor).cast();
    // SAFETY: both descriptors, the list and the path are valid until the last call returns.
    let ok = unsafe {
        GetSecurityDescriptorControl(current.descriptor, &mut control, &mut revision) != 0 && {
            // Whether the folder takes entries from the one above it stays as it was.
            let mut kept = control & (SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED);
            if kept & SE_DACL_AUTO_INHERITED != 0 {
                kept |= SE_DACL_AUTO_INHERIT_REQ;
            }
            let all = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED | SE_DACL_AUTO_INHERIT_REQ;
            InitializeSecurityDescriptor(new, SECURITY_DESCRIPTOR_REVISION) != 0
                && SetSecurityDescriptorDacl(new, 1, list.0, 0) != 0
                && SetSecurityDescriptorControl(new, all, kept) != 0
                && SetFileSecurityW(path.as_ptr(), DACL_SECURITY_INFORMATION, new) != 0
        }
    };
    if ok { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// What a build needs of a folder that every build uses.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Reach {
    /// Read and run everything in it: a folder of the TeX installation.
    Everything,
    /// List it, without what is in its subfolders: a folder above the TeX installation.
    Names,
}

impl Reach {
    fn rights(self) -> u32 {
        match self {
            Self::Everything => READ_AND_RUN,
            Self::Names => FILE_LIST_DIRECTORY | SYNCHRONIZE,
        }
    }
}

/// The access builds still need to use the programs in `folders`: not given through our capability,
/// and not open to every AppContainer (as `Program Files` is).
fn missing_access(folders: &[PathBuf], programs: &Sid) -> Vec<(PathBuf, Reach)> {
    let mut wanted: Vec<(PathBuf, Reach)> = Vec::new();
    // Outer folders first: opening one usually opens the ones inside it.
    let mut folders: Vec<&PathBuf> = folders.iter().collect();
    folders.sort_by_key(|dir| dir.components().count());
    for dir in folders {
        wanted.push((dir.clone(), Reach::Everything));
        // Seen through a drive letter, nothing is above its root.
        let top = drive::root_above(dir);
        for above in dir.ancestors().skip(1).filter(|above| top.as_ref().is_none_or(|top| above.starts_with(top))) {
            if !wanted.iter().any(|(d, _)| d == above) {
                wanted.push((above.to_path_buf(), Reach::Names));
            }
        }
    }
    wanted.retain(|(dir, reach)| !is_open(dir, *reach, programs));
    wanted
}

/// Whether builds have this access already.
fn is_open(dir: &Path, reach: Reach, programs: &Sid) -> bool {
    // `u32` items, so the SID is aligned.
    let mut everyone = [0u32; (SECURITY_MAX_SID_SIZE as usize).div_ceil(4)];
    let mut size = SECURITY_MAX_SID_SIZE;
    // SAFETY: the buffer is as long as stated, which is enough for any SID.
    let known = unsafe {
        CreateWellKnownSid(WinBuiltinAnyPackageSid, null_mut(), everyone.as_mut_ptr().cast(), &mut size) != 0
    };
    AccessList::of(&wide(dir)).is_ok_and(|list| {
        list.grants(programs.raw, reach) || (known && list.grants(everyone.as_mut_ptr().cast(), reach))
    })
}

/// Check that the TeX installation can be opened to builds, without doing it yet.
pub fn check_programs(folders: &[PathBuf]) -> Result<(), Unavailable> {
    changeable(folders, &missing_access(folders, &Sid::programs()?))
}

/// Fail with the command for an administrator when this user may not make one of these changes.
fn changeable(folders: &[PathBuf], missing: &[(PathBuf, Reach)]) -> Result<(), Unavailable> {
    if missing.iter().all(|(dir, _)| can_change_access(dir)) {
        return Ok(());
    }
    let app = std::env::current_exe().map_or_else(|_| "pendulum.exe".into(), |exe| exe.display().to_string());
    let folders: String = folders
        .iter()
        .filter(|dir| !folders.iter().any(|other| *dir != other && dir.starts_with(other)))
        .map(|dir| format!(" \"{}\"", dir.display()))
        .collect();
    Err(files(format!(
        "Windows doesn't let builds use the TeX installation yet, and changing that needs an administrator. Run this once in a Command Prompt opened as administrator (it can take a few minutes), then choose Check Again: \"{app}\" {OPEN_TO_BUILDS}{folders}",
    )))
}

/// Let builds read and run what is in `folders`. Changes nothing when part of it needs an
/// administrator.
pub fn open_to_builds(folders: &[PathBuf]) -> Result<(), Unavailable> {
    let programs = Sid::programs()?;
    let missing = missing_access(folders, &programs);
    changeable(folders, &missing)?;
    for (dir, reach) in missing {
        if is_open(&dir, reach, &programs) {
            continue; // through a folder around it, opened just now
        }
        let given = match reach {
            Reach::Everything => grant(&dir, &programs, READ_AND_RUN),
            Reach::Names => grant_names(&dir, &programs),
        };
        given.map_err(|e| files(format!("Windows couldn't let builds use {} ({e}).", dir.display())))?;
    }
    Ok(())
}

/// Let every build read and run what is in `dir`. Changes nothing when they can already.
pub fn open_to_every_build(dir: &Path) -> Result<(), Unavailable> {
    let programs = Sid::programs()?;
    if is_open(dir, Reach::Everything, &programs) {
        return Ok(());
    }
    grant(dir, &programs, READ_AND_RUN)
        .map_err(|e| files(format!("Windows couldn't let builds use {} ({e}).", dir.display())))
}

fn can_change_access(dir: &Path) -> bool {
    // SAFETY: the path is NUL-terminated. A folder handle needs the backup flag.
    let handle = unsafe {
        CreateFileW(
            wide(dir).as_ptr(),
            READ_CONTROL | WRITE_DAC,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            null(),
            OPEN_EXISTING,
            FILE_FLAG_BACKUP_SEMANTICS,
            null_mut(),
        )
    };
    if handle as isize == -1 {
        return false;
    }
    // SAFETY: a new handle that nothing else owns.
    drop(unsafe { OwnedHandle::from_raw_handle(handle) });
    true
}

pub struct Tree {
    job: OwnedHandle,
    process: OwnedHandle,
    stdout: Option<PipeReader>,
    stderr: Option<PipeReader>,
    /// Kept until every process is gone.
    _container: Container,
}

impl Tree {
    pub fn spawn(job: &Job, access: &Access, limits: &Limits) -> Result<Self, CoreError> {
        let programs = Sid::programs()?;
        open_to_builds(&access.programs)?;
        let container = Container::new(access)?;
        let given =
            |what: &str, e: io::Error| files(format!("Windows couldn't give the build access to {what} ({e})."));
        for dir in &access.shared {
            // Every time, here and below: files moved into the folder since keep their old access list.
            grant(dir, &programs, READ_AND_RUN).map_err(|e| given("your own TeX packages", e))?;
        }
        for dir in &access.inputs {
            grant(dir, &container.sid, READ_AND_RUN).map_err(|e| given("the project folder", e))?;
        }
        for dir in &access.writable {
            grant(dir, &container.sid, WRITE).map_err(|e| given("its output folders", e))?;
        }
        let tree_job = create_job(limits).map_err(|e| {
            Unavailable::new(IsolationCapability::Processes, format!("Windows couldn't create a Job Object ({e})."))
        })?;
        let failed = |e: io::Error| {
            CoreError::new(ErrorCode::ProcessFailed, format!("the sandboxed build could not be started ({e})"))
        };
        let (stdout, stdout_end) = io::pipe().map_err(failed)?;
        let (stderr, stderr_end) = io::pipe().map_err(failed)?;
        let process = start(job, Some((&container, &programs)), &tree_job, &stdout_end, &stderr_end).map_err(failed)?;
        Ok(Self { job: tree_job, process, stdout: Some(stdout), stderr: Some(stderr), _container: container })
    }

    pub fn take_stdout(&mut self) -> PipeReader {
        self.stdout.take().expect("taken once")
    }

    pub fn take_stderr(&mut self) -> PipeReader {
        self.stderr.take().expect("taken once")
    }

    pub fn has_exited(&mut self) -> io::Result<bool> {
        // SAFETY: the handle is open.
        Ok(unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } == WAIT_OBJECT_0)
    }

    pub fn usage(&self) -> Usage {
        let limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = query(&self.job, JobObjectExtendedLimitInformation);
        Usage { memory: limits.PeakJobMemoryUsed as u64, processes: active_processes(&self.job) }
    }

    /// End every process of the build and return the first one's exit code, if it had exited.
    pub fn kill(&mut self) -> Option<i32> {
        let code = self.has_exited().unwrap_or(false).then(|| exit_code(&self.process).ok()).flatten();
        end_job(&self.job);
        code.map(|code| code as i32)
    }
}

/// Read one kind of information about a job. All zeros if Windows refuses.
fn query<T: Copy>(job: &OwnedHandle, class: i32) -> T {
    // SAFETY: only used with Windows' plain structs, for which zeros are valid. `class` says which
    // struct the buffer is, and its size is given.
    unsafe {
        let mut value: T = std::mem::zeroed();
        QueryInformationJobObject(
            job.as_raw_handle(),
            class,
            (&raw mut value).cast(),
            size_of::<T>() as u32,
            null_mut(),
        );
        value
    }
}

fn new_job() -> io::Result<OwnedHandle> {
    // SAFETY: no name and default security. The returned handle is new and ours.
    unsafe {
        let raw = CreateJobObjectW(null(), null());
        if raw.is_null() { Err(io::Error::last_os_error()) } else { Ok(OwnedHandle::from_raw_handle(raw)) }
    }
}

/// Set what `class` is about, for which `info` must be the struct.
fn set_job<T>(job: &OwnedHandle, class: i32, info: &T) -> io::Result<()> {
    // SAFETY: `info` is a struct of the size given.
    match unsafe {
        SetInformationJobObject(job.as_raw_handle(), class, (&raw const *info).cast(), size_of::<T>() as u32)
    } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// A Job Object that ends its processes when it is closed, at the latest by the system when the app is gone.
pub fn job_that_ends_with_the_app() -> io::Result<OwnedHandle> {
    let job = new_job()?;
    // SAFETY: a plain struct, valid as zeros.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    set_job(&job, JobObjectExtendedLimitInformation, &limits)?;
    Ok(job)
}

fn create_job(limits: &Limits) -> io::Result<OwnedHandle> {
    let job = new_job()?;
    // SAFETY: plain structs, valid as zeros.
    let mut extended: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    extended.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE
        | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION
        | JOB_OBJECT_LIMIT_JOB_MEMORY
        | JOB_OBJECT_LIMIT_ACTIVE_PROCESS;
    // A little over the limits that `run` checks, so that it sees them crossed and can say so.
    extended.BasicLimitInformation.ActiveProcessLimit =
        u32::try_from(limits.processes.saturating_add(4)).unwrap_or(u32::MAX);
    extended.JobMemoryLimit = usize::try_from(limits.memory.saturating_add(limits.memory / 8)).unwrap_or(usize::MAX);
    let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS {
        UIRestrictionsClass: JOB_OBJECT_UILIMIT_DESKTOP
            | JOB_OBJECT_UILIMIT_DISPLAYSETTINGS
            | JOB_OBJECT_UILIMIT_EXITWINDOWS
            | JOB_OBJECT_UILIMIT_GLOBALATOMS
            | JOB_OBJECT_UILIMIT_HANDLES
            | JOB_OBJECT_UILIMIT_READCLIPBOARD
            | JOB_OBJECT_UILIMIT_SYSTEMPARAMETERS
            | JOB_OBJECT_UILIMIT_WRITECLIPBOARD,
    };
    set_job(&job, JobObjectExtendedLimitInformation, &extended)?;
    set_job(&job, JobObjectBasicUIRestrictions, &ui)?;
    Ok(job)
}

/// How many processes of the job are still there.
fn active_processes(job: &OwnedHandle) -> usize {
    let count: JOBOBJECT_BASIC_ACCOUNTING_INFORMATION = query(job, JobObjectBasicAccountingInformation);
    count.ActiveProcesses as usize
}

/// End every process of the job, and wait for that: until then, they keep their files from being deleted.
fn end_job(job: &OwnedHandle) {
    // SAFETY: the handle is open.
    unsafe { TerminateJobObject(job.as_raw_handle(), 1) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while active_processes(job) > 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(2));
    }
}

/// The code a process ended with.
fn exit_code(process: &OwnedHandle) -> io::Result<u32> {
    let mut code = 0;
    // SAFETY: the handle is open, and `code` is valid to write to.
    match unsafe { GetExitCodeProcess(process.as_raw_handle(), &mut code) } {
        0 => Err(io::Error::last_os_error()),
        _ => Ok(code),
    }
}

/// A program of the app's that runs outside the sandbox, with everything it starts. None of it outlives the
/// app, not even when that crashes.
pub struct Guarded {
    job: OwnedHandle,
    process: OwnedHandle,
}

impl Guarded {
    /// Start it, printing to `output`.
    pub fn spawn(program: &Job, output: PipeWriter) -> io::Result<Self> {
        let job = job_that_ends_with_the_app()?;
        let process = start(program, None, &job, &output, &output)?;
        Ok(Self { job, process })
    }

    pub fn try_wait(&mut self) -> io::Result<Option<ExitStatus>> {
        // SAFETY: the handle is open.
        match unsafe { WaitForSingleObject(self.process.as_raw_handle(), 0) } {
            WAIT_OBJECT_0 => exit_code(&self.process).map(|code| Some(ExitStatus::from_raw(code))),
            WAIT_TIMEOUT => Ok(None),
            _ => Err(io::Error::last_os_error()),
        }
    }

    /// End all of it, also what is left once the program itself has ended.
    pub fn kill(&mut self) {
        end_job(&self.job);
    }
}

/// The extra settings `CreateProcessW` takes. What they point at must outlive them.
struct Attributes(Vec<usize>);

impl Attributes {
    fn new(count: u32) -> io::Result<Self> {
        let mut size = 0;
        // SAFETY: with no list, the call only reports the size needed.
        unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
        // `usize` items, so the list is aligned.
        let mut list: Vec<usize> = vec![0; size.div_ceil(size_of::<usize>())];
        // SAFETY: the buffer is at least as long as asked for.
        match unsafe { InitializeProcThreadAttributeList(list.as_mut_ptr().cast(), count, 0, &mut size) } {
            0 => Err(io::Error::last_os_error()),
            // Only now, as dropping it ends the list.
            _ => Ok(Self(list)),
        }
    }

    fn list(&mut self) -> LPPROC_THREAD_ATTRIBUTE_LIST {
        self.0.as_mut_ptr().cast()
    }

    fn set<T>(&mut self, attribute: u32, values: &[T]) -> io::Result<()> {
        // SAFETY: the list is initialized, and `values` outlives it (see `start`).
        let ok = unsafe {
            UpdateProcThreadAttribute(
                self.list(),
                0,
                attribute as usize,
                values.as_ptr().cast(),
                size_of_val(values),
                null_mut(),
                null(),
            )
        };
        if ok == 0 { Err(io::Error::last_os_error()) } else { Ok(()) }
    }
}

impl Drop for Attributes {
    fn drop(&mut self) {
        // SAFETY: the list was initialized and is freed once.
        unsafe { DeleteProcThreadAttributeList(self.list()) };
    }
}

/// Start the program inside `tree_job`, and the container if there is one, both from its first instruction.
fn start(
    job: &Job,
    container: Option<(&Container, &Sid)>,
    tree_job: &OwnedHandle,
    stdout: &PipeWriter,
    stderr: &PipeWriter,
) -> io::Result<OwnedHandle> {
    let nothing = std::fs::File::open("NUL")?;
    // Copies, so that other programs that are started later don't get the pipes too.
    let (stdout, stderr) = (stdout.try_clone()?, stderr.try_clone()?);
    let handles: [HANDLE; 3] = [nothing.as_raw_handle(), stdout.as_raw_handle(), stderr.as_raw_handle()];
    for handle in handles {
        // SAFETY: the handle is open.
        if unsafe { SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) } == 0 {
            return Err(io::Error::last_os_error());
        }
    }

    let mut capabilities =
        container.map(|(_, programs)| [SID_AND_ATTRIBUTES { Sid: programs.raw, Attributes: SE_GROUP_ENABLED }]);
    let security = container.zip(capabilities.as_mut()).map(|((container, _), capabilities)| {
        [SECURITY_CAPABILITIES {
            AppContainerSid: container.sid.raw,
            Capabilities: capabilities.as_mut_ptr(),
            CapabilityCount: 1,
            Reserved: 0,
        }]
    });
    let jobs = [tree_job.as_raw_handle()];
    let mut attributes = Attributes::new(3)?;
    if let Some(security) = &security {
        attributes.set(PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES, security)?;
    }
    // Only these three, whatever else the app has open.
    attributes.set(PROC_THREAD_ATTRIBUTE_HANDLE_LIST, &handles)?;
    attributes.set(PROC_THREAD_ATTRIBUTE_JOB_LIST, &jobs)?;

    // SAFETY: a plain struct, valid as zeros.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
    [startup.StartupInfo.hStdInput, startup.StartupInfo.hStdOutput, startup.StartupInfo.hStdError] = handles;
    startup.lpAttributeList = attributes.list();

    let program = wide(&job.program);
    let mut command_line = command_line(&job.program, &job.args);
    let environment = environment(&job.env);
    let cwd = wide(&job.cwd);
    // SAFETY: a plain struct, valid as zeros.
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    // SAFETY: every pointer is to a NUL-terminated string or a valid struct that lives until the
    // call returns.
    let ok = unsafe {
        CreateProcessW(
            program.as_ptr(),
            command_line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_UNICODE_ENVIRONMENT | CREATE_NO_WINDOW,
            environment.as_ptr().cast(),
            cwd.as_ptr(),
            &startup.StartupInfo,
            &mut process,
        )
    };
    if ok == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: both handles are new and ours.
    Ok(unsafe {
        drop(OwnedHandle::from_raw_handle(process.hThread));
        OwnedHandle::from_raw_handle(process.hProcess)
    })
}

/// Quote a command line the way C programs split it.
fn command_line(program: &Path, args: &[OsString]) -> Vec<u16> {
    const BACKSLASH: u16 = b'\\' as u16;
    const QUOTE: u16 = b'"' as u16;
    let mut line = Vec::new();
    for arg in std::iter::once(program.as_os_str()).chain(args.iter().map(OsString::as_os_str)) {
        if !line.is_empty() {
            line.push(b' ' as u16);
        }
        let text: Vec<u16> = arg.encode_wide().collect();
        // Also what `cmd` treats specially: latexmk's launcher may be a batch file.
        let plain = !text.is_empty() && !text.iter().any(|&c| c < 128 && b" \t\"&|<>^()%!;,=".contains(&(c as u8)));
        if plain {
            line.extend(text);
            continue;
        }
        line.push(QUOTE);
        let mut backslashes = 0;
        for c in text {
            if c == BACKSLASH {
                backslashes += 1;
            } else {
                if c == QUOTE {
                    // Backslashes before a quote are doubled, and the quote gets one of its own.
                    line.extend(std::iter::repeat_n(BACKSLASH, backslashes + 1));
                }
                backslashes = 0;
            }
            line.push(c);
        }
        line.extend(std::iter::repeat_n(BACKSLASH, backslashes));
        line.push(QUOTE);
    }
    line.push(0);
    line
}

/// `NAME=value` strings, sorted by name as Windows wants them. Later duplicates win.
fn environment(env: &[(OsString, OsString)]) -> Vec<u16> {
    let sorted: BTreeMap<OsString, (&OsString, &OsString)> =
        env.iter().map(|(key, value)| (key.to_ascii_uppercase(), (key, value))).collect();
    let mut block: Vec<u16> = Vec::new();
    for (key, value) in sorted.values() {
        block.extend(key.encode_wide());
        block.push(b'=' as u16);
        block.extend(value.encode_wide());
        block.push(0);
    }
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

/// Whether a program can start in an AppContainer. Windows refuses ones built to run at a fixed
/// address only, whatever the process settings say. TeX Live's Biber (as of 2026) is one (see [`crate::biber`]).
pub fn can_run(program: &Path) -> bool {
    let mut start = Vec::new();
    let read = std::fs::File::open(program).and_then(|file| file.take(4096).read_to_end(&mut start));
    read.is_ok() && !fixed_address(&start)
}

/// Read the flag for that from the start of an `.exe`.
fn fixed_address(exe: &[u8]) -> bool {
    const RELOCS_STRIPPED: u16 = 1;
    let bytes = |at: usize, count: usize| exe.get(at..at.checked_add(count)?);
    let flags = || {
        let header = u32::from_le_bytes(bytes(0x3c, 4)?.try_into().ok()?) as usize;
        (bytes(header, 4)? == b"PE\0\0").then_some(())?;
        Some(u16::from_le_bytes(bytes(header + 22, 2)?.try_into().ok()?))
    };
    flags().is_some_and(|flags| flags & RELOCS_STRIPPED != 0)
}

pub fn check_support() -> Result<(), Unavailable> {
    // `check` tries the real thing, which says more than a version number.
    Ok(())
}

fn windows_dir() -> PathBuf {
    std::env::var_os("SystemRoot").map(PathBuf::from).filter(|p| p.is_absolute()).unwrap_or(r"C:\Windows".into())
}

pub fn print_files(given: &Path, secret: &Path) -> (PathBuf, Vec<OsString>) {
    let args = ["/d", "/c", "type"].map(OsString::from).into_iter().chain([given.into(), secret.into()]);
    (windows_dir().join(r"System32\cmd.exe"), args.collect())
}

/// What Windows' own libraries and `cmd` need. None of it is the user's.
pub fn base_env() -> Vec<(OsString, OsString)> {
    let windows = windows_dir();
    let drive = plain_path(&windows).to_string_lossy().chars().take(2).collect::<String>();
    vec![
        ("SystemRoot".into(), windows.clone().into()),
        ("windir".into(), windows.clone().into()),
        ("SystemDrive".into(), drive.into()),
        ("ComSpec".into(), windows.join(r"System32\cmd.exe").into()),
        ("PATHEXT".into(), ".COM;.EXE;.BAT;.CMD".into()),
        // Windows can't start a program in an AppContainer without it, and points it, TEMP and TMP
        // at the container's own folder.
        ("LOCALAPPDATA".into(), std::env::var_os("LOCALAPPDATA").unwrap_or_default()),
    ]
}

pub fn system_dirs() -> Vec<PathBuf> {
    let windows = windows_dir();
    vec![windows.join("System32"), windows]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_with_a_fixed_address_are_recognized() {
        let exe = |flags: u8| {
            let mut exe = vec![0; 0x100];
            exe[0x3c] = 0x80;
            exe[0x80..0x84].copy_from_slice(b"PE\0\0");
            exe[0x80 + 22] = flags;
            exe
        };
        assert!(fixed_address(&exe(0x23)));
        assert!(!fixed_address(&exe(0x22)));
        assert!(!fixed_address(b"MZ"));
        assert!(can_run(&windows_dir().join(r"System32\cmd.exe")));
    }

    #[test]
    fn a_guarded_program_answers_and_ends_with_its_job() {
        let shell = |command: &str| {
            let mut env = base_env();
            env.push(("PATH".into(), std::env::join_paths(system_dirs()).unwrap()));
            let args = ["/d", "/c", command].map(OsString::from).to_vec();
            Job { program: windows_dir().join(r"System32\cmd.exe"), args, cwd: windows_dir(), env }
        };
        let (mut out, out_end) = io::pipe().unwrap();
        let mut program = Guarded::spawn(&shell("echo out& echo err>&2& exit 3"), out_end).unwrap();
        let mut said = String::new();
        out.read_to_string(&mut said).unwrap();
        assert_eq!(said.split_whitespace().collect::<Vec<_>>(), ["out", "err"]);
        let status = loop {
            if let Some(status) = program.try_wait().unwrap() {
                break status;
            }
        };
        assert_eq!(status.code(), Some(3));

        // The system closes the job when the app crashes.
        let mut program = Guarded::spawn(&shell("ping -n 60 127.0.0.1"), io::pipe().unwrap().1).unwrap();
        assert!(program.try_wait().unwrap().is_none());
        let Guarded { job, process } = program;
        drop(job);
        // SAFETY: the handle is open.
        assert_eq!(unsafe { WaitForSingleObject(process.as_raw_handle(), 10_000) }, WAIT_OBJECT_0);
    }

    #[test]
    fn arguments_are_quoted_for_c_programs() {
        let line = |args: &[&str]| {
            let args: Vec<OsString> = args.iter().map(OsString::from).collect();
            let line = command_line(Path::new("p.exe"), &args);
            String::from_utf16(&line[..line.len() - 1]).unwrap()
        };
        assert_eq!(line(&["-pdf", "a b.tex"]), r#"p.exe -pdf "a b.tex""#);
        assert_eq!(line(&[""]), r#"p.exe """#);
        assert_eq!(line(&[r"C:\a b\"]), r#"p.exe "C:\a b\\""#);
        assert_eq!(line(&[r#"a\"b"#]), r#"p.exe "a\\\"b""#);
    }
}
