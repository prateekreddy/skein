/* The VMM the jail is tested with: libkrun, booting a guest whose root is a directory and whose one
 * extra virtio-fs export is the share, and running one program in it.
 *
 *   vmm GUESTROOT SHARE PROGRAM [NAME=VALUE...]
 *
 * Paths are the jail's. Built in a Fedora container against Fedora's libkrun by krun-image.sh, and
 * copied into the jail's image with every library it loads. */
#include <libkrun.h>
#include <stdio.h>
#include <stdlib.h>

/* libkrun 1.15 and later; absent before, where the guest gets TSI, which this jail's empty
 * network namespace leaves with nowhere to go. */
int krun_disable_implicit_vsock(uint32_t ctx_id) __attribute__((weak));

static void check(int r, const char *what) {
    if (r < 0) {
        fprintf(stderr, "vmm: %s: error %d\n", what, r);
        exit(1);
    }
}

int main(int argc, char **argv) {
    if (argc < 4) {
        fprintf(stderr, "usage: vmm GUESTROOT SHARE PROGRAM [NAME=VALUE...]\n");
        return 2;
    }
    check(krun_set_log_level(2), "krun_set_log_level");
    int ctx = krun_create_ctx();
    check(ctx, "krun_create_ctx");
    check(krun_set_vm_config(ctx, 1, 256), "krun_set_vm_config");
    check(krun_set_root(ctx, argv[1]), "krun_set_root");
    check(krun_add_virtiofs(ctx, "share", argv[2]), "krun_add_virtiofs");
    if (krun_disable_implicit_vsock)
        check(krun_disable_implicit_vsock(ctx), "krun_disable_implicit_vsock");
    const char *args[] = {NULL};
    check(krun_set_exec(ctx, argv[3], args, (const char *const *)&argv[4]), "krun_set_exec");
    check(krun_start_enter(ctx), "krun_start_enter");
    return 0;
}
