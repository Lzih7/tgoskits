//! Special devices

mod axivc;
pub(crate) mod card0;
#[cfg(feature = "rknpu")]
pub(crate) mod card1;
// The coherent dma-heap is shared by GPUs and other DMA devices.
mod dmaheap;
mod drm;
mod drm_kapi;
pub mod event;
mod fb;
#[cfg(feature = "sg2002")]
pub mod ion;
mod irq_service;
mod ivc_legacy;
mod kmsg;
#[cfg(feature = "k230-kpu")]
mod kpu;
#[cfg(feature = "dev-log")]
mod log;
pub(crate) mod r#loop;
#[cfg(feature = "memtrack")]
mod memtrack;
#[cfg(feature = "jpeg")]
mod mpp_service;
mod net;
#[cfg(feature = "sg2002")]
mod pinmux;
pub(super) mod pwm;
#[cfg(feature = "rga")]
pub(crate) mod rga;
mod rtc;
#[cfg(feature = "sg2002")]
pub mod tpu;
pub mod tty;

#[cfg(feature = "sg2002-cvi-usb-camera")]
mod cvi_jpu;

#[cfg(feature = "sg2002-cvi-usb-camera")]
mod cvi_usb_camera;

#[cfg(feature = "sg2002-cvi-usb-camera")]
mod cvi_vdec;
#[cfg(feature = "uvc")]
mod uvc_camera;
#[cfg(feature = "uvc")]
pub(crate) mod video;
#[cfg(feature = "uvc")]
mod video_allocator;
#[cfg(feature = "uvc")]
mod video_dir;

use alloc::{format, string::ToString, sync::Arc};
use core::any::Any;

#[cfg(feature = "sg2002")]
use ax_lazyinit::OnceLock;
use axfs_ng_vfs::{DeviceId, Filesystem, NodeFlags, NodeType, VfsError, VfsResult};

#[cfg(feature = "sg2002")]
pub static ION_DEVICE: OnceLock<Arc<ion::IonDevice>> = OnceLock::new();
#[cfg(feature = "dev-log")]
pub use log::bind_dev_log;

use crate::pseudofs::{Device, DeviceOps, DirMaker, DirMapping, SimpleDir, SimpleFile, SimpleFs};

#[cfg(any(feature = "sg2002", feature = "k230-kpu"))]
pub(super) struct IrqRegistration {
    handle: ax_runtime::hal::irq::IrqHandle,
}

#[cfg(any(feature = "sg2002", feature = "k230-kpu"))]
impl IrqRegistration {
    pub(super) const fn new(handle: ax_runtime::hal::irq::IrqHandle) -> Self {
        Self { handle }
    }

    pub(super) fn enable(&self) -> Result<(), ax_runtime::hal::irq::IrqError> {
        ax_runtime::hal::irq::enable_irq(self.handle)
    }
}

#[cfg(any(feature = "sg2002", feature = "k230-kpu"))]
impl Drop for IrqRegistration {
    fn drop(&mut self) {
        let _ = ax_runtime::hal::irq::disable_irq(self.handle);
        let _ = ax_runtime::hal::irq::free_irq(self.handle);
    }
}

#[cfg(any(feature = "sg2002", feature = "k230-kpu"))]
pub(super) fn request_shared_disabled(
    irq: ax_runtime::hal::irq::IrqId,
    handler: impl FnMut(ax_runtime::hal::irq::IrqContext) -> ax_runtime::hal::irq::IrqReturn
    + Send
    + 'static,
) -> Result<IrqRegistration, ax_runtime::hal::irq::IrqError> {
    let request = ax_runtime::hal::irq::IrqRequest::new(handler)
        .share_mode(ax_runtime::hal::irq::ShareMode::Shared)
        .auto_enable(ax_runtime::hal::irq::AutoEnable::No);
    ax_runtime::hal::irq::request_irq(irq, request).map(IrqRegistration::new)
}

pub(crate) fn new_devfs(root_mount_device: u64) -> Filesystem {
    SimpleFs::new_with("devfs".into(), 0x01021994, move |fs| {
        builder(fs, root_mount_device)
    })
}

pub(crate) fn init_drm_kapi() {
    drm_kapi::init();
    if let Err(error) = ax_drm::init() {
        warn!("failed to initialize RDIF DRM device: {error}");
    }
}

pub(crate) fn new_devptsfs(options: tty::DevPtsOptions) -> Filesystem {
    SimpleFs::new_with("devpts".into(), 0x00001cd1, move |fs| {
        let instance = tty::PtsInstance::new(options);
        SimpleDir::new_maker(fs.clone(), Arc::new(tty::PtsDir::new(fs, instance)))
    })
}

struct Null;

impl DeviceOps for Null {
    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        Ok(0)
    }

    fn write_at(&self, buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Ok(buf.len())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE | NodeFlags::STREAM | NodeFlags::BLOCKING
    }
}

/// Placeholder root block device. starry has no real block-device backend for
/// the root mount; this node exists only so tools that resolve the root device
/// by scanning /dev (e.g. busybox `rdev`) can find a block node whose `rdev`
/// matches the root filesystem's `st_dev`. Real block I/O is unsupported:
/// read/write return `EIO` rather than silently succeeding, so the node never
/// masquerades as a working disk for `dd`/`blkid`/`fsck`.
struct RootBlk;

/// Mountable physical block device. Raw device I/O is not implemented here.
pub(crate) struct PhysicalBlock(pub ax_fs_ng::root::BlockDeviceNode);

impl DeviceOps for PhysicalBlock {
    fn len(&self) -> VfsResult<u64> {
        Ok(self.0.region.num_blocks() * self.0.handle.device_info().logical_block_size as u64)
    }

    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::Io)
    }

    fn write_at(&self, _buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::Io)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE
    }
}

impl DeviceOps for RootBlk {
    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::Io)
    }

    fn write_at(&self, _buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::Io)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE
    }
}

struct Zero;

impl DeviceOps for Zero {
    fn read_at(&self, buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        buf.fill(0);
        Ok(buf.len())
    }

    fn write_at(&self, buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Ok(buf.len())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE | NodeFlags::STREAM
    }
}

struct Random;

impl DeviceOps for Random {
    fn read_at(&self, buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        crate::random::fill(buf);
        Ok(buf.len())
    }

    fn write_at(&self, buf: &[u8], _offset: u64) -> VfsResult<usize> {
        crate::random::mix_entropy(buf);
        Ok(buf.len())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE | NodeFlags::STREAM
    }
}

struct Full;

impl DeviceOps for Full {
    fn read_at(&self, buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        buf.fill(0);
        Ok(buf.len())
    }

    fn write_at(&self, _buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::StorageFull)
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE | NodeFlags::STREAM
    }
}

struct CpuDmaLatency;

impl DeviceOps for CpuDmaLatency {
    fn read_at(&self, _buf: &mut [u8], _offset: u64) -> VfsResult<usize> {
        Err(VfsError::InvalidInput)
    }

    fn write_at(&self, buf: &[u8], _offset: u64) -> VfsResult<usize> {
        Ok(buf.len())
    }

    fn as_any(&self) -> &dyn Any {
        self
    }

    fn flags(&self) -> NodeFlags {
        NodeFlags::NON_CACHEABLE
    }
}

fn builder(fs: Arc<SimpleFs>, root_mount_device: u64) -> DirMaker {
    let mut root = DirMapping::new();
    let pts_instance = tty::PtsInstance::new(tty::DevPtsOptions::root());

    // Linux environments conventionally expose descriptor paths through
    // these links into procfs (proc_pid_fd(5)). Bash process substitution and
    // the generated NixOS stage-2 initializer rely on the dynamic /dev/fd/N
    // form before systemd can perform any additional /dev setup.
    root.add("fd", descriptor_symlink(fs.clone(), "/proc/self/fd"));
    root.add("stdin", descriptor_symlink(fs.clone(), "/proc/self/fd/0"));
    root.add("stdout", descriptor_symlink(fs.clone(), "/proc/self/fd/1"));
    root.add("stderr", descriptor_symlink(fs.clone(), "/proc/self/fd/2"));
    root.add(
        "null",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 3),
            Arc::new(Null),
        ),
    );
    root.add(
        "zero",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 5),
            Arc::new(Zero),
        ),
    );
    root.add(
        "full",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 7),
            Arc::new(Full),
        ),
    );
    root.add(
        "random",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 8),
            Arc::new(Random),
        ),
    );
    root.add(
        "urandom",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 9),
            Arc::new(Random),
        ),
    );
    // Root block device node. Its rdev must equal the root filesystem's st_dev
    // so that tools resolving the root device by scanning /dev (e.g. busybox
    // `rdev`, which stats "/" then looks for a block node with a matching
    // `st_rdev`) can find it. Disk roots use their Linux device number; a
    // memory root keeps the synthetic mount device assigned by the VFS.
    let block_nodes = ax_fs_ng::root::block_device_nodes()
        .unwrap_or_else(|error| panic!("failed to discover block device nodes: {error:?}"));
    let root_name = ax_fs_ng::root::root_block_identity().name;
    if !block_nodes
        .iter()
        .any(|node| node.path.strip_prefix("/dev/") == Some(root_name.as_ref()))
    {
        root.add(
            root_name.as_ref(),
            Device::new(
                fs.clone(),
                NodeType::BlockDevice,
                DeviceId(root_mount_device),
                Arc::new(RootBlk),
            ),
        );
    }
    for node in block_nodes {
        let name = node
            .path
            .strip_prefix("/dev/")
            .expect("device path")
            .to_string();
        let device = node.device;
        root.add(
            name,
            Device::new(
                fs.clone(),
                NodeType::BlockDevice,
                device,
                Arc::new(PhysicalBlock(node)),
            ),
        );
    }
    if ax_display::has_display() {
        root.add(
            "fb0",
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                DeviceId::new(29, 0),
                Arc::new(fb::FrameBuffer::new()),
            ),
        );
    }

    root.add(
        "tty",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(5, 0),
            Arc::new(tty::CurrentTty),
        ),
    );
    for entry in tty::serial_tty_entries() {
        let number = entry.number();
        let minor = u32::try_from(64 + number).unwrap_or(u32::MAX);
        root.add(
            format!("ttyS{number}"),
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                DeviceId::new(4, minor),
                entry.tty(),
            ),
        );
    }
    root.add(
        "console",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(5, 1),
            tty::console_device(),
        ),
    );
    root.add_dynamic("ttyUSB0", {
        let fs = fs.clone();
        move || {
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                DeviceId::new(188, 0),
                tty::usb_serial_tty(0).expect("ttyUSB0 slot must exist"),
            )
            .into()
        }
    });

    root.add(
        "ptmx",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(5, 2),
            Arc::new(tty::Ptmx::Devfs),
        ),
    );
    root.add(
        "pts",
        SimpleDir::new_maker(
            fs.clone(),
            Arc::new(tty::PtsDir::new(fs.clone(), pts_instance)),
        ),
    );
    #[cfg(feature = "dev-log")]
    root.add(
        "log",
        crate::pseudofs::SimpleFile::new(fs.clone(), NodeType::Socket, || Ok("")),
    );

    #[cfg(feature = "memtrack")]
    root.add(
        "memtrack",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(114, 514),
            Arc::new(memtrack::MemTrack),
        ),
    );

    root.add(
        "cpu_dma_latency",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(10, 1024),
            Arc::new(CpuDmaLatency),
        ),
    );
    // /dev/kmsg — standard char major 1, minor 11 (LANANA memory-device major,
    // same group as null/zero/random above).
    root.add(
        "kmsg",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(1, 11),
            Arc::new(kmsg::Kmsg),
        ),
    );
    root.add(
        "rtc0",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            rtc::RTC0_DEVICE_ID,
            Arc::new(rtc::Rtc),
        ),
    );

    axivc::register_devices(&mut root, fs.clone());

    #[cfg(feature = "k230-kpu")]
    {
        if let Some(kpu_device) = kpu::KpuDevice::probe().map(Arc::new) {
            root.add(
                "kpu",
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    kpu::KPU_DEVICE_ID,
                    kpu_device.clone(),
                ),
            );
            root.add(
                "kpu0",
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    kpu::KPU_DEVICE_ID,
                    kpu_device,
                ),
            );
        }
    }

    // /dev/mpp_service — Rockchip MPP-compatible JPEG decoder node. Registered
    // unconditionally under `jpeg`; the node itself reports an error if the
    // hardware was not probed.
    #[cfg(feature = "jpeg")]
    {
        root.add(
            "mpp_service",
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                mpp_service::MPP_SERVICE_DEVICE_ID,
                Arc::new(mpp_service::MppService::new()),
            ),
        );
    }

    // /dev/dma_heap — the real contiguous, DMA-coherent allocator that the
    // accelerators and GPUs share buffers from. Every heap name maps to the
    // same allocator. GPU PRIME import also accepts these direct-domain pages.
    if ax_gpu::has_gpu() || cfg!(any(feature = "jpeg", feature = "rknpu", feature = "rga")) {
        let mut dma_heap_dir = DirMapping::new();
        for name in dmaheap::HEAP_NAMES {
            dma_heap_dir.add(
                *name,
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    dmaheap::DMA_HEAP_DEVICE_ID,
                    Arc::new(dmaheap::DmaHeap),
                ),
            );
        }
        root.add(
            "dma_heap",
            SimpleDir::new_maker(fs.clone(), Arc::new(dma_heap_dir)),
        );
    }

    // This is mounted to a tmpfs in `new_procfs`
    root.add(
        "shm",
        SimpleDir::new_maker(fs.clone(), Arc::new(DirMapping::new())),
    );
    // Mount point for mqueuefs; `mount_all` mounts it at `/dev/mqueue`.
    root.add(
        "mqueue",
        SimpleDir::new_maker(fs.clone(), Arc::new(DirMapping::new())),
    );
    root.add(
        "net",
        SimpleDir::new_maker(fs.clone(), Arc::new(net::net_dir(fs.clone()))),
    );
    {
        let mut bus_dir = DirMapping::new();
        bus_dir.add(
            "usb",
            SimpleDir::new_maker(fs.clone(), Arc::new(DirMapping::new())),
        );
        root.add("bus", SimpleDir::new_maker(fs.clone(), Arc::new(bus_dir)));
    }

    let mut dri_dir = DirMapping::new();
    if let Some(drm) = ax_drm::device() {
        let dri_card0 = Arc::new(card0::Card0::new(drm.clone()));
        if let Some(index) = drm.primary_minor_index() {
            // The RKNPU companion retains its pre-existing /dev/dri/card1
            // identity (226:1); never shadow it if a future core allocation
            // happens to choose that same minor.
            #[cfg(feature = "rknpu")]
            let conflicts_with_rknpu = index == card1::CARD1_SYSTEM_DEVICE_ID.minor();
            #[cfg(not(feature = "rknpu"))]
            let conflicts_with_rknpu = false;
            if conflicts_with_rknpu {
                warn!("shared DRM primary minor {index} conflicts with RKNPU card1; node omitted");
            } else {
                dri_dir.add(
                    format!("card{index}"),
                    Device::new(
                        fs.clone(),
                        NodeType::CharacterDevice,
                        DeviceId::new(226, index),
                        dri_card0.clone(),
                    ),
                );
            }
        }
        if let Some(index) = drm.render_minor_index() {
            #[cfg(feature = "rknpu")]
            let conflicts_with_rknpu = index == card1::CARD1_SYSTEM_DEVICE_ID.minor();
            #[cfg(not(feature = "rknpu"))]
            let conflicts_with_rknpu = false;
            if conflicts_with_rknpu {
                warn!("shared DRM render minor {index} conflicts with RKNPU card1; node omitted");
            } else {
                dri_dir.add(
                    format!("renderD{index}"),
                    Device::new(
                        fs.clone(),
                        NodeType::CharacterDevice,
                        DeviceId::new(226, index),
                        dri_card0,
                    ),
                );
            }
        }
    }

    #[cfg(feature = "rga")]
    root.add(
        "rga",
        Device::new(
            fs.clone(),
            NodeType::CharacterDevice,
            DeviceId::new(252, 16), // CONFIRM ON BOARD: real /dev/rga major/minor
            Arc::new(rga::RgaDevice::new()),
        ),
    );

    #[cfg(feature = "rknpu")]
    {
        // RockChip-specific NPU companion card (DRM card1). The contiguous
        // `/dev/dma_heap` it allocates from is registered above under the shared
        // accelerator gate.
        dri_dir.add(
            "card1",
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                card1::CARD1_SYSTEM_DEVICE_ID,
                Arc::new(card1::Card1::new()),
            ),
        );
    }
    root.add("dri", SimpleDir::new_maker(fs.clone(), Arc::new(dri_dir)));

    // Loop devices (major 7, minor = device index)
    for i in 0..16 {
        let dev_id = DeviceId::new(7, i);
        root.add(
            format!("loop{i}"),
            Device::new(
                fs.clone(),
                NodeType::BlockDevice,
                dev_id,
                Arc::new(r#loop::LoopDevice::new(i, dev_id)),
            ),
        );
    }

    // Input devices
    root.add(
        "input",
        SimpleDir::new_maker(fs.clone(), Arc::new(event::input_devices(fs.clone()))),
    );

    #[cfg(feature = "sg2002")]
    {
        if let Some(tpu) = tpu::TpuDevice::probe() {
            root.add(
                "cvi-tpu0",
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    DeviceId::new(240, 0),
                    Arc::new(tpu),
                ),
            );
        }
        let ion_device = Arc::new(ion::IonDevice::new());
        ION_DEVICE.call_once(|| ion_device.clone());
        root.add(
            "ion",
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                DeviceId::new(10, 56),
                ion_device,
            ),
        );
        root.add(
            "pinmux",
            Device::new(
                fs.clone(),
                NodeType::CharacterDevice,
                DeviceId::new(1, 1),
                Arc::new(pinmux::PinmuxDev),
            ),
        );
        #[cfg(feature = "sg2002-cvi-usb-camera")]
        {
            let jpu = Arc::new(cvi_jpu::CviJpu::new());
            root.add(
                "cvi-usb-camera0",
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    DeviceId::new(10, 202),
                    Arc::new(cvi_usb_camera::CviCamera::new(jpu.clone())),
                ),
            );
            root.add(
                "cvi_vc_dec0",
                Device::new(
                    fs.clone(),
                    NodeType::CharacterDevice,
                    DeviceId::new(10, 203),
                    Arc::new(cvi_vdec::CviVdec::new(jpu)),
                ),
            );
        }
    }
    #[cfg(feature = "uvc")]
    {
        SimpleDir::new_maker(fs.clone(), Arc::new(video_dir::UvcDevRoot::new(root, fs)))
    }

    #[cfg(not(feature = "uvc"))]
    {
        SimpleDir::new_maker(fs, Arc::new(root))
    }
}

fn descriptor_symlink(fs: Arc<SimpleFs>, target: &'static str) -> Arc<SimpleFile> {
    SimpleFile::new(fs, NodeType::Symlink, move || Ok(target))
}
