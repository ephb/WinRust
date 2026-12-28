//! The process Windows' document filters run in. A filter parses whatever file it is given, and the files come from
//! anywhere (a download, a mail attachment), so the process that hosts one gets as little as Windows lets this
//! program take away without help from an administrator:
//!
//! - its token is this process's own with every privilege removed and the integrity level lowered to Low: it can
//!   read what the user can read (the document has to be opened by the filter itself, by path), but cannot write to
//!   the user's files or registry, open the user's other processes, or send their windows input;
//! - it is in a job of its own: no second process, a ceiling on its memory, no clipboard, no foreign window handles,
//!   no change of system settings, and it ends with the job when this process goes;
//! - it inherits one handle, the pipe its text goes into, has no console and no window station to draw on.
//!
//! When any of this cannot be set up, no process is started: the file then counts as not read.
use std::{ffi::OsStr, io::PipeReader, os::windows::{ffi::OsStrExt, io::AsRawHandle}, path::Path, ptr::{null, null_mut}, time::Duration};
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation, WAIT_OBJECT_0},
    Security::{
        CreateRestrictedToken, CreateWellKnownSid, DISABLE_MAX_PRIVILEGE, GetLengthSid, SID_AND_ATTRIBUTES, SetTokenInformation, TOKEN_ADJUST_DEFAULT, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE,
        TOKEN_MANDATORY_LABEL, TOKEN_QUERY, TokenIntegrityLevel, WinLowLabelSid,
    },
    System::{
        JobObjects::{
            AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_ACTIVE_PROCESS, JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE, JOB_OBJECT_LIMIT_PROCESS_MEMORY,
            JOBOBJECT_BASIC_UI_RESTRICTIONS, JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectBasicUIRestrictions, JobObjectExtendedLimitInformation, SetInformationJobObject, TerminateJobObject,
        },
        Threading::{
            CREATE_SUSPENDED, CreateProcessAsUserW, DETACHED_PROCESS, DeleteProcThreadAttributeList, EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, GetExitCodeProcess, InitializeProcThreadAttributeList,
            OpenProcessToken, PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTF_USESTDHANDLES, STARTUPINFOEXW, TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
        },
    },
};

/// What one filter process may commit: several times the largest document that is handed to one.
const MEMORY: usize = 1 << 30;
const SE_GROUP_INTEGRITY: u32 = 0x20;
/// Every JOB_OBJECT_UILIMIT_*: handles of others, clipboard, system parameters, display settings, global atoms,
/// desktops, logging off.
const UI_LIMITS: u32 = 0xFF;

struct Owned(HANDLE);

impl Drop for Owned {
    fn drop(&mut self) {
        unsafe { CloseHandle(self.0) };
    }
}

// SAFETY: a kernel handle is usable from any thread
unsafe impl Send for Owned {}

/// A started filter process.
pub(super) struct Child {
    process: Owned,
    job: Owned,
    /// What it writes to its standard output; taken by the reader.
    pub(super) out: Option<PipeReader>,
}

impl Child {
    /// The exit code, once the process has ended; waits up to `for_at_most` for that.
    pub(super) fn wait(&self, for_at_most: Duration) -> Option<u32> {
        let mut code = 0u32;
        unsafe { (WaitForSingleObject(self.process.0, for_at_most.as_millis() as u32) == WAIT_OBJECT_0 && GetExitCodeProcess(self.process.0, &mut code) != 0).then_some(code) }
    }

    /// Ends it, and whatever else is in its job.
    pub(super) fn kill(&self) {
        unsafe {
            TerminateJobObject(self.job.0, 1);
            TerminateProcess(self.process.0, 1); // one that never got into the job
            WaitForSingleObject(self.process.0, 5000);
        }
    }
}

impl Drop for Child {
    fn drop(&mut self) {
        self.kill(); // nothing is left running behind a caller that returned early
    }
}

/// This process's token, without privileges and at Low integrity.
fn low_token() -> Option<Owned> {
    unsafe {
        let (mut own, mut low) = (null_mut(), null_mut());
        if OpenProcessToken(GetCurrentProcess(), TOKEN_DUPLICATE | TOKEN_QUERY | TOKEN_ASSIGN_PRIMARY | TOKEN_ADJUST_DEFAULT, &mut own) == 0 {
            return None;
        }
        let own = Owned(own);
        if CreateRestrictedToken(own.0, DISABLE_MAX_PRIVILEGE, 0, null(), 0, null(), 0, null(), &mut low) == 0 {
            return None;
        }
        let low = Owned(low);
        let mut sid = [0u32; 17]; // SECURITY_MAX_SID_SIZE is 68 bytes
        let mut size = size_of_val(&sid) as u32;
        if CreateWellKnownSid(WinLowLabelSid, null_mut(), sid.as_mut_ptr().cast(), &mut size) == 0 {
            return None;
        }
        let label = TOKEN_MANDATORY_LABEL { Label: SID_AND_ATTRIBUTES { Sid: sid.as_mut_ptr().cast(), Attributes: SE_GROUP_INTEGRITY } };
        let len = size_of::<TOKEN_MANDATORY_LABEL>() as u32 + GetLengthSid(sid.as_mut_ptr().cast());
        (SetTokenInformation(low.0, TokenIntegrityLevel, (&raw const label).cast(), len) != 0).then_some(low)
    }
}

/// A job for one process with a memory ceiling and no way to the desktop's shared things.
fn limited_job() -> Option<Owned> {
    unsafe {
        let job = CreateJobObjectW(null(), null());
        if job.is_null() {
            return None;
        }
        let job = Owned(job);
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = std::mem::zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_ACTIVE_PROCESS | JOB_OBJECT_LIMIT_PROCESS_MEMORY | JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE | JOB_OBJECT_LIMIT_DIE_ON_UNHANDLED_EXCEPTION;
        limits.BasicLimitInformation.ActiveProcessLimit = 1;
        limits.ProcessMemoryLimit = MEMORY;
        let ui = JOBOBJECT_BASIC_UI_RESTRICTIONS { UIRestrictionsClass: UI_LIMITS };
        let set = SetInformationJobObject(job.0, JobObjectExtendedLimitInformation, (&raw const limits).cast(), size_of_val(&limits) as u32) != 0
            && SetInformationJobObject(job.0, JobObjectBasicUIRestrictions, (&raw const ui).cast(), size_of_val(&ui) as u32) != 0;
        set.then_some(job)
    }
}

/// One argument as the C runtime of the started program takes it apart again; in quotes when it needs them or `always`.
fn quote(arg: &OsStr, always: bool, line: &mut Vec<u16>) {
    let (quote, slash) = (b'"' as u16, b'\\' as u16);
    let plain = !arg.is_empty() && !arg.encode_wide().any(|u| u == b' ' as u16 || u == b'\t' as u16 || u == quote);
    if plain && !always {
        return line.extend(arg.encode_wide());
    }
    line.push(quote);
    let mut slashes = 0;
    for u in arg.encode_wide() {
        if u == slash {
            slashes += 1;
        } else {
            if u == quote {
                line.extend(std::iter::repeat_n(slash, slashes + 1)); // the ones before a quote count double, then the quote's own
            }
            slashes = 0;
        }
        line.push(u);
    }
    line.extend(std::iter::repeat_n(slash, slashes)); // and so do the ones before the closing quote
    line.push(quote);
}

/// `exe` with its arguments as one command line.
fn command_line(exe: &Path, args: &[&OsStr]) -> Option<Vec<u16>> {
    let mut line = Vec::new();
    for (i, arg) in std::iter::once(exe.as_os_str()).chain(args.iter().copied()).enumerate() {
        if arg.encode_wide().any(|u| u == 0) {
            return None;
        }
        if i > 0 {
            line.push(b' ' as u16);
        }
        quote(arg, i == 0, &mut line); // the program's own name in quotes whatever is in it
    }
    line.push(0);
    Some(line)
}

/// Starts `exe` (a full path) with `args` in the limited process described above. None when it could not be started
/// that way.
pub(super) fn spawn(exe: &Path, args: &[&OsStr]) -> Option<Child> {
    let (token, job) = (low_token()?, limited_job()?);
    let (reader, writer) = std::io::pipe().ok()?;
    let app: Vec<u16> = exe.as_os_str().encode_wide().chain([0]).collect();
    let mut line = command_line(exe, args)?;
    let home: Vec<u16> = OsStr::new(&crate::launch::system32_dir()).encode_wide().chain([0]).collect();
    unsafe {
        let mut size = 0;
        InitializeProcThreadAttributeList(null_mut(), 1, 0, &mut size);
        let mut list = vec![0usize; size.div_ceil(size_of::<usize>())]; // usize: the list wants pointer alignment
        let mut si: STARTUPINFOEXW = std::mem::zeroed();
        si.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        si.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        si.StartupInfo.hStdOutput = writer.as_raw_handle();
        si.lpAttributeList = list.as_mut_ptr().cast();
        if InitializeProcThreadAttributeList(si.lpAttributeList, 1, 0, &mut size) == 0 {
            return None;
        }
        // the pipe and nothing else of this process's handles
        let inherited: [HANDLE; 1] = [writer.as_raw_handle()];
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        let started = SetHandleInformation(inherited[0], HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) != 0
            && UpdateProcThreadAttribute(si.lpAttributeList, 0, PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize, inherited.as_ptr().cast(), size_of_val(&inherited), null_mut(), null()) != 0
            && CreateProcessAsUserW(token.0, app.as_ptr(), line.as_mut_ptr(), null(), null(), 1, CREATE_SUSPENDED | DETACHED_PROCESS | EXTENDED_STARTUPINFO_PRESENT, null(), home.as_ptr(), &si.StartupInfo, &mut pi) != 0;
        DeleteProcThreadAttributeList(si.lpAttributeList);
        drop(writer); // this side's end: the reader sees the end of the text when the child is gone
        if !started {
            return None;
        }
        let (process, thread) = (Owned(pi.hProcess), Owned(pi.hThread));
        let child = Child { process, job, out: Some(reader) };
        // it runs only once it is in the job; dropping `child` ends a process that could not be put there
        (AssignProcessToJobObject(child.job.0, child.process.0) != 0 && ResumeThread(thread.0) != u32::MAX).then_some(child)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_as_the_started_program_reads_them() {
        let line = |args: &[&str]| {
            let args: Vec<&OsStr> = args.iter().map(OsStr::new).collect();
            String::from_utf16(&command_line(Path::new(r"C:\Program Files\rs.exe"), &args).unwrap()).unwrap()
        };
        assert_eq!(line(&["--filter-text", r"C:\docs\a.pdf"]), "\"C:\\Program Files\\rs.exe\" --filter-text C:\\docs\\a.pdf\0");
        assert_eq!(line(&[r"C:\my docs\a b.pdf"]), "\"C:\\Program Files\\rs.exe\" \"C:\\my docs\\a b.pdf\"\0");
        assert_eq!(line(&[r"C:\my docs\"]), "\"C:\\Program Files\\rs.exe\" \"C:\\my docs\\\\\"\0", "a backslash before the closing quote is doubled");
        assert_eq!(line(&[r#"a\"b c"#, ""]), "\"C:\\Program Files\\rs.exe\" \"a\\\\\\\"b c\" \"\"\0");
        assert!(command_line(Path::new("x.exe"), &[OsStr::new("a\0b")]).is_none());
    }
}
