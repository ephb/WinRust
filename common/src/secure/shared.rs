//! A folder for the whole machine, such as `%ProgramData%\WinRust`: made, or repaired, so that only administrators
//! and SYSTEM can change what is in it.
//!
//! `%ProgramData%` lets every user create folders, and whoever creates one owns it and may turn it into a link later.
//! So a folder that elevated or SYSTEM code writes to is created with its owner and permissions in one step, and one
//! that is already there is taken over only when it belongs to administrators; any other is rebuilt from nothing.

use super::{Dir, acl::{self, Kind}, nt::{self, Handle, invalid, refused, wide}};
use std::{io, path::{Path, PathBuf}, ptr::null};

/// Nothing a user may write there is longer; a longer file is not carried over.
const MAX_SHARED: u64 = 1 << 20;
const NESTED: usize = 8;
/// To give a file its owner and permissions. With READ the handle takes part in Windows' sharing rules, see `settle`.
const OWN: u32 = nt::READ_CONTROL | nt::WRITE_DAC | nt::WRITE_OWNER | nt::READ;
const OWN_SUB: u32 = nt::READ_CONTROL | nt::WRITE_DAC | nt::WRITE_OWNER | nt::LIST | nt::TRAVERSE;
/// The folder itself is also renamed into place, or removed again, through its handle.
const OWN_DIR: u32 = OWN_SUB | nt::DELETE;

/// A machine-wide folder and who may do what in it.
#[derive(Clone, Copy, Debug)]
pub struct MachineDir<'a> {
    /// The folder it sits in, which only administrators can change (`%ProgramData%`, `%ProgramFiles%`).
    pub parent: &'a Path,
    /// Its name: one plain component.
    pub name: &'a str,
    /// Normal users may read what is in it (false: administrators and SYSTEM only, as for a log).
    pub users_read: bool,
    /// The file names, directly in the folder, that every local user may also rewrite (not delete or rename).
    /// Keep the list short, and treat what these files say as untrusted wherever privileged code reads them.
    pub user_writable: &'a [&'a str],
}

/// What a repair may rely on; the tests run it without administrator rights.
struct Rules<'r> {
    set_owner: bool,
    trusted: &'r dyn Fn(&Handle) -> bool,
    /// The permission list of the open file lets no normal user change it.
    closed: &'r dyn Fn(&Handle) -> bool,
    /// More permission entries, in SDDL form: none outside the tests.
    more: &'r str,
}

impl MachineDir<'_> {
    pub fn path(&self) -> PathBuf {
        self.parent.join(self.name)
    }

    /// The folder is in the state [`MachineDir::harden`] leaves: a real directory (not a link), owned by
    /// Administrators, SYSTEM or TrustedInstaller, whose protected permission list lets nobody else create, delete or
    /// change anything in it. The owner alone is not enough: a folder an administrator once made with the permissions
    /// `%ProgramData%` hands down still lets every user put files into it. Says nothing about the files inside.
    pub fn trusted(&self) -> bool {
        let open = || -> io::Result<bool> {
            let (h, _) = nt::open(Some(&Dir::open_trusted(self.parent)?.h), &wide(self.name.as_ref()), nt::READ_CONTROL, nt::OPEN, nt::DIRECTORY, null())?;
            Ok(!nt::info(&h)?.is_link() && acl::owner_trusted(&h)? && acl::closed_to_users(&h))
        };
        open().unwrap_or(false)
    }

    /// Makes the folder safe to write to from elevated or SYSTEM code, and fails when it cannot. Needs an elevated
    /// caller (`PermissionDenied` otherwise). Afterwards:
    /// - it is a real directory owned by Administrators with a protected permission list: SYSTEM and Administrators
    ///   full control, Users read (`users_read`) and nothing else;
    /// - a link or a file found under its name was removed; a folder that did not belong to administrators was
    ///   replaced by a new one (only the non-empty `user_writable` files are carried over, as plain bytes);
    /// - inside an administrators' folder, links, hard-linked files and whatever a user owns were removed, the rest
    ///   got the same permissions;
    /// - every `user_writable` file exists (empty when new) and is writable, but not deletable, by Users.
    ///
    /// A user who has one of the `user_writable` files open, or locked, cannot stop this: such a file is left as it
    /// is, and the rest is done all the same. It may then still have a second name or older permissions, so whoever
    /// writes into one in place checks the file itself each time, as [`Dir::write_in_place`] does. Any other entry
    /// that can be neither made safe nor removed fails the repair, but only after everything else was gone through.
    ///
    /// Call it from the installer, and before the first privileged write of a process.
    pub fn harden(&self) -> io::Result<()> {
        if !super::elevated() {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "hardening a machine-wide folder needs administrator rights"));
        }
        self.harden_with(&Rules { set_owner: true, trusted: &|h| acl::owner_trusted(h).unwrap_or(false), closed: &acl::closed_to_users, more: "" })
    }

    fn sd(&self, kind: Kind, r: &Rules) -> io::Result<acl::Sd> {
        acl::descriptor_with(kind, self.users_read, r.set_owner, r.more)
    }

    fn harden_with(&self, r: &Rules) -> io::Result<()> {
        let name = wide(self.name.as_ref());
        if !nt::component_ok(&name) || self.user_writable.iter().any(|f| !nt::component_ok(&wide(f.as_ref()))) {
            return Err(invalid("not a plain name"));
        }
        let parent = Dir::open_trusted(self.parent)?;
        let sd = self.sd(Kind::Dir, r)?;
        for _ in 0..4 {
            // created with its owner and permissions at once: there is no moment at which a user could get in
            match nt::open(Some(&parent.h), &name, OWN_DIR, nt::CREATE, nt::DIRECTORY, sd.ptr()) {
                Ok((h, _)) => return self.fill(&Dir { h }, r),
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
                Err(e) => return Err(e),
            }
            let (h, _) = match nt::open(Some(&parent.h), &name, nt::READ_CONTROL | nt::DELETE, nt::OPEN, 0, null()) {
                Ok(o) => o,
                Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
                Err(e) => return Err(e),
            };
            let info = nt::info(&h)?;
            if !info.is_dir() || info.is_link() {
                nt::delete(&h)?; // a junction, a symbolic link or a file in the folder's place: removed as what it is
                continue;
            }
            let ours = (r.trusted)(&h);
            drop(h);
            if !ours {
                return self.replace(&parent, &name, r);
            }
            let (h, _) = nt::open(Some(&parent.h), &name, OWN_DIR, nt::OPEN, nt::DIRECTORY, null())?;
            // the handle that is worked on is the one that is checked
            if nt::info(&h)?.is_link() || !(r.trusted)(&h) {
                continue;
            }
            acl::apply(&h, &sd, r.set_owner)?;
            let dir = Dir { h };
            // the shared files are made whatever the cleaning met: a repair is never left half done
            let cleaned = self.clean(&dir, r, 0);
            return cleaned.and(self.fill(&dir, r));
        }
        Err(io::Error::other("the folder kept changing"))
    }

    /// A folder somebody else made: a new one takes its place. Its permissions, and whatever its maker still holds
    /// open in it, are worth nothing; only the text of the shared settings files is kept.
    fn replace(&self, parent: &Dir, name: &[u16], r: &Rules) -> io::Result<()> {
        let fresh_name: Vec<u16> = format!("{}.new-{}", self.name, nt::random_hex::<6>()).encode_utf16().collect();
        let (h, _) = nt::open(Some(&parent.h), &fresh_name, OWN_DIR, nt::CREATE, nt::DIRECTORY, self.sd(Kind::Dir, r)?.ptr())?;
        let fresh = Dir { h };
        let moved = (|| {
            if let Ok(old) = parent.dir(std::ffi::OsString::from(self.name), false) {
                let sd = self.sd(Kind::SharedFile, r)?;
                for f in self.user_writable {
                    if let Ok(bytes) = old.read(f, MAX_SHARED) && !bytes.is_empty() {
                        fresh.write_new_with(&wide(f.as_ref()), &bytes, sd.ptr())?;
                    }
                }
            }
            // the old folder goes with all that is in it (a link in it is removed, never followed); when something in it
            // is held open it is moved out of the way instead
            parent.remove_tree_at(name, 0).or_else(|_| {
                let aside: Vec<u16> = format!("{}.old-{}", self.name, nt::random_hex::<6>()).encode_utf16().collect();
                nt::rename(&nt::open(Some(&parent.h), name, nt::DELETE, nt::OPEN, 0, null())?.0, &aside, false)
            })?;
            nt::rename(&fresh.h, name, false)
        })();
        match moved {
            Ok(()) => self.fill(&fresh, r),
            Err(e) => {
                let _ = fresh.clear(0);
                let _ = nt::delete(&fresh.h);
                Err(e)
            }
        }
    }

    fn shared(&self, name: &[u16]) -> bool {
        let name = String::from_utf16_lossy(name);
        self.user_writable.iter().any(|f| f.eq_ignore_ascii_case(&name))
    }

    /// Goes through an administrators' folder: what can be made safe gets the folder's permissions, what cannot is
    /// removed. Every entry is gone through whatever happened to the ones before it; the first one that could be
    /// neither settled nor removed is the error in the end.
    fn clean(&self, dir: &Dir, r: &Rules, depth: usize) -> io::Result<()> {
        let mut first = Ok(());
        for e in dir.entries()? {
            let name = wide(&e.name);
            let shared = depth == 0 && self.shared(&name);
            let done = match self.settle(dir, &name, r, depth) {
                Ok(below) => below,
                // in use, and a shared file or already as the repair would leave it: nothing to do, nothing to remove
                Err(e) if nt::busy(&e) && self.may_stay(dir, &name, r, shared, true) => Ok(()),
                // not one to keep: it goes, unless it is a shared file that is in use (`fill` and the writers deal with it)
                Err(_) => dir.remove_tree_at(&name, 0).or_else(|e| if nt::busy(&e) && self.may_stay(dir, &name, r, shared, false) { Ok(()) } else { Err(e) }),
            };
            first = first.and(done);
        }
        first
    }

    /// A plain file that the repair could not get at because somebody has it open: it stays when it is one of the
    /// shared files (a user may hold those open at will, and nothing in them is trusted), or, with `settled`, when it
    /// is an administrator's already and closed to users. Nothing is changed through this handle.
    fn may_stay(&self, dir: &Dir, name: &[u16], r: &Rules, shared: bool, settled: bool) -> bool {
        let Ok((h, _)) = nt::open(Some(&dir.h), name, nt::READ_CONTROL, nt::OPEN, nt::NOT_DIRECTORY, null()) else { return false };
        nt::info(&h).is_ok_and(|i| !i.is_link() && !i.is_dir()) && (shared || (settled && (r.trusted)(&h) && (r.closed)(&h)))
    }

    /// One entry gets the folder's owner and permissions, or an error when it is not one to keep. For a folder that
    /// is kept, the inner result is what `clean` met below it (the folder is not removed for that).
    ///
    /// A file is opened so that the handle takes part in sharing (it reads) and does not share deletion. Windows then
    /// refuses the open while anybody holds a handle that could delete or rename one of the file's names, and lets
    /// nobody open such a handle until this one is closed: the number of names cannot drop meanwhile. Without that,
    /// a second name planted here for a file elsewhere could be taken away between the open and the count, and that
    /// other file would get these permissions.
    fn settle(&self, dir: &Dir, name: &[u16], r: &Rules, depth: usize) -> io::Result<io::Result<()>> {
        let info = nt::info(&nt::open(Some(&dir.h), name, 0, nt::OPEN, 0, null())?.0)?;
        let shared = depth == 0 && self.shared(name);
        if info.is_link() {
            return Err(refused("a link"));
        }
        if info.is_dir() {
            if shared || depth >= NESTED {
                return Err(invalid("a folder that should not be there"));
            }
            let (h, _) = nt::open(Some(&dir.h), name, OWN_SUB, nt::OPEN, nt::DIRECTORY, null())?;
            if nt::info(&h)?.is_link() || !(r.trusted)(&h) {
                return Err(refused("not an administrators' folder"));
            }
            acl::apply(&h, &self.sd(Kind::Dir, r)?, r.set_owner)?;
            return Ok(self.clean(&Dir { h }, r, depth + 1));
        }
        // the handle that is worked on is the one that is checked: the entry may have been swapped since the look above
        let (h, _) = nt::open_shared(Some(&dir.h), name, OWN, nt::SHARE_NO_DELETE, nt::OPEN, nt::NOT_DIRECTORY, null())?;
        let info = nt::info(&h)?;
        if info.is_link() || info.is_dir() || info.links > 1 {
            return Err(refused("a link"));
        }
        // a shared file is the users' to write anyway; any other file has to be an administrator's already
        if !shared && !(r.trusted)(&h) {
            return Err(refused("not an administrators' file"));
        }
        acl::apply(&h, &self.sd(if shared { Kind::SharedFile } else { Kind::File }, r)?, r.set_owner).map(Ok)
    }

    /// Every shared file exists: a user cannot create one in this folder, only write to it. One that has a second
    /// name by now (a user made it after `clean`), or is no plain file, is replaced by a new one where it can be
    /// removed; where it cannot (it is held open), it stays for the next repair, and writers check it themselves.
    fn fill(&self, dir: &Dir, r: &Rules) -> io::Result<()> {
        let sd = self.sd(Kind::SharedFile, r)?;
        let mut first = Ok(());
        for f in self.user_writable {
            let name = wide(f.as_ref());
            let made = (0..2).try_for_each(|_| {
                let (h, created) = nt::open(Some(&dir.h), &name, 0, nt::OPEN_IF, 0, sd.ptr())?;
                let info = nt::info(&h)?;
                drop(h);
                if created || !(info.is_link() || info.is_dir() || info.links > 1) {
                    return Ok(());
                }
                match dir.remove_tree_at(&name, 0) {
                    Err(e) if nt::busy(&e) && !info.is_dir() && !info.is_link() => Ok(()),
                    r => r,
                }
            });
            first = first.and(made);
        }
        first
    }
}

#[cfg(test)]
#[path = "shared_tests.rs"]
mod tests;
