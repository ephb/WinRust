//! What the partition under a volume is for, and which ones this window never changes: the EFI system partition,
//! the one Windows reserves, recovery partitions, anything the firmware marks as required and the active partition
//! of a disk the computer starts from. The answer is kept with each list row and asked again from the disk just
//! before a command runs: a letter says nothing about it, since any of these can be given one.
use super::{device, ioctl};
use crate::gui::*;
use windows_sys::Win32::{
    Foundation::{CloseHandle, HANDLE},
    Storage::FileSystem::*,
    System::Ioctl::*,
};
use winrust_common::t;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Role {
    /// Could not be read: treated as protected.
    #[default]
    Unknown,
    /// No entry in a partition table: a volume straight on its disk, an optical or virtual drive.
    Whole,
    Data,
    Efi,
    Reserved,
    Recovery,
    /// Marked as required for the computer to work (GPT attribute), or the protective entry of a GPT disk.
    Required,
    /// The active partition of an MBR disk this computer can start from.
    Active,
}

impl Role {
    /// A letter may be assigned, and the volume formatted, deleted or resized.
    pub fn changeable(self) -> bool {
        matches!(self, Role::Whole | Role::Data)
    }
}

/// By the first field of the GPT type and the attributes.
pub fn gpt_role(kind: u32, attributes: u64) -> Role {
    match kind {
        0xC12A_7328 => Role::Efi,
        0xE3C9_E316 => Role::Reserved,
        0xDE94_BBA4 => Role::Recovery,
        _ if attributes & 1 != 0 => Role::Required, // GPT_ATTRIBUTE_PLATFORM_REQUIRED
        _ => Role::Data,
    }
}

/// `spare`: the disk is a plug-in one that Windows was not started from; its active mark (most bootable sticks
/// carry one) protects nothing of this computer.
pub fn mbr_role(kind: u8, active: bool, spare: bool) -> Role {
    match kind {
        0xEF => Role::Efi,
        0x27 => Role::Recovery,
        0xEE => Role::Required,
        _ if active && !spare => Role::Active,
        _ => Role::Data,
    }
}

pub(super) fn role(p: &PARTITION_INFORMATION_EX, spare: bool) -> Role {
    unsafe {
        if p.PartitionStyle == PARTITION_STYLE_GPT {
            gpt_role(p.Anonymous.Gpt.PartitionType.data1, p.Anonymous.Gpt.Attributes)
        } else {
            mbr_role(p.Anonymous.Mbr.PartitionType, p.Anonymous.Mbr.BootIndicator, spare)
        }
    }
}

/// The used entries of a partition table as IOCTL_DISK_GET_DRIVE_LAYOUT_EX returned it in `b`.
pub(super) fn entries(b: &[u64]) -> Vec<PARTITION_INFORMATION_EX> {
    let layout = b.as_ptr() as *const DRIVE_LAYOUT_INFORMATION_EX;
    let count = unsafe { (*layout).PartitionCount as usize }.min(128);
    let first = unsafe { std::ptr::addr_of!((*layout).PartitionEntry) as *const PARTITION_INFORMATION_EX };
    (0..count).map(|i| unsafe { *first.add(i) }).filter(|p| p.PartitionLength != 0 && p.PartitionNumber != 0).collect()
}

/// (disk number, starting offset) of every stretch of a volume or drive (`\\?\Volume{..}`, `\\.\C:`).
/// None: it could not be opened. Empty: it lies on no disk Windows lists (optical, virtual).
pub(super) fn extents(path: &str) -> Option<Vec<(u32, i64)>> {
    let h = device(path)?;
    let b = ioctl(h, IOCTL_VOLUME_GET_VOLUME_DISK_EXTENTS, &[]);
    unsafe { CloseHandle(h) };
    let Some(b) = b else { return Some(vec![]) };
    let e = b.as_ptr() as *const VOLUME_DISK_EXTENTS;
    let count = unsafe { (*e).NumberOfDiskExtents as usize }.min(64);
    let first = unsafe { std::ptr::addr_of!((*e).Extents) as *const DISK_EXTENT };
    Some((0..count).map(|i| unsafe { ((*first.add(i)).DiskNumber, (*first.add(i)).StartingOffset) }).collect())
}

/// True for a plug-in disk (USB, SD, MMC) that holds no part of the Windows volume.
pub(super) fn spare(h: HANDLE, n: u32) -> bool {
    let mut q: STORAGE_PROPERTY_QUERY = unsafe { std::mem::zeroed() };
    (q.PropertyId, q.QueryType) = (StorageDeviceProperty, PropertyStandardQuery);
    let q = unsafe { std::slice::from_raw_parts(&q as *const _ as *const u8, size_of::<STORAGE_PROPERTY_QUERY>()) };
    let Some(b) = ioctl(h, IOCTL_STORAGE_QUERY_PROPERTY, q) else { return false };
    let bus = unsafe { (*(b.as_ptr() as *const STORAGE_DEVICE_DESCRIPTOR)).BusType };
    if ![BusTypeUsb, BusTypeSd, BusTypeMmc].contains(&bus) {
        return false;
    }
    let windows = extents(&format!(r"\\.\{}", super::ops::system_drive()));
    windows.is_some_and(|e| !e.is_empty() && e.iter().all(|d| d.0 != n))
}

/// The role of what lies at `offset` of the open disk `n`.
fn at(h: HANDLE, n: u32, offset: i64) -> Role {
    let Some(b) = ioctl(h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[]) else { return Role::Unknown };
    let inside = |p: &&PARTITION_INFORMATION_EX| p.StartingOffset <= offset && offset - p.StartingOffset < p.PartitionLength;
    entries(&b).iter().find(inside).map_or(Role::Whole, |p| role(p, spare(h, n)))
}

/// Asked from the disks now, not from the list: the role of the volume `guid` (`\\?\Volume{..}\`). With several
/// stretches, the first one that may not be changed decides.
pub(super) fn now(guid: &str) -> Role {
    let Some(stretches) = extents(guid.trim_end_matches('\\')) else { return Role::Unknown };
    let mut found = Role::Whole;
    for (n, offset) in stretches {
        let Some(h) = device(&format!(r"\\.\PhysicalDrive{n}")) else { return Role::Unknown };
        found = at(h, n, offset);
        unsafe { CloseHandle(h) };
        if !found.changeable() {
            break;
        }
    }
    found
}

pub(super) fn refusal() -> &'static str {
    t!("Этот раздел нужен для запуска или восстановления Windows (или его тип не удалось прочитать). Здесь его менять нельзя.", "Windows needs this partition to start or to recover (or its type could not be read). It cannot be changed here.", tw: "Windows 需要此磁碟分割來啟動或修復 (或無法讀取其類型)。無法在此變更。", uk: "Цей розділ потрібен для запуску або відновлення Windows (або його тип не вдалося прочитати). Тут його змінювати не можна.", es: "Windows necesita esta partición para arrancar o recuperarse (o no se pudo leer su tipo). No se puede cambiar aquí.", fr: "Windows a besoin de cette partition pour démarrer ou se réparer (ou son type n’a pas pu être lu). Elle ne peut pas être modifiée ici.", de: "Windows braucht diese Partition zum Starten oder Wiederherstellen (oder ihr Typ ließ sich nicht lesen). Sie kann hier nicht geändert werden.", tr: "Windows'un başlaması veya kurtarılması için bu bölüm gerekli (veya türü okunamadı). Burada değiştirilemez.")
}

/// The role kept with the row and the one the disk reports now both allow a change; says so when not.
pub(super) fn allowed(h: HWND, v: &super::Volume) -> bool {
    let ok = v.role.changeable() && now(&v.guid).changeable();
    if !ok {
        info(h, refusal());
    }
    ok
}

/// What tells one disk from another that later has the same number: size, kind of partition table and its identifier.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DiskId {
    size: i64,
    style: u32,
    id: [u32; 4],
}

pub(super) fn disk_id(h: HANDLE) -> Option<DiskId> {
    let size = ioctl(h, IOCTL_DISK_GET_DRIVE_GEOMETRY_EX, &[]).map(|b| unsafe { (*(b.as_ptr() as *const DISK_GEOMETRY_EX)).DiskSize })?;
    let b = ioctl(h, IOCTL_DISK_GET_DRIVE_LAYOUT_EX, &[])?;
    let l = unsafe { &*(b.as_ptr() as *const DRIVE_LAYOUT_INFORMATION_EX) };
    let id = unsafe {
        match l.PartitionStyle as i32 {
            PARTITION_STYLE_GPT => { let g = l.Anonymous.Gpt.DiskId; [g.data1, (g.data2 as u32) << 16 | g.data3 as u32, u32::from_le_bytes([g.data4[0], g.data4[1], g.data4[2], g.data4[3]]), u32::from_le_bytes([g.data4[4], g.data4[5], g.data4[6], g.data4[7]])] }
            PARTITION_STYLE_MBR => [l.Anonymous.Mbr.Signature, 0, 0, 0],
            _ => [0; 4],
        }
    };
    Some(DiskId { size, style: l.PartitionStyle, id })
}

/// Disk `n` is still the one the list showed as `seen`.
pub(super) fn same_disk(n: u32, seen: Option<DiskId>) -> bool {
    let Some(h) = device(&format!(r"\\.\PhysicalDrive{n}")) else { return false };
    let now = disk_id(h);
    unsafe { CloseHandle(h) };
    seen.is_some() && now == seen
}

#[cfg(test)]
mod tests {
    use super::{Role, gpt_role, mbr_role};

    #[test]
    fn what_windows_starts_from_is_never_changeable() {
        assert_eq!(gpt_role(0xEBD0_A0A2, 0), Role::Data);
        assert_eq!(gpt_role(0x0FC6_3DAF, 0), Role::Data); // Linux
        for (kind, attributes, role) in [(0xC12A_7328, 0, Role::Efi), (0xE3C9_E316, 0, Role::Reserved), (0xDE94_BBA4, 0, Role::Recovery), (0xEBD0_A0A2, 1, Role::Required), (0xDE94_BBA4, 1, Role::Recovery)] {
            assert_eq!(gpt_role(kind, attributes), role);
            assert!(!role.changeable(), "{role:?}");
        }
        // the hidden and read-only attributes of a data partition protect nothing
        assert!(gpt_role(0xEBD0_A0A2, 0x6000_0000_0000_0000).changeable());
        assert_eq!(mbr_role(7, false, false), Role::Data);
        assert_eq!(mbr_role(7, true, false), Role::Active);
        assert_eq!(mbr_role(0x0C, true, true), Role::Data); // a bootable stick
        for spare in [false, true] {
            assert_eq!(mbr_role(0xEF, false, spare), Role::Efi);
            assert_eq!(mbr_role(0x27, true, spare), Role::Recovery);
            assert_eq!(mbr_role(0xEE, false, spare), Role::Required);
        }
        assert!(Role::Whole.changeable() && Role::Data.changeable());
        assert!(!Role::Unknown.changeable() && !Role::default().changeable() && !Role::Active.changeable());
    }
}
