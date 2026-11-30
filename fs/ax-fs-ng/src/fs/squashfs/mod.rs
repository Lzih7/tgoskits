mod image;

use alloc::{
    string::String,
    sync::{Arc, Weak},
    vec::Vec,
};
use core::{any::Any, fmt};

use axfs_ng_vfs::{
    DirEntry, DirEntrySink, DirNode, DirNodeOps, DirectoryCursor, FileNode, FileNodeOps,
    Filesystem, FilesystemMountLease, FilesystemOps, Metadata, MetadataUpdate, NodeFlags, NodeOps,
    NodePermission, NodeType, Reference, RenameOptions, StatFs, VfsError, VfsResult, WeakDirEntry,
    XattrOps, XattrSetMode,
};
use axpoll::{IoEvents, Pollable, SharedRegistrationSink};

use self::image::{Image, Inode, InodeData};
use crate::{
    file::FileBackend,
    os::sync::{Mutex, RawSpinLock},
};

const READ_ONLY: VfsError = VfsError::ReadOnlyFilesystem;

struct SquashFs {
    self_ref: Weak<Self>,
    image: Image,
    root_inode: Inode,
    root: RawSpinLock<Option<WeakDirEntry>>,
    mount_lease: Mutex<Weak<SquashFsMountLease>>,
    // Retain the loop binding across unmount while readers hold any inode.
    _lease: alloc::boxed::Box<dyn Send + Sync>,
}

pub(super) fn open(
    source: FileBackend,
    lease: impl Send + Sync + 'static,
) -> VfsResult<Filesystem> {
    let image = Image::open(source)?;
    let root_inode = image.inode(image.root)?;
    if root_inode.metadata.node_type != NodeType::Directory {
        return Err(VfsError::FilesystemCorrupted);
    }
    Ok(Filesystem::new(Arc::new_cyclic(|this| SquashFs {
        self_ref: this.clone(),
        image,
        root_inode,
        root: RawSpinLock::new(None),
        mount_lease: Mutex::new(Weak::new()),
        _lease: alloc::boxed::Box::new(lease),
    })))
}

impl fmt::Debug for SquashFs {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SquashFs").finish_non_exhaustive()
    }
}

#[derive(Debug)]
struct SquashFsMountLease(Arc<SquashFs>);

impl FilesystemMountLease for SquashFsMountLease {}

impl Drop for SquashFsMountLease {
    fn drop(&mut self) {
        let installed = self.0.mount_lease.lock();
        if installed.strong_count() != 0 {
            return;
        }
        // Page-cache records retain the inode, which owns the loop binding.
        // Retire them only after the last mount and its open locations leave.
        if let Err(error) = crate::file::retire_filesystem_cache(&*self.0) {
            log::error!("failed to retire final SquashFS mount cache: {error:?}");
        }
        let root = self
            .0
            .root
            .lock_irqsave()
            .as_ref()
            .and_then(WeakDirEntry::upgrade);
        if let Some(root) = root {
            root.as_dir()
                .expect("SquashFS root directory")
                .clear_cached_entries();
        }
    }
}

impl FilesystemOps for SquashFs {
    fn name(&self) -> &str {
        "squashfs"
    }

    fn is_readonly(&self) -> bool {
        true
    }

    fn remount_read_write(&self) -> VfsResult<()> {
        Err(READ_ONLY)
    }

    fn mount_lease(&self) -> Option<Arc<dyn FilesystemMountLease>> {
        let mut installed = self.mount_lease.lock();
        if let Some(lease) = installed.upgrade() {
            return Some(lease);
        }
        let lease = Arc::new(SquashFsMountLease(
            self.self_ref.upgrade().expect("live SquashFS owner"),
        ));
        *installed = Arc::downgrade(&lease);
        Some(lease)
    }

    fn root_dir(&self) -> DirEntry {
        if let Some(root) = self
            .root
            .lock_irqsave()
            .as_ref()
            .and_then(WeakDirEntry::upgrade)
        {
            return root;
        }
        let fs = self.self_ref.upgrade().expect("live SquashFS owner");
        let inode = self.root_inode.clone();
        let root = DirEntry::new_dir(
            |entry| {
                DirNode::new(Arc::new(SquashNode {
                    fs,
                    inode,
                    entry: Some(entry),
                }))
            },
            Reference::root(),
        );
        let mut cache = self.root.lock_irqsave();
        if let Some(published) = cache.as_ref().and_then(WeakDirEntry::upgrade) {
            return published;
        }
        *cache = Some(root.downgrade());
        root
    }

    fn stat(&self) -> VfsResult<StatFs> {
        let block_size = u64::from(self.image.block_size);
        Ok(StatFs {
            fs_type: 0x7371_7368,
            block_size: self.image.block_size,
            blocks: self.image.bytes_used.div_ceil(block_size),
            blocks_free: 0,
            blocks_available: 0,
            file_count: u64::from(self.image.inode_count),
            free_file_count: 0,
            name_length: 256,
            fragment_size: self.image.block_size,
            mount_flags: 0,
        })
    }
}

struct SquashNode {
    fs: Arc<SquashFs>,
    inode: Inode,
    entry: Option<WeakDirEntry>,
}

impl NodeOps for SquashNode {
    fn inode(&self) -> u64 {
        self.inode.metadata.inode
    }

    fn metadata(&self) -> VfsResult<Metadata> {
        Ok(self.inode.metadata.clone())
    }

    fn update_metadata(&self, _: MetadataUpdate) -> VfsResult<()> {
        Err(READ_ONLY)
    }

    fn filesystem(&self) -> &dyn FilesystemOps {
        &*self.fs
    }

    fn sync(&self, _: bool) -> VfsResult<()> {
        Ok(())
    }

    fn into_any(self: Arc<Self>) -> Arc<dyn Any + Send + Sync> {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::BLOCKING
    }

    fn xattr_ops(&self) -> Option<&dyn XattrOps> {
        Some(self)
    }
}

impl DirNodeOps for SquashNode {
    fn read_dir(&self, cursor: DirectoryCursor, sink: &mut dyn DirEntrySink) -> VfsResult<usize> {
        let InodeData::Directory { parent, .. } = self.inode.data else {
            return Err(VfsError::NotADirectory);
        };
        let mut count = 0;
        let mut at = 0;
        let mut emit = |name: &[u8], inode, kind| {
            at += 1;
            if at <= cursor.offset() {
                return true;
            }
            if !sink.accept(name, inode, kind, DirectoryCursor::new(at)) {
                return false;
            }
            count += 1;
            true
        };
        let parent = if self
            .entry
            .as_ref()
            .and_then(WeakDirEntry::upgrade)
            .is_some_and(|entry| entry.parent().is_none())
        {
            self.inode()
        } else {
            u64::from(parent)
        };
        if emit(b".", self.inode(), NodeType::Directory) && emit(b"..", parent, NodeType::Directory)
        {
            self.fs.image.directory(&self.inode, |child| {
                emit(&child.name, u64::from(child.inode), child.kind)
            })?;
        }
        Ok(count)
    }

    fn directory_end_cursor(&self) -> VfsResult<DirectoryCursor> {
        let mut count = 2;
        self.fs.image.directory(&self.inode, |_| {
            count += 1;
            true
        })?;
        Ok(DirectoryCursor::new(count))
    }

    fn lookup(&self, name: &str) -> VfsResult<DirEntry> {
        let mut found = None;
        self.fs.image.directory(&self.inode, |child| {
            if child.name != name.as_bytes() {
                return true;
            }
            found = Some(child);
            false
        })?;
        let found = found.ok_or(VfsError::NotFound)?;
        let inode = self.fs.image.inode(found.reference)?;
        if inode.metadata.inode != u64::from(found.inode) || inode.metadata.node_type != found.kind
        {
            return Err(VfsError::FilesystemCorrupted);
        }
        let fs = self.fs.clone();
        let reference = Reference::new(
            self.entry.as_ref().and_then(WeakDirEntry::upgrade),
            String::from(name),
        );
        Ok(if found.kind == NodeType::Directory {
            DirEntry::new_dir(
                |entry| {
                    DirNode::new(Arc::new(Self {
                        fs,
                        inode,
                        entry: Some(entry),
                    }))
                },
                reference,
            )
        } else {
            DirEntry::new_file(
                FileNode::new(Arc::new(Self {
                    fs,
                    inode,
                    entry: None,
                })),
                found.kind,
                reference,
            )
        })
    }

    fn create(
        &self,
        _: &str,
        _: NodeType,
        _: NodePermission,
        _: u32,
        _: u32,
    ) -> VfsResult<DirEntry> {
        Err(READ_ONLY)
    }

    fn create_symlink(
        &self,
        _: &str,
        _: &str,
        _: NodePermission,
        _: u32,
        _: u32,
    ) -> VfsResult<DirEntry> {
        Err(READ_ONLY)
    }

    fn link(&self, _: &str, _: &DirEntry) -> VfsResult<DirEntry> {
        Err(READ_ONLY)
    }

    fn unlink(&self, _: &str, _: bool) -> VfsResult<()> {
        Err(READ_ONLY)
    }

    fn rename(&self, _: &str, _: &DirNode, _: &str, _: RenameOptions) -> VfsResult<()> {
        Err(READ_ONLY)
    }
}

impl Pollable for SquashNode {
    fn poll(&self) -> IoEvents {
        IoEvents::IN | IoEvents::OUT
    }

    unsafe fn register_shared(&self, _: &mut dyn SharedRegistrationSink, _: IoEvents) {}
}

impl FileNodeOps for SquashNode {
    fn read_at(&self, buf: &mut [u8], offset: u64) -> VfsResult<usize> {
        match &self.inode.data {
            InodeData::File { .. } => self.fs.image.read_file(&self.inode, offset, buf),
            InodeData::Symlink(target) => {
                let start = offset.min(target.len() as u64) as usize;
                let bytes = &target[start..];
                let len = bytes.len().min(buf.len());
                buf[..len].copy_from_slice(&bytes[..len]);
                Ok(len)
            }
            _ => Err(VfsError::InvalidInput),
        }
    }

    fn write_at(&self, _: &[u8], _: u64) -> VfsResult<usize> {
        Err(READ_ONLY)
    }

    fn append(&self, _: &[u8]) -> VfsResult<(usize, u64)> {
        Err(READ_ONLY)
    }

    fn set_len(&self, _: u64) -> VfsResult<()> {
        Err(READ_ONLY)
    }
}

impl XattrOps for SquashNode {
    fn get_xattr(&self, name: &[u8]) -> VfsResult<Vec<u8>> {
        self.fs.image.find_xattr(&self.inode, name)
    }

    fn list_xattrs(&self) -> VfsResult<Vec<Vec<u8>>> {
        self.fs.image.list_xattrs(&self.inode)
    }

    fn set_xattr(&self, _: &[u8], _: &[u8], _: XattrSetMode) -> VfsResult<()> {
        Err(READ_ONLY)
    }

    fn remove_xattr(&self, _: &[u8]) -> VfsResult<()> {
        Err(READ_ONLY)
    }
}
