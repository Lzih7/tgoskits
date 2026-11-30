//! Linux block device nodes for physical disks and partitions.

use core::any::Any;

use ax_fs_ng::root::BlockDeviceNode;
use axfs_ng_vfs::{NodeFlags, VfsError, VfsResult};
use linux_raw_sys::ioctl::{
    BLKGETNRZONES, BLKGETSIZE, BLKGETSIZE64, BLKGETZONESZ, BLKPBSZGET, BLKROGET, BLKSSZGET,
};

use crate::{mm::VmMutPtr, pseudofs::DeviceOps, task::UserTaskRef};

/// A physical disk or partition backed by the block runtime.
pub(crate) struct PhysicalBlock(pub BlockDeviceNode);

impl DeviceOps for PhysicalBlock {
    fn len(&self) -> VfsResult<u64> {
        self.0
            .region
            .num_blocks()
            .checked_mul(self.0.handle.device_info().logical_block_size as u64)
            .ok_or(VfsError::ValueOverflow)
    }

    fn ioctl(&self, current: &UserTaskRef, cmd: u32, arg: usize) -> VfsResult<usize> {
        let info = self.0.handle.device_info();
        let result = match cmd {
            BLKGETSIZE => {
                // This legacy command returns the number of 512-byte sectors
                // in an unsigned long, independent of the device sector size.
                let sectors =
                    usize::try_from(self.len()? / 512).map_err(|_| VfsError::ValueOverflow)?;
                (arg as *mut usize).vm_write(current, sectors)
            }
            BLKGETSIZE64 => (arg as *mut u64).vm_write(current, self.len()?),
            BLKSSZGET => (arg as *mut u32).vm_write(
                current,
                u32::try_from(info.logical_block_size).map_err(|_| VfsError::ValueOverflow)?,
            ),
            BLKPBSZGET => (arg as *mut u32).vm_write(
                current,
                u32::try_from(info.physical_block_size).map_err(|_| VfsError::ValueOverflow)?,
            ),
            BLKROGET => (arg as *mut i32).vm_write(current, i32::from(info.read_only)),
            // The block runtime reports conventional devices.
            BLKGETZONESZ | BLKGETNRZONES => (arg as *mut u32).vm_write(current, 0),
            _ => return Err(VfsError::NotATty),
        };
        result.map_err(crate::StarryError::from)?;
        Ok(0)
    }

    fn read_at(&self, buf: &mut [u8], offset: u64) -> VfsResult<usize> {
        self.0.read_at(offset, buf)
    }

    fn write_at(&self, _buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::Io)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE | NodeFlags::BLOCKING
    }
}
