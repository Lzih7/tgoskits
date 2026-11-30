/*
 * Verify that the NVMe node represents the ext4 root device. Tools such as
 * busybox rdev find it by comparing the mount's st_dev with the device node's
 * st_rdev. The same node also permits read-only access to its on-disk data.
 */

#include "test_framework.h"

#include <sys/stat.h>
#include <sys/syscall.h>
#include <sys/sysmacros.h>
#include <fcntl.h>
#include <unistd.h>
#include <errno.h>

int main(void)
{
    TEST_START("rdev: /dev/nvme0n1 root block device");

    struct stat root_st, nvme_st;
    CHECK(stat("/", &root_st) == 0, "stat / (root mount)");

    int have_nvme = (stat("/dev/nvme0n1", &nvme_st) == 0);
    CHECK(have_nvme, "stat /dev/nvme0n1 (root block device node exists)");
    if (have_nvme) {
        CHECK(S_ISBLK(nvme_st.st_mode), "/dev/nvme0n1 is a block device (S_ISBLK)");
        CHECK(nvme_st.st_rdev == root_st.st_dev,
              "/dev/nvme0n1 st_rdev == root filesystem st_dev (busybox rdev resolves \"/\" -> /dev/nvme0n1)");

        struct statx root_stx, nvme_stx;
        int have_root_stx = (syscall(SYS_statx, AT_FDCWD, "/", 0,
                                    STATX_BASIC_STATS, &root_stx) == 0);
        int have_nvme_stx = (syscall(SYS_statx, AT_FDCWD, "/dev/nvme0n1", 0,
                                    STATX_BASIC_STATS, &nvme_stx) == 0);
        CHECK(have_root_stx, "statx / (root mount)");
        CHECK(have_nvme_stx, "statx /dev/nvme0n1");
        if (have_root_stx && have_nvme_stx) {
            CHECK(root_stx.stx_dev_major == nvme_stx.stx_rdev_major &&
                  root_stx.stx_dev_minor == nvme_stx.stx_rdev_minor,
                  "statx root device matches block node major/minor");
            CHECK(root_stx.stx_dev_major == major(root_st.st_dev) &&
                  root_stx.stx_dev_minor == minor(root_st.st_dev),
                  "statx and stat expose the same root device");
        }

        int fd = open("/dev/nvme0n1", O_RDONLY);
        CHECK(fd >= 0, "open /dev/nvme0n1 O_RDONLY");
        if (fd >= 0) {
            unsigned char aligned[512];
            unsigned char magic[2];
            // The ext4 superblock begins at 1024; s_magic is at byte 56.
            ssize_t count = pread(fd, aligned, sizeof(aligned), 1024);
            CHECK(count == (ssize_t)sizeof(aligned), "read one full root device sector");
            ssize_t short_count = pread(fd, magic, sizeof(magic), 1024 + 56);
            CHECK(short_count == (ssize_t)sizeof(magic) && magic[0] == 0x53 && magic[1] == 0xef,
                  "unaligned read returns ext4 superblock magic");
            if (count == (ssize_t)sizeof(aligned) && short_count == (ssize_t)sizeof(magic)) {
                CHECK(magic[0] == aligned[56] && magic[1] == aligned[57],
                      "aligned and unaligned reads agree");
            }
            close(fd);
        }
    }

    TEST_DONE();
}
