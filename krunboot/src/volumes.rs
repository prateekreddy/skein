//! The fleet's data volumes: what outlives a boot, on disks of their own beside the read-only image.
//!
//! image/README.md names five, each an ext4 file system with its own label: `skein-root`, the root's
//! writable layer, which the initrd mounts, and four the image's `/etc/fstab` mounts. Each is a
//! disk of its own here, a sparse file under `<state>/volumes/`, so no volume's
//! size is carved out of another's: each may grow to the size it was made with, and takes from the
//! host only what has been written. The launcher only makes the file; the guest formats a blank one
//! on its first boot (the initrd's `root-overlay` for `skein-root`, `skein-volumes.service` for the
//! rest), because the host may have no
//! `mkfs.ext4` (a Mac has none) and the guest always does.
//!
//! The virtio-blk serial is the volume's label, so the guest finds each one at
//! `/dev/disk/by-id/virtio-<label>` whatever order the disks are attached in.

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

pub struct Volume {
    /// The file under `<state>/volumes/`, and the name under `/disks/` in the jail.
    pub file: &'static str,
    /// The ext4 label, and the virtio-blk serial.
    pub label: &'static str,
}

/// The five volumes, in the order they are attached.
pub const VOLUMES: [Volume; 5] = [
    Volume {
        file: "root.img",
        label: "skein-root",
    },
    Volume {
        file: "boxes.img",
        label: "skein-boxes",
    },
    Volume {
        file: "docker.img",
        label: "skein-docker",
    },
    Volume {
        file: "apt.img",
        label: "skein-apt",
    },
    Volume {
        file: "local.img",
        label: "skein-local",
    },
];

/// Make each volume that does not exist yet as a sparse file of `bytes`, and return every
/// volume's path. A volume that exists is left exactly as it is, whatever its size: it holds the
/// fleet's work.
pub fn ensure(dir: &Path, bytes: u64) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(dir).map_err(|e| format!("mkdir {}: {e}", dir.display()))?;
    let mut out = Vec::new();
    for v in &VOLUMES {
        let p = dir.join(v.file);
        match fs::OpenOptions::new().write(true).create_new(true).open(&p) {
            Ok(f) => {
                f.set_len(bytes)
                    .map_err(|e| format!("size {} to {bytes} bytes: {e}", p.display()))?;
                eprintln!(
                    "skein-krun: made {} ({} GiB, sparse; the guest formats it as {})",
                    p.display(),
                    bytes >> 30,
                    v.label
                );
            }
            Err(e) if e.kind() == ErrorKind::AlreadyExists => {
                let m = fs::metadata(&p).map_err(|e| format!("{}: {e}", p.display()))?;
                if !m.is_file() {
                    return Err(format!("{} is not a regular file", p.display()));
                }
            }
            Err(e) => return Err(format!("create {}: {e}", p.display())),
        }
        out.push(p);
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::MetadataExt;

    fn scratch(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("skein-krun-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn missing_volumes_are_made_sparse_at_the_size_asked() {
        let d = scratch("make");
        let paths = ensure(&d, 8 << 30).unwrap();
        assert_eq!(paths.len(), VOLUMES.len());
        for p in &paths {
            let m = fs::metadata(p).unwrap();
            assert_eq!(m.len(), 8 << 30);
            // 8 GiB written would be 16 Mi blocks of 512 bytes; a sparse file holds next to none.
            assert!(
                m.blocks() < 1024,
                "{} holds {} blocks",
                p.display(),
                m.blocks()
            );
        }
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_volume_that_exists_keeps_its_bytes_and_its_size() {
        let d = scratch("keep");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("boxes.img"), b"the fleet's work").unwrap();
        ensure(&d, 1 << 30).unwrap();
        assert_eq!(fs::read(d.join("boxes.img")).unwrap(), b"the fleet's work");
        assert_eq!(fs::metadata(d.join("docker.img")).unwrap().len(), 1 << 30);
        fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_directory_where_a_volume_should_be_is_refused() {
        let d = scratch("dir");
        fs::create_dir_all(d.join("apt.img")).unwrap();
        assert!(ensure(&d, 1 << 20)
            .unwrap_err()
            .contains("not a regular file"));
        fs::remove_dir_all(&d).unwrap();
    }
}
