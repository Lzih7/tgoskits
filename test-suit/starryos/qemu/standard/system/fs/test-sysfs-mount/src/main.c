// SPDX-License-Identifier: GPL-2.0-only
#define _GNU_SOURCE
#include <stdio.h>
#include <stdlib.h>
#include <sys/mount.h>
#include <sys/stat.h>
#include <sys/vfs.h>
#include <unistd.h>

#define SYSFS_MAGIC 0x62656572UL

int main(void) {
    char directory[] = "/tmp/mount-sysfs.XXXXXX";
    if (mkdtemp(directory) == NULL) {
        perror("create sysfs test mountpoint");
        return 1;
    }
    if (mount("sysfs", directory, "sysfs", MS_NOSUID | MS_NODEV | MS_NOEXEC, NULL) < 0) {
        perror("mount sysfs");
        rmdir(directory);
        return 1;
    }

    struct statfs info;
    int success = 0;
    if (statfs(directory, &info) != 0) {
        perror("statfs sysfs");
    } else if ((unsigned long)info.f_type != SYSFS_MAGIC) {
        fprintf(stderr, "mount sysfs returned filesystem magic %lx\n", (unsigned long)info.f_type);
    } else {
        char class[sizeof(directory) + sizeof("/class")];
        snprintf(class, sizeof(class), "%s/class", directory);
        struct stat st;
        if (stat(class, &st) == 0 && S_ISDIR(st.st_mode)) {
            success = 1;
        } else {
            fputs("sysfs class directory is missing\n", stderr);
        }
    }
    if (umount(directory) != 0 || rmdir(directory) != 0) {
        perror("remove sysfs test mountpoint");
        return 1;
    }
    if (success) {
        puts("SYSFS_MOUNT_PASSED");
    }
    return !success;
}
