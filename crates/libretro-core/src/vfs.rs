//! Virtual file system service-interface wrappers.
//!
//! `VfsInterface`, `VfsFile`, `VfsDirectory`, and `VfsCopy` expose
//! frontend-mediated file access with typed modes, hints, seek positions, stat
//! flags, and RAII handles. Calls newer than the frontend's VFS version return
//! `None`, `false`, or an unknown result.

use crate::raw;
use crate::sanitize_cstring;
use crate::unix_time::UnixTime;
use enumflags2::{BitFlags, bitflags};
use std::ffi::{CStr, c_char, c_void};
use std::marker::PhantomData;
use std::{ptr, slice};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct VfsInterfaceVersion(u32);

impl VfsInterfaceVersion {
    pub fn new(value: u32) -> Self {
        Self(value)
    }

    pub fn get(self) -> u32 {
        self.0
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsFileAccess {
    Read = raw::RETRO_VFS_FILE_ACCESS_READ,
    Write = raw::RETRO_VFS_FILE_ACCESS_WRITE,
    UpdateExisting = raw::RETRO_VFS_FILE_ACCESS_UPDATE_EXISTING,
}

pub type VfsFileAccessFlags = BitFlags<VfsFileAccess>;

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsFileAccessHint {
    FrequentAccess = raw::RETRO_VFS_FILE_ACCESS_HINT_FREQUENT_ACCESS,
    /// The file is read once, start to finish, then closed. Only meaningful
    /// with `VfsFileAccess::Read`.
    SequentialBulk = raw::RETRO_VFS_FILE_ACCESS_HINT_SEQUENTIAL_BULK,
}

pub type VfsFileAccessHints = BitFlags<VfsFileAccessHint>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsSeekPosition {
    Start,
    Current,
    End,
}

impl VfsSeekPosition {
    pub(crate) fn as_raw(self) -> i32 {
        match self {
            Self::Start => raw::RETRO_VFS_SEEK_POSITION_START,
            Self::Current => raw::RETRO_VFS_SEEK_POSITION_CURRENT,
            Self::End => raw::RETRO_VFS_SEEK_POSITION_END,
        }
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsStatFlag {
    Valid = raw::RETRO_VFS_STAT_IS_VALID,
    Directory = raw::RETRO_VFS_STAT_IS_DIRECTORY,
    CharacterSpecial = raw::RETRO_VFS_STAT_IS_CHARACTER_SPECIAL,
    /// The current user cannot write to the path. Set by VFS v5 frontends
    /// that can tell.
    Readonly = raw::RETRO_VFS_STAT_IS_READONLY,
}

pub type VfsStatFlags = BitFlags<VfsStatFlag>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsMetadata {
    pub flags: VfsStatFlags,
    pub size: Option<i32>,
}

/// `VfsMetadata` with a 64-bit size, from VFS v4.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsMetadata64 {
    pub flags: VfsStatFlags,
    pub size: i64,
}

/// What `VfsDirectory::entry_metadata` reports for the current entry.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsEntryMetadata {
    pub flags: VfsStatFlags,
    /// 0 for directories.
    pub size: i64,
    /// Whole seconds.
    pub modified: UnixTime,
}

/// The answer to a query about a path.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsLookup<T> {
    Found(T),
    /// Nothing is at the path.
    Missing,
    /// The frontend cannot tell, for example without permission to look.
    Unknown,
}

impl<T> VfsLookup<T> {
    fn from_raw(result: i32, value: impl FnOnce() -> T) -> Self {
        match result {
            1 => Self::Found(value()),
            0 => Self::Missing,
            _ => Self::Unknown,
        }
    }

    pub fn found(self) -> Option<T> {
        match self {
            Self::Found(value) => Some(value),
            Self::Missing | Self::Unknown => None,
        }
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsCopyFlag {
    /// Replace the destination if it exists.
    Overwrite = raw::RETRO_VFS_COPY_OVERWRITE,
}

pub type VfsCopyFlags = BitFlags<VfsCopyFlag>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsCopyStatus {
    Running,
    /// The destination is complete and closed.
    Done,
    /// The copy failed or was cancelled; no partial destination remains.
    Failed,
    Unknown(i32),
}

impl VfsCopyStatus {
    pub const fn from_raw(status: i32) -> Self {
        match status {
            raw::RETRO_VFS_COPY_RUNNING => Self::Running,
            raw::RETRO_VFS_COPY_DONE => Self::Done,
            raw::RETRO_VFS_COPY_FAILED => Self::Failed,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_raw(self) -> i32 {
        match self {
            Self::Running => raw::RETRO_VFS_COPY_RUNNING,
            Self::Done => raw::RETRO_VFS_COPY_DONE,
            Self::Failed => raw::RETRO_VFS_COPY_FAILED,
            Self::Unknown(status) => status,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VfsCopyProgress {
    pub status: VfsCopyStatus,
    /// Bytes written to the destination so far.
    pub bytes_done: i64,
    /// The source's size.
    pub bytes_total: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsFileType {
    Regular,
    Directory,
    /// A FIFO, device, socket, and so on.
    Other,
    Unknown(u8),
}

impl VfsFileType {
    pub const fn from_raw(file_type: u8) -> Self {
        match file_type {
            raw::RETRO_VFS_IDENTITY_REGULAR => Self::Regular,
            raw::RETRO_VFS_IDENTITY_DIRECTORY => Self::Directory,
            raw::RETRO_VFS_IDENTITY_OTHER => Self::Other,
            other => Self::Unknown(other),
        }
    }

    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Regular => raw::RETRO_VFS_IDENTITY_REGULAR,
            Self::Directory => raw::RETRO_VFS_IDENTITY_DIRECTORY,
            Self::Other => raw::RETRO_VFS_IDENTITY_OTHER,
            Self::Unknown(file_type) => file_type,
        }
    }
}

/// POSIX ownership of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VfsFileOwner {
    pub uid: u32,
    pub gid: u32,
    /// Permission bits, `0o7777` at most.
    pub mode: u16,
}

/// Which file a handle or path is, from VFS v7.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VfsFileIdentity {
    /// The volume.
    pub device: u64,
    /// The file on the volume: Windows' 128-bit ID, or else the inode,
    /// big-endian, in the last 8 bytes.
    pub file_id: [u8; 16],
    pub size: u64,
    pub modified: UnixTime,
    /// The last status change; `None` where the platform keeps none.
    pub changed: Option<UnixTime>,
    pub file_type: VfsFileType,
    /// `None` where the platform has no POSIX owner.
    pub owner: Option<VfsFileOwner>,
}

impl VfsFileIdentity {
    pub(crate) fn from_raw(raw: raw::retro_vfs_file_identity) -> Self {
        let changed = UnixTime::new(raw.ctime, raw.ctime_nsec);
        Self {
            device: raw.dev,
            file_id: raw.id,
            size: raw.size,
            modified: UnixTime::new(raw.mtime, raw.mtime_nsec),
            changed: (changed != UnixTime::EPOCH).then_some(changed),
            file_type: VfsFileType::from_raw(raw.file_type),
            owner: (raw.flags & raw::RETRO_VFS_IDENTITY_HAS_OWNER != 0).then_some(VfsFileOwner {
                uid: raw.uid,
                gid: raw.gid,
                mode: raw.perm,
            }),
        }
    }

    /// Whether both identities name one file. Compare `size`, `modified`,
    /// and `changed` as well to tell whether it changed in between.
    pub fn same_file(&self, other: &Self) -> bool {
        self.device == other.device && self.file_id == other.file_id
    }
}

#[bitflags]
#[repr(u32)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsVolumeQuery {
    /// `VfsVolume::flags`.
    Flags = raw::RETRO_VFS_VOLUME_WANT_FLAGS,
    /// `VfsVolume::mount`.
    Mount = raw::RETRO_VFS_VOLUME_WANT_MOUNT,
    /// `VfsVolume::kind`.
    Kind = raw::RETRO_VFS_VOLUME_WANT_KIND,
}

/// Each part may cost the frontend a query of its own.
pub type VfsVolumeQueries = BitFlags<VfsVolumeQuery>;

#[bitflags]
#[repr(u8)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum VfsVolumeFlag {
    ReadOnly = raw::RETRO_VFS_VOLUME_READ_ONLY,
    /// Only the kernel sets change times and the file system is not stacked
    /// on another, so no user can forge a file's change time.
    CtimeKept = raw::RETRO_VFS_VOLUME_CTIME_KEPT,
}

pub type VfsVolumeFlags = BitFlags<VfsVolumeFlag>;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsVolumeKind {
    Fixed,
    /// Removable or optical.
    Removable,
    Remote,
    Ram,
    Unknown(u8),
}

impl VfsVolumeKind {
    /// `None` for 0, which means the kind is not known.
    pub const fn from_raw(kind: u8) -> Option<Self> {
        match kind {
            0 => None,
            raw::RETRO_VFS_VOLUME_FIXED => Some(Self::Fixed),
            raw::RETRO_VFS_VOLUME_REMOVABLE => Some(Self::Removable),
            raw::RETRO_VFS_VOLUME_REMOTE => Some(Self::Remote),
            raw::RETRO_VFS_VOLUME_RAM => Some(Self::Ram),
            other => Some(Self::Unknown(other)),
        }
    }

    pub const fn as_raw(self) -> u8 {
        match self {
            Self::Fixed => raw::RETRO_VFS_VOLUME_FIXED,
            Self::Removable => raw::RETRO_VFS_VOLUME_REMOVABLE,
            Self::Remote => raw::RETRO_VFS_VOLUME_REMOTE,
            Self::Ram => raw::RETRO_VFS_VOLUME_RAM,
            Self::Unknown(kind) => kind,
        }
    }
}

/// The volume a file is on, from VFS v7. Parts not asked for are empty.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct VfsVolume {
    /// A flag not set means no.
    pub flags: VfsVolumeFlags,
    /// The mount's ID, where the platform has one (Linux).
    pub mount: Option<u64>,
    /// The drive type, where the platform has one (Windows).
    pub kind: Option<VfsVolumeKind>,
}

impl VfsVolume {
    pub(crate) fn from_raw(raw: raw::retro_vfs_volume) -> Self {
        Self {
            flags: VfsVolumeFlags::from_bits_truncate(raw.flags),
            mount: (raw.flags & raw::RETRO_VFS_VOLUME_MOUNT != 0).then_some(raw.mount),
            kind: VfsVolumeKind::from_raw(raw.kind),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VfsVerityStatus {
    /// The file is sealed, now or before.
    Sealed,
    /// fs-verity is not available for this file here.
    Unsupported,
    Failed,
}

/// A location the frontend lets the core reach through the VFS, such as an
/// Android `saf://` tree.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VfsAuthorizedLocation {
    /// Usable as-is with `VfsInterface`.
    pub path: String,
    pub label: Option<String>,
    /// No flags are defined yet.
    pub flags: u32,
}

impl VfsAuthorizedLocation {
    /// # Safety
    ///
    /// `raw.path` must be a valid C string. `raw.label` must be null or a
    /// valid C string.
    pub(crate) unsafe fn from_raw(raw: &raw::retro_vfs_authorized_location) -> Option<Self> {
        Some(Self {
            // SAFETY: Guaranteed by the caller.
            path: unsafe { owned_c_string(raw.path) }?,
            // SAFETY: Guaranteed by the caller.
            label: unsafe { owned_c_string(raw.label) },
            flags: raw.flags,
        })
    }
}

#[derive(Clone, Copy, Debug)]
pub struct VfsInterface {
    version: VfsInterfaceVersion,
    raw: raw::retro_vfs_interface,
}

impl VfsInterface {
    pub(crate) fn new(version: VfsInterfaceVersion, raw: raw::retro_vfs_interface) -> Self {
        Self { version, raw }
    }

    /// Copies the part of `table` that a frontend of `version` provides, so
    /// a table from an older frontend is never read past its end.
    ///
    /// # Safety
    ///
    /// `table` must point to a VFS interface of at least `version`.
    pub(crate) unsafe fn from_frontend(
        version: VfsInterfaceVersion,
        table: *const raw::retro_vfs_interface,
    ) -> Self {
        let len = match version.get() {
            0 | 1 => std::mem::offset_of!(raw::retro_vfs_interface, truncate),
            2 => std::mem::offset_of!(raw::retro_vfs_interface, stat),
            3 => std::mem::offset_of!(raw::retro_vfs_interface, stat_64),
            4 => std::mem::offset_of!(raw::retro_vfs_interface, set_readonly),
            5 => std::mem::offset_of!(raw::retro_vfs_interface, read_at),
            6 => std::mem::offset_of!(raw::retro_vfs_interface, view),
            _ => std::mem::size_of::<raw::retro_vfs_interface>(),
        };
        let mut raw = raw::retro_vfs_interface::default();
        // SAFETY: The caller guarantees `len` readable bytes at `table`; the
        // fields are nullable function pointers, valid for any bytes the
        // frontend wrote.
        unsafe {
            ptr::copy_nonoverlapping(
                table.cast::<u8>(),
                (&mut raw as *mut raw::retro_vfs_interface).cast::<u8>(),
                len,
            );
        }
        Self::new(version, raw)
    }

    pub fn version(self) -> VfsInterfaceVersion {
        self.version
    }

    pub fn open_file(
        self,
        path: &str,
        access: VfsFileAccessFlags,
        hints: VfsFileAccessHints,
    ) -> Option<VfsFile> {
        let open = self.raw.open?;
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        let handle = unsafe { open(path.as_ptr(), access.bits(), hints.bits()) };
        if handle.is_null() {
            None
        } else {
            Some(VfsFile {
                handle,
                raw: self.raw,
                closed: false,
                _not_send_sync: PhantomData,
            })
        }
    }

    pub fn remove_file(self, path: &str) -> bool {
        let Some(remove) = self.raw.remove else {
            return false;
        };
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        unsafe { remove(path.as_ptr()) == 0 }
    }

    pub fn rename(self, old_path: &str, new_path: &str) -> bool {
        let Some(rename) = self.raw.rename else {
            return false;
        };
        let old_path = sanitize_cstring(old_path);
        let new_path = sanitize_cstring(new_path);
        // SAFETY: Both paths are valid C strings for the duration of the call.
        unsafe { rename(old_path.as_ptr(), new_path.as_ptr()) == 0 }
    }

    pub fn stat(self, path: &str) -> Option<VfsMetadata> {
        let stat = self.raw.stat?;
        let path = sanitize_cstring(path);
        let mut size = 0i32;
        // SAFETY: `path` is a valid C string and `size` is a valid out-param.
        let flags = unsafe { stat(path.as_ptr(), &mut size as *mut i32) };
        if flags == 0 {
            None
        } else {
            Some(VfsMetadata {
                flags: VfsStatFlags::from_bits_truncate(flags as u32),
                size: Some(size),
            })
        }
    }

    pub fn create_dir(self, path: &str) -> bool {
        let Some(mkdir) = self.raw.mkdir else {
            return false;
        };
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        unsafe { mkdir(path.as_ptr()) == 0 }
    }

    pub fn open_dir(self, path: &str, include_hidden: bool) -> Option<VfsDirectory> {
        let opendir = self.raw.opendir?;
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        let handle = unsafe { opendir(path.as_ptr(), include_hidden) };
        if handle.is_null() {
            None
        } else {
            Some(VfsDirectory {
                handle,
                raw: self.raw,
                closed: false,
                _not_send_sync: PhantomData,
            })
        }
    }

    /// `stat` with a 64-bit size. `None` if nothing is at `path`.
    pub fn stat_64(self, path: &str) -> Option<VfsMetadata64> {
        let stat_64 = self.raw.stat_64?;
        let path = sanitize_cstring(path);
        let mut size = 0i64;
        // SAFETY: `path` is a valid C string and `size` is a valid out-param.
        let flags = unsafe { stat_64(path.as_ptr(), &mut size) };
        (flags != 0).then(|| VfsMetadata64 {
            flags: VfsStatFlags::from_bits_truncate(flags as u32),
            size,
        })
    }

    /// `false` if `path` is missing or its file system cannot store a
    /// read-only state.
    pub fn set_readonly(self, path: &str, readonly: bool) -> bool {
        let Some(set_readonly) = self.raw.set_readonly else {
            return false;
        };
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        unsafe { set_readonly(path.as_ptr(), i32::from(readonly)) == 0 }
    }

    /// Whole seconds.
    pub fn modified_time(self, path: &str) -> Option<UnixTime> {
        let get_mtime = self.raw.get_mtime?;
        let path = sanitize_cstring(path);
        let mut mtime = 0i64;
        // SAFETY: `path` is a valid C string and `mtime` is a valid out-param.
        (unsafe { get_mtime(path.as_ptr(), &mut mtime) } == 0)
            .then_some(UnixTime::from_seconds(mtime))
    }

    /// Passes whole seconds; the frontend rounds them to the file system's
    /// resolution.
    pub fn set_modified_time(self, path: &str, time: UnixTime) -> bool {
        let Some(set_mtime) = self.raw.set_mtime else {
            return false;
        };
        let path = sanitize_cstring(path);
        // SAFETY: `path` is a valid C string for the duration of the call.
        unsafe { set_mtime(path.as_ptr(), time.seconds()) == 0 }
    }

    /// Starts copying a regular file to the full path `destination`, creating
    /// missing parent directories, and returns before moving any bytes.
    /// `None` if the copy cannot start, for example when `destination` exists
    /// without `VfsCopyFlag::Overwrite`.
    pub fn begin_copy(
        self,
        source: &str,
        destination: &str,
        flags: VfsCopyFlags,
    ) -> Option<VfsCopy> {
        let copy_begin = self.raw.copy_begin?;
        // A handle that cannot be stepped and closed would leak.
        self.raw.copy_step?;
        self.raw.copy_close?;
        let source = sanitize_cstring(source);
        let destination = sanitize_cstring(destination);
        // SAFETY: Both paths are valid C strings for the duration of the call.
        let handle = unsafe { copy_begin(source.as_ptr(), destination.as_ptr(), flags.bits()) };
        if handle.is_null() {
            None
        } else {
            Some(VfsCopy {
                handle,
                raw: self.raw,
                closed: false,
                _not_send_sync: PhantomData,
            })
        }
    }

    /// The identity of what `path` names now, following links.
    pub fn stat_identity(self, path: &str) -> VfsLookup<VfsFileIdentity> {
        let Some(stat_identity) = self.raw.stat_identity else {
            return VfsLookup::Unknown;
        };
        let path = sanitize_cstring(path);
        let mut identity = raw::retro_vfs_file_identity::default();
        // SAFETY: `path` is a valid C string and `identity` is a valid
        // out-param.
        let result = unsafe { stat_identity(path.as_ptr(), &mut identity) };
        VfsLookup::from_raw(result, || VfsFileIdentity::from_raw(identity))
    }

    /// The volume of what `path` names, following links.
    pub fn stat_volume(self, path: &str, queries: VfsVolumeQueries) -> VfsLookup<VfsVolume> {
        let Some(stat_volume) = self.raw.stat_volume else {
            return VfsLookup::Unknown;
        };
        let path = sanitize_cstring(path);
        let mut volume = raw::retro_vfs_volume::default();
        // SAFETY: `path` is a valid C string and `volume` is a valid out-param.
        let result = unsafe { stat_volume(path.as_ptr(), queries.bits(), &mut volume) };
        VfsLookup::from_raw(result, || VfsVolume::from_raw(volume))
    }
}

#[derive(Debug)]
pub struct VfsFile {
    handle: *mut raw::retro_vfs_file_handle,
    raw: raw::retro_vfs_interface,
    closed: bool,
    _not_send_sync: PhantomData<*mut ()>,
}

impl VfsFile {
    pub fn path(&self) -> Option<String> {
        let get_path = self.raw.get_path?;
        // SAFETY: `self.handle` is live while `self` is not closed.
        let path = unsafe { get_path(self.handle) };
        if path.is_null() {
            None
        } else {
            // SAFETY: Frontend returns a NUL-terminated path owned by the handle.
            Some(
                unsafe { CStr::from_ptr(path) }
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    pub fn size(&self) -> Option<i64> {
        let size = self.raw.size?;
        // SAFETY: `self.handle` is live while `self` is not closed.
        nonnegative_i64(unsafe { size(self.handle) })
    }

    pub fn truncate(&mut self, length: i64) -> bool {
        let Some(truncate) = self.raw.truncate else {
            return false;
        };
        // SAFETY: `self.handle` is live while `self` is not closed.
        unsafe { truncate(self.handle, length) == 0 }
    }

    pub fn tell(&self) -> Option<i64> {
        let tell = self.raw.tell?;
        // SAFETY: `self.handle` is live while `self` is not closed.
        nonnegative_i64(unsafe { tell(self.handle) })
    }

    pub fn seek(&mut self, offset: i64, position: VfsSeekPosition) -> Option<i64> {
        let seek = self.raw.seek?;
        // SAFETY: `self.handle` is live while `self` is not closed.
        nonnegative_i64(unsafe { seek(self.handle, offset, position.as_raw()) })
    }

    pub fn read(&mut self, buffer: &mut [u8]) -> Option<usize> {
        let read = self.raw.read?;
        // SAFETY: `buffer` is valid for writes of its length.
        nonnegative_i64(unsafe {
            read(
                self.handle,
                buffer.as_mut_ptr().cast::<std::ffi::c_void>(),
                buffer.len() as u64,
            )
        })
        .and_then(|value| usize::try_from(value).ok())
    }

    pub fn write(&mut self, buffer: &[u8]) -> Option<usize> {
        let write = self.raw.write?;
        // SAFETY: `buffer` is valid for reads of its length.
        nonnegative_i64(unsafe {
            write(
                self.handle,
                buffer.as_ptr().cast::<std::ffi::c_void>(),
                buffer.len() as u64,
            )
        })
        .and_then(|value| usize::try_from(value).ok())
    }

    pub fn flush(&mut self) -> bool {
        let Some(flush) = self.raw.flush else {
            return false;
        };
        // SAFETY: `self.handle` is live while `self` is not closed.
        unsafe { flush(self.handle) == 0 }
    }

    /// Reads at `offset` without moving the position. Sees the file as it is
    /// on disk, so unflushed writes may be missing. `None` on an error or
    /// where the frontend has no positional I/O for this file; then `seek`
    /// and `read` instead.
    pub fn read_at(&self, buffer: &mut [u8], offset: u64) -> Option<usize> {
        let read_at = self.raw.read_at?;
        let offset = i64::try_from(offset).ok()?;
        // SAFETY: `self.handle` is live and `buffer` is valid for writes of
        // its length.
        let read = unsafe {
            read_at(
                self.handle,
                buffer.as_mut_ptr().cast::<c_void>(),
                buffer.len() as u64,
                offset,
            )
        };
        usize::try_from(read).ok()
    }

    /// Writes at `offset` without moving the position. `None` on an error or
    /// where the frontend has no positional I/O for this file.
    pub fn write_at(&self, buffer: &[u8], offset: u64) -> Option<usize> {
        self.write_at_raw(buffer, i64::try_from(offset).ok()?)
    }

    /// Appends `buffer` whole after any earlier append, whichever thread it
    /// came from. Appends start at the end of the file as it was opened, so
    /// write a file that is appended to with this call only.
    pub fn append(&self, buffer: &[u8]) -> Option<usize> {
        self.write_at_raw(buffer, raw::RETRO_VFS_WRITE_AT_APPEND)
    }

    fn write_at_raw(&self, buffer: &[u8], offset: i64) -> Option<usize> {
        let write_at = self.raw.write_at?;
        // SAFETY: `self.handle` is live and `buffer` is valid for reads of its
        // length.
        let written = unsafe {
            write_at(
                self.handle,
                buffer.as_ptr().cast::<c_void>(),
                buffer.len() as u64,
                offset,
            )
        };
        usize::try_from(written).ok()
    }

    /// Lends up to `len` bytes at the position from the frontend's mapping or
    /// read-ahead and moves the position past them. Empty at the end of the
    /// file. `None` where nothing can be lent; then `read` instead.
    pub fn view(&mut self, len: usize) -> Option<&[u8]> {
        let view = self.raw.view?;
        let mut data: *const u8 = ptr::null();
        // SAFETY: `self.handle` is live and `data` is a valid out-param.
        let lent = unsafe { view(self.handle, len as u64, &mut data) };
        let lent = usize::try_from(lent).ok()?.min(len);
        if lent == 0 {
            return Some(&[]);
        }
        if data.is_null() {
            return None;
        }
        // SAFETY: The frontend lends `lent` bytes at `data` until the next
        // call on this file, which the `&mut self` borrow rules out.
        Some(unsafe { slice::from_raw_parts(data, lent) })
    }

    /// Maps the whole file read-only; a second call returns the same mapping.
    /// `None` where the file cannot be mapped, such as an empty file or one
    /// opened for writing. Map only files nothing else changes: a read past
    /// the end of a file shortened while mapped faults.
    pub fn map(&self) -> Option<&[u8]> {
        let map = self.raw.map?;
        let mut len = 0i64;
        // SAFETY: `self.handle` is live and `len` is a valid out-param.
        let data = unsafe { map(self.handle, &mut len) };
        let len = usize::try_from(len).ok()?;
        if data.is_null() || len == 0 {
            return None;
        }
        // SAFETY: The handle owns the mapping until it is closed, which takes
        // `self` by value.
        Some(unsafe { slice::from_raw_parts(data, len) })
    }

    /// `None` where the handle cannot tell, such as a `cdrom://` or network
    /// path.
    pub fn identity(&self) -> Option<VfsFileIdentity> {
        let identity = self.raw.identity?;
        let mut raw_identity = raw::retro_vfs_file_identity::default();
        // SAFETY: `self.handle` is live and `raw_identity` is a valid
        // out-param.
        unsafe { identity(self.handle, &mut raw_identity) }
            .then(|| VfsFileIdentity::from_raw(raw_identity))
    }

    /// `None` where any part in `queries` cannot be told. A kind never told
    /// is `None` and does not fail the call.
    pub fn volume(&self, queries: VfsVolumeQueries) -> Option<VfsVolume> {
        let volume = self.raw.volume?;
        let mut raw_volume = raw::retro_vfs_volume::default();
        // SAFETY: `self.handle` is live and `raw_volume` is a valid out-param.
        unsafe { volume(self.handle, queries.bits(), &mut raw_volume) }
            .then(|| VfsVolume::from_raw(raw_volume))
    }

    /// The fs-verity digest of a sealed file; the kernel checks every read
    /// against it. `None` if the file is not sealed or the frontend cannot
    /// tell.
    pub fn verity_digest(&self) -> Option<Vec<u8>> {
        let verity_measure = self.raw.verity_measure?;
        let mut digest = vec![0u8; raw::RETRO_VFS_VERITY_MAX];
        // SAFETY: `self.handle` is live and `digest` is valid for writes of
        // its length.
        let len = unsafe { verity_measure(self.handle, digest.as_mut_ptr(), digest.len()) };
        if len == 0 || len > digest.len() {
            return None;
        }
        digest.truncate(len);
        Some(digest)
    }

    /// Seals the file with fs-verity (SHA-256, 4 KiB blocks): it can then
    /// only be read and removed. The file must be open for reading, and
    /// nothing may have it open for writing.
    pub fn enable_verity(&self) -> VfsVerityStatus {
        let Some(verity_enable) = self.raw.verity_enable else {
            return VfsVerityStatus::Unsupported;
        };
        // SAFETY: `self.handle` is live while `self` is not closed.
        match unsafe { verity_enable(self.handle) } {
            1 => VfsVerityStatus::Sealed,
            0 => VfsVerityStatus::Unsupported,
            _ => VfsVerityStatus::Failed,
        }
    }

    pub fn close(mut self) -> bool {
        self.close_inner()
    }

    fn close_inner(&mut self) -> bool {
        if self.closed {
            return true;
        }
        self.closed = true;
        let Some(close) = self.raw.close else {
            return false;
        };
        // SAFETY: We mark the handle closed before calling the frontend so Drop
        // cannot close it twice even if the frontend reports failure.
        unsafe { close(self.handle) == 0 }
    }
}

impl Drop for VfsFile {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

#[derive(Debug)]
pub struct VfsDirectory {
    handle: *mut raw::retro_vfs_dir_handle,
    raw: raw::retro_vfs_interface,
    closed: bool,
    _not_send_sync: PhantomData<*mut ()>,
}

impl VfsDirectory {
    pub fn read_next(&mut self) -> bool {
        let Some(readdir) = self.raw.readdir else {
            return false;
        };
        // SAFETY: `self.handle` is live while `self` is not closed.
        unsafe { readdir(self.handle) }
    }

    pub fn entry_name(&self) -> Option<String> {
        let get_name = self.raw.dirent_get_name?;
        // SAFETY: `self.handle` is live while `self` is not closed.
        let name = unsafe { get_name(self.handle) };
        if name.is_null() {
            None
        } else {
            // SAFETY: The returned name is valid until the next read/close.
            Some(
                unsafe { CStr::from_ptr(name) }
                    .to_string_lossy()
                    .into_owned(),
            )
        }
    }

    pub fn entry_is_dir(&self) -> bool {
        let Some(is_dir) = self.raw.dirent_is_dir else {
            return false;
        };
        // SAFETY: `self.handle` is live while `self` is not closed.
        unsafe { is_dir(self.handle) }
    }

    /// The current entry's metadata, without opening it or building its
    /// path. Valid after a `read_next` that returned `true`. `None` if the
    /// frontend cannot tell.
    pub fn entry_metadata(&self) -> Option<VfsEntryMetadata> {
        let dirent_stat = self.raw.dirent_stat?;
        let mut size = 0i64;
        let mut mtime = 0i64;
        // SAFETY: `self.handle` is live and both out-params are valid.
        let flags = unsafe { dirent_stat(self.handle, &mut size, &mut mtime) };
        (flags != 0).then(|| VfsEntryMetadata {
            flags: VfsStatFlags::from_bits_truncate(flags as u32),
            size,
            modified: UnixTime::from_seconds(mtime),
        })
    }

    pub fn close(mut self) -> bool {
        self.close_inner()
    }

    fn close_inner(&mut self) -> bool {
        if self.closed {
            return true;
        }
        self.closed = true;
        let Some(closedir) = self.raw.closedir else {
            return false;
        };
        // SAFETY: We mark closed before the frontend invalidates the handle.
        unsafe { closedir(self.handle) == 0 }
    }
}

impl Drop for VfsDirectory {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

/// A file copy from VFS v5, advanced one bounded step at a time. Dropping it
/// cancels an unfinished copy and removes the partial destination.
#[derive(Debug)]
pub struct VfsCopy {
    handle: *mut raw::retro_vfs_copy_handle,
    raw: raw::retro_vfs_interface,
    closed: bool,
    _not_send_sync: PhantomData<*mut ()>,
}

impl VfsCopy {
    /// Moves at most `max_bytes`, or a frontend default sized for a frame
    /// loop if 0. May finish early, for example with a file-system clone.
    pub fn step(&mut self, max_bytes: u64) -> VfsCopyProgress {
        let mut bytes_done = 0i64;
        let mut bytes_total = 0i64;
        let status = match self.raw.copy_step {
            // SAFETY: `self.handle` is live while `self` is not closed, and
            // both out-params are valid.
            Some(copy_step) => unsafe {
                copy_step(
                    self.handle,
                    i64::try_from(max_bytes).unwrap_or(i64::MAX),
                    &mut bytes_done,
                    &mut bytes_total,
                )
            },
            None => raw::RETRO_VFS_COPY_FAILED,
        };
        VfsCopyProgress {
            status: VfsCopyStatus::from_raw(status),
            bytes_done,
            bytes_total,
        }
    }

    /// Releases the copy, cancelling it if it is still running. `true` if it
    /// had completed.
    pub fn close(mut self) -> bool {
        self.close_inner()
    }

    fn close_inner(&mut self) -> bool {
        if self.closed {
            return true;
        }
        self.closed = true;
        let Some(copy_close) = self.raw.copy_close else {
            return false;
        };
        // SAFETY: We mark closed first so Drop cannot release the handle twice.
        unsafe { copy_close(self.handle) == 0 }
    }
}

impl Drop for VfsCopy {
    fn drop(&mut self) {
        let _ = self.close_inner();
    }
}

fn nonnegative_i64(value: i64) -> Option<i64> {
    (value >= 0).then_some(value)
}

/// # Safety
///
/// `value` must be null or a valid C string.
unsafe fn owned_c_string(value: *const c_char) -> Option<String> {
    if value.is_null() {
        None
    } else {
        // SAFETY: Guaranteed by the caller.
        Some(
            unsafe { CStr::from_ptr(value) }
                .to_string_lossy()
                .into_owned(),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::{AtomicU32, Ordering};

    #[test]
    fn vfs_flags_encode_libretro_values() {
        let access = VfsFileAccessFlags::from(VfsFileAccess::Read)
            | VfsFileAccess::Write
            | VfsFileAccess::UpdateExisting;
        assert_eq!(
            access.bits(),
            raw::RETRO_VFS_FILE_ACCESS_READ_WRITE | raw::RETRO_VFS_FILE_ACCESS_UPDATE_EXISTING
        );
        assert_eq!(
            VfsFileAccessHints::from(VfsFileAccessHint::FrequentAccess).bits(),
            raw::RETRO_VFS_FILE_ACCESS_HINT_FREQUENT_ACCESS
        );
        assert_eq!(
            VfsFileAccessHints::from(VfsFileAccessHint::SequentialBulk).bits(),
            raw::RETRO_VFS_FILE_ACCESS_HINT_SEQUENTIAL_BULK
        );
        assert_eq!(
            VfsStatFlags::from(VfsStatFlag::Readonly).bits(),
            raw::RETRO_VFS_STAT_IS_READONLY
        );
        assert_eq!(
            VfsSeekPosition::End.as_raw(),
            raw::RETRO_VFS_SEEK_POSITION_END
        );
        assert_eq!(
            (VfsStatFlags::from(VfsStatFlag::Valid) | VfsStatFlag::Directory).bits(),
            raw::RETRO_VFS_STAT_IS_VALID | raw::RETRO_VFS_STAT_IS_DIRECTORY
        );
        assert_eq!(
            VfsCopyFlags::from(VfsCopyFlag::Overwrite).bits(),
            raw::RETRO_VFS_COPY_OVERWRITE
        );
        assert_eq!(
            VfsVolumeQueries::all().bits(),
            raw::RETRO_VFS_VOLUME_WANT_FLAGS
                | raw::RETRO_VFS_VOLUME_WANT_MOUNT
                | raw::RETRO_VFS_VOLUME_WANT_KIND
        );
        for status in [
            VfsCopyStatus::Running,
            VfsCopyStatus::Done,
            VfsCopyStatus::Failed,
            VfsCopyStatus::Unknown(7),
        ] {
            assert_eq!(VfsCopyStatus::from_raw(status.as_raw()), status);
        }
        for file_type in [
            VfsFileType::Regular,
            VfsFileType::Directory,
            VfsFileType::Other,
            VfsFileType::Unknown(9),
        ] {
            assert_eq!(VfsFileType::from_raw(file_type.as_raw()), file_type);
        }
        assert_eq!(VfsVolumeKind::from_raw(0), None);
        assert_eq!(
            VfsVolumeKind::from_raw(VfsVolumeKind::Ram.as_raw()),
            Some(VfsVolumeKind::Ram)
        );
    }

    static FILE_BYTES: [u8; 6] = *b"abcdef";
    static COPY_CLOSES: AtomicU32 = AtomicU32::new(0);

    fn path_of(path: *const c_char) -> String {
        unsafe { CStr::from_ptr(path) }
            .to_string_lossy()
            .into_owned()
    }

    fn sample_identity() -> raw::retro_vfs_file_identity {
        raw::retro_vfs_file_identity {
            dev: 3,
            size: 6,
            mtime: 1_700_000_000,
            ctime: 0,
            mtime_nsec: 5,
            ctime_nsec: 0,
            id: [7; 16],
            uid: 1000,
            gid: 100,
            perm: 0o644,
            file_type: raw::RETRO_VFS_IDENTITY_REGULAR,
            flags: raw::RETRO_VFS_IDENTITY_HAS_OWNER,
        }
    }

    unsafe extern "C" fn stat_64(_path: *const c_char, size: *mut i64) -> i32 {
        unsafe { *size = 1 << 33 };
        (raw::RETRO_VFS_STAT_IS_VALID | raw::RETRO_VFS_STAT_IS_READONLY) as i32
    }

    unsafe extern "C" fn set_readonly(_path: *const c_char, readonly: i32) -> i32 {
        if readonly == 1 { 0 } else { -1 }
    }

    unsafe extern "C" fn get_mtime(_path: *const c_char, mtime: *mut i64) -> i32 {
        unsafe { *mtime = -5 };
        0
    }

    unsafe extern "C" fn set_mtime(_path: *const c_char, mtime: i64) -> i32 {
        if mtime == 1_700_000_000 { 0 } else { -1 }
    }

    unsafe extern "C" fn copy_begin(
        source: *const c_char,
        destination: *const c_char,
        flags: u32,
    ) -> *mut raw::retro_vfs_copy_handle {
        assert_eq!(path_of(destination), "/saves/copy.srm");
        assert_eq!(flags, raw::RETRO_VFS_COPY_OVERWRITE);
        if path_of(source) == "/missing" {
            ptr::null_mut()
        } else {
            ptr::dangling_mut()
        }
    }

    unsafe extern "C" fn copy_step(
        _handle: *mut raw::retro_vfs_copy_handle,
        max_bytes: i64,
        bytes_done: *mut i64,
        bytes_total: *mut i64,
    ) -> i32 {
        let done = if max_bytes == 0 { 8192 } else { max_bytes };
        unsafe {
            *bytes_done = done;
            *bytes_total = 8192;
        }
        if done == 8192 {
            raw::RETRO_VFS_COPY_DONE
        } else {
            raw::RETRO_VFS_COPY_RUNNING
        }
    }

    unsafe extern "C" fn copy_close(_handle: *mut raw::retro_vfs_copy_handle) -> i32 {
        COPY_CLOSES.fetch_add(1, Ordering::SeqCst);
        0
    }

    unsafe extern "C" fn dirent_stat(
        _dirstream: *mut raw::retro_vfs_dir_handle,
        size: *mut i64,
        mtime: *mut i64,
    ) -> i32 {
        unsafe {
            *size = 12;
            *mtime = 1_600_000_000;
        }
        raw::RETRO_VFS_STAT_IS_VALID as i32
    }

    unsafe extern "C" fn read_at(
        _stream: *mut raw::retro_vfs_file_handle,
        out: *mut c_void,
        len: u64,
        offset: i64,
    ) -> i64 {
        let start = offset as usize;
        let len = (len as usize).min(FILE_BYTES.len() - start);
        unsafe {
            ptr::copy_nonoverlapping(FILE_BYTES[start..].as_ptr(), out.cast::<u8>(), len);
        }
        len as i64
    }

    unsafe extern "C" fn write_at(
        _stream: *mut raw::retro_vfs_file_handle,
        _data: *const c_void,
        len: u64,
        offset: i64,
    ) -> i64 {
        match offset {
            raw::RETRO_VFS_WRITE_AT_APPEND => len as i64,
            2 => 1,
            _ => -1,
        }
    }

    unsafe extern "C" fn view(
        _stream: *mut raw::retro_vfs_file_handle,
        len: u64,
        data: *mut *const u8,
    ) -> i64 {
        unsafe { *data = FILE_BYTES.as_ptr() };
        len.min(FILE_BYTES.len() as u64) as i64
    }

    unsafe extern "C" fn map(_stream: *mut raw::retro_vfs_file_handle, len: *mut i64) -> *const u8 {
        unsafe { *len = FILE_BYTES.len() as i64 };
        FILE_BYTES.as_ptr()
    }

    unsafe extern "C" fn identity(
        _stream: *mut raw::retro_vfs_file_handle,
        id: *mut raw::retro_vfs_file_identity,
    ) -> bool {
        unsafe { *id = sample_identity() };
        true
    }

    unsafe extern "C" fn stat_identity(
        path: *const c_char,
        id: *mut raw::retro_vfs_file_identity,
    ) -> i32 {
        match path_of(path).as_str() {
            "/missing" => 0,
            "/denied" => -1,
            _ => {
                unsafe { *id = sample_identity() };
                1
            }
        }
    }

    unsafe extern "C" fn volume(
        _stream: *mut raw::retro_vfs_file_handle,
        want: u32,
        vol: *mut raw::retro_vfs_volume,
    ) -> bool {
        assert_eq!(want, VfsVolumeQueries::all().bits());
        unsafe {
            *vol = raw::retro_vfs_volume {
                mount: 42,
                kind: raw::RETRO_VFS_VOLUME_REMOVABLE,
                flags: raw::RETRO_VFS_VOLUME_READ_ONLY | raw::RETRO_VFS_VOLUME_MOUNT,
            }
        };
        true
    }

    unsafe extern "C" fn stat_volume(
        path: *const c_char,
        _want: u32,
        vol: *mut raw::retro_vfs_volume,
    ) -> i32 {
        if path_of(path) == "/missing" {
            return 0;
        }
        unsafe {
            *vol = raw::retro_vfs_volume {
                mount: 0,
                kind: 0,
                flags: raw::RETRO_VFS_VOLUME_CTIME_KEPT,
            }
        };
        1
    }

    unsafe extern "C" fn verity_measure(
        _stream: *mut raw::retro_vfs_file_handle,
        digest: *mut u8,
        cap: usize,
    ) -> usize {
        assert_eq!(cap, raw::RETRO_VFS_VERITY_MAX);
        unsafe { ptr::write_bytes(digest, 0xab, 32) };
        32
    }

    unsafe extern "C" fn verity_enable(_stream: *mut raw::retro_vfs_file_handle) -> i32 {
        0
    }

    fn v7_table() -> raw::retro_vfs_interface {
        raw::retro_vfs_interface {
            stat_64: Some(stat_64),
            set_readonly: Some(set_readonly),
            get_mtime: Some(get_mtime),
            set_mtime: Some(set_mtime),
            copy_begin: Some(copy_begin),
            copy_step: Some(copy_step),
            copy_close: Some(copy_close),
            dirent_stat: Some(dirent_stat),
            read_at: Some(read_at),
            write_at: Some(write_at),
            view: Some(view),
            map: Some(map),
            identity: Some(identity),
            stat_identity: Some(stat_identity),
            volume: Some(volume),
            stat_volume: Some(stat_volume),
            verity_measure: Some(verity_measure),
            verity_enable: Some(verity_enable),
            ..Default::default()
        }
    }

    fn file(table: raw::retro_vfs_interface) -> VfsFile {
        VfsFile {
            handle: ptr::dangling_mut(),
            raw: table,
            closed: false,
            _not_send_sync: PhantomData,
        }
    }

    #[test]
    fn frontend_tables_are_copied_only_up_to_their_version() {
        let table = v7_table();
        let copy = |version| unsafe {
            VfsInterface::from_frontend(VfsInterfaceVersion::new(version), &table).raw
        };

        assert!(copy(3).stat_64.is_none());
        assert!(copy(4).stat_64.is_some());
        assert!(copy(4).set_readonly.is_none());
        assert!(copy(5).dirent_stat.is_some());
        assert!(copy(5).read_at.is_none());
        assert!(copy(6).write_at.is_some());
        assert!(copy(6).view.is_none());
        assert!(copy(7).verity_enable.is_some());
        assert!(copy(8).verity_enable.is_some());
    }

    #[test]
    fn vfs_v4_and_v5_path_calls_return_rust_values() {
        let vfs = VfsInterface::new(VfsInterfaceVersion::new(7), v7_table());

        assert_eq!(
            vfs.stat_64("/content.iso"),
            Some(VfsMetadata64 {
                flags: VfsStatFlag::Valid | VfsStatFlag::Readonly,
                size: 1 << 33,
            })
        );
        assert!(vfs.set_readonly("/saves/game.srm", true));
        assert!(!vfs.set_readonly("/saves/game.srm", false));
        assert_eq!(
            vfs.modified_time("/saves/game.srm"),
            Some(UnixTime::from_seconds(-5))
        );
        assert!(vfs.set_modified_time("/saves/game.srm", UnixTime::new(1_700_000_000, 999)));

        let directory = VfsDirectory {
            handle: ptr::dangling_mut(),
            raw: v7_table(),
            closed: false,
            _not_send_sync: PhantomData,
        };
        assert_eq!(
            directory.entry_metadata(),
            Some(VfsEntryMetadata {
                flags: VfsStatFlag::Valid.into(),
                size: 12,
                modified: UnixTime::from_seconds(1_600_000_000),
            })
        );
    }

    #[test]
    fn vfs_copies_step_and_close_exactly_once() {
        let vfs = VfsInterface::new(VfsInterfaceVersion::new(7), v7_table());
        let overwrite = VfsCopyFlags::from(VfsCopyFlag::Overwrite);
        let closes = COPY_CLOSES.load(Ordering::SeqCst);

        assert!(
            vfs.begin_copy("/missing", "/saves/copy.srm", overwrite)
                .is_none()
        );

        let mut copy = vfs
            .begin_copy("/saves/game.srm", "/saves/copy.srm", overwrite)
            .expect("copy should start");
        assert_eq!(
            copy.step(4096),
            VfsCopyProgress {
                status: VfsCopyStatus::Running,
                bytes_done: 4096,
                bytes_total: 8192,
            }
        );
        assert_eq!(copy.step(0).status, VfsCopyStatus::Done);
        assert!(copy.close());

        drop(
            vfs.begin_copy("/saves/game.srm", "/saves/copy.srm", overwrite)
                .expect("copy should start"),
        );
        assert_eq!(COPY_CLOSES.load(Ordering::SeqCst), closes + 2);
    }

    #[test]
    fn vfs_v6_and_v7_file_calls_return_rust_values() {
        let mut file = file(v7_table());

        let mut buffer = [0u8; 3];
        assert_eq!(file.read_at(&mut buffer, 2), Some(3));
        assert_eq!(&buffer, b"cde");
        assert_eq!(file.read_at(&mut buffer, u64::MAX), None);
        assert_eq!(file.write_at(b"x", 2), Some(1));
        assert_eq!(file.write_at(b"x", 3), None);
        assert_eq!(file.append(b"log line"), Some(8));

        assert_eq!(file.view(4), Some(&b"abcd"[..]));
        assert_eq!(file.view(0), Some(&[][..]));
        assert_eq!(file.map(), Some(&FILE_BYTES[..]));

        let identity = file.identity().expect("identity should be told");
        assert_eq!(
            identity,
            VfsFileIdentity {
                device: 3,
                file_id: [7; 16],
                size: 6,
                modified: UnixTime::new(1_700_000_000, 5),
                changed: None,
                file_type: VfsFileType::Regular,
                owner: Some(VfsFileOwner {
                    uid: 1000,
                    gid: 100,
                    mode: 0o644,
                }),
            }
        );
        assert!(identity.same_file(&VfsFileIdentity {
            size: 0,
            ..identity
        }));
        assert!(!identity.same_file(&VfsFileIdentity {
            device: 4,
            ..identity
        }));

        assert_eq!(
            file.volume(VfsVolumeQueries::all()),
            Some(VfsVolume {
                flags: VfsVolumeFlag::ReadOnly.into(),
                mount: Some(42),
                kind: Some(VfsVolumeKind::Removable),
            })
        );
        assert_eq!(file.verity_digest(), Some(vec![0xab; 32]));
        assert_eq!(file.enable_verity(), VfsVerityStatus::Unsupported);
    }

    #[test]
    fn vfs_path_lookups_tell_missing_from_unknown() {
        let vfs = VfsInterface::new(VfsInterfaceVersion::new(7), v7_table());

        assert!(matches!(
            vfs.stat_identity("/content.iso"),
            VfsLookup::Found(VfsFileIdentity {
                file_type: VfsFileType::Regular,
                ..
            })
        ));
        assert_eq!(vfs.stat_identity("/missing"), VfsLookup::Missing);
        assert_eq!(vfs.stat_identity("/denied"), VfsLookup::Unknown);
        assert_eq!(
            vfs.stat_volume("/content.iso", VfsVolumeQuery::Flags.into()),
            VfsLookup::Found(VfsVolume {
                flags: VfsVolumeFlag::CtimeKept.into(),
                mount: None,
                kind: None,
            })
        );
        assert_eq!(
            vfs.stat_volume("/missing", VfsVolumeQueries::empty())
                .found(),
            None
        );

        let v3 = VfsInterface::new(
            VfsInterfaceVersion::new(3),
            raw::retro_vfs_interface::default(),
        );
        assert_eq!(v3.stat_identity("/content.iso"), VfsLookup::Unknown);
        assert_eq!(
            file(raw::retro_vfs_interface::default()).enable_verity(),
            VfsVerityStatus::Unsupported
        );
    }
}
