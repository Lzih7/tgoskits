#define _GNU_SOURCE
#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/ioctl.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/statfs.h>
#include <sys/xattr.h>
#include <unistd.h>

#include "image.h"

#define LOOP_SET_FD 0x4C00
#define LOOP_CLR_FD 0x4C01
#define SQUASHFS_MAGIC 0x73717368

static int verify(const char *mountpoint)
{
    struct statfs stats;
    char path[128];
    struct stat file, hardlink;
    char attr[8];
    unsigned char bytes[160];

    if (statfs(mountpoint, &stats) != 0 || stats.f_type != SQUASHFS_MAGIC)
        return 1;
    snprintf(path, sizeof(path), "%s/sub/data", mountpoint);
    if (stat(path, &file) != 0 || file.st_size != 5000 || file.st_nlink != 2 ||
        getxattr(path, "user.marker", attr, sizeof(attr)) != 6 ||
        memcmp(attr, "starry", 6) != 0)
        return 2;
    snprintf(path, sizeof(path), "%s/hardlink", mountpoint);
    if (stat(path, &hardlink) != 0 || hardlink.st_ino != file.st_ino)
        return 3;
    snprintf(path, sizeof(path), "%s/symlink", mountpoint);
    if (readlink(path, attr, sizeof(attr)) != 8 || memcmp(attr, "sub/data", 8) != 0)
        return 4;
    int filefd = open(path, O_RDONLY | O_CLOEXEC);
    if (filefd < 0)
        return 5;
    ssize_t size = pread(filefd, bytes, sizeof(bytes), 4040);
    close(filefd);
    if (size != (ssize_t)sizeof(bytes))
        return 6;
    for (size_t i = 0; i < sizeof(bytes); ++i)
        if (bytes[i] != (4040 + i) % 19 + 'A')
            return 7;

    snprintf(path, sizeof(path), "%s/new-file", mountpoint);
    int writefd = open(path, O_WRONLY | O_CREAT | O_CLOEXEC, 0600);
    if (writefd >= 0) {
        close(writefd);
        return 8;
    }
    return errno == EROFS ? 0 : 9;
}

static int check_image(const unsigned char *image, size_t size)
{
    const char *loop = "/dev/loop15";
    char backing_path[] = "/tmp/squashfs-image-XXXXXX";
    char mountpoint[] = "/tmp/squashfs-mount-XXXXXX";
    int backing = mkstemp(backing_path);
    int loopfd = -1;
    int result = 1;

    if (backing < 0)
        goto out;
    unlink(backing_path);
    if (write(backing, image, size) != (ssize_t)size || !mkdtemp(mountpoint))
        goto out;
    loopfd = open(loop, O_RDWR | O_CLOEXEC);
    if (loopfd < 0 || ioctl(loopfd, LOOP_SET_FD, backing) != 0)
        goto remove_mountpoint;
    if (mount(loop, mountpoint, "squashfs", MS_RDONLY, NULL) == 0) {
        result = verify(mountpoint);
        if (umount(mountpoint) != 0)
            result = 10;
    }
    if (ioctl(loopfd, LOOP_CLR_FD, 0) != 0)
        result = 11;
remove_mountpoint:
    rmdir(mountpoint);
out:
    if (loopfd >= 0)
        close(loopfd);
    if (backing >= 0)
        close(backing);
    if (result != 0) {
        fprintf(stderr, "FAIL: SquashFS loop verification step %d, errno=%d\n", result, errno);
        return 1;
    }
    return 0;
}

int main(void)
{
    if (check_image(xz_image, sizeof(xz_image)) != 0 ||
        check_image(lzo_image, sizeof(lzo_image)) != 0)
        return 1;
    puts("PASS: SquashFS loop reads XZ and LZO data, metadata, links, xattrs, and fragments");
    return 0;
}
