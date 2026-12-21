//! Which of libkrun's kernel formats the fleet's kernel is, read from its own bytes on the host,
//! before the guest exists.
//!
//! libkrun's loaders for compressed kernels do not parse the kernel's header: they search the file
//! for the first bytes that look like the compressor's magic and decompress from there. That is
//! right only if the first such bytes are where the payload starts. So for an x86 bzImage this reads
//! the boot protocol's setup header (`payload_offset`, the only place that says where the payload
//! is), and refuses the kernel if the first magic in the file is anywhere else; libkrun would
//! otherwise boot whatever followed a stray match.
//!
//! - **x86_64**: Debian's `vmlinuz` is a bzImage whose payload is zstd (`CONFIG_KERNEL_ZSTD=y` in
//!   Debian's config), which is libkrun's `ImageZstd`. A bare ELF `vmlinux` is `Elf`.
//! - **aarch64**: Debian's `vmlinuz` is a gzip of the arm64 `Image`, or an EFI zboot image whose
//!   payload is that gzip; both are libkrun's `PeGz`, which decompresses from the first gzip magic.
//!   A bare `Image` is `Raw`.

use std::fmt;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Format {
    Elf,
    Raw,
    PeGz,
    ImageGz,
    ImageBz2,
    ImageZstd,
}

impl Format {
    pub fn name(self) -> &'static str {
        match self {
            Format::Elf => "elf",
            Format::Raw => "raw",
            Format::PeGz => "pe-gz",
            Format::ImageGz => "image-gz",
            Format::ImageBz2 => "image-bz2",
            Format::ImageZstd => "image-zstd",
        }
    }

    pub fn from_name(s: &str) -> Option<Format> {
        [
            Format::Elf,
            Format::Raw,
            Format::PeGz,
            Format::ImageGz,
            Format::ImageBz2,
            Format::ImageZstd,
        ]
        .into_iter()
        .find(|f| f.name() == s)
    }
}

impl fmt::Display for Format {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

const ZSTD: &[u8] = &[0x28, 0xb5, 0x2f, 0xfd];
const GZIP: &[u8] = &[0x1f, 0x8b, 0x08];
const BZIP2: &[u8] = b"BZh";

fn find(hay: &[u8], needle: &[u8]) -> Option<usize> {
    hay.windows(needle.len()).position(|w| w == needle)
}

fn le32(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// What the compressed payload of a bzImage starts with, for the error when libkrun cannot read it.
fn compressor(magic: &[u8]) -> &'static str {
    match magic {
        [0x28, 0xb5, 0x2f, 0xfd, ..] => "zstd",
        [0x1f, 0x8b, ..] => "gzip",
        [b'B', b'Z', b'h', ..] => "bzip2",
        [0xfd, b'7', b'z', b'X', b'Z', ..] => "xz",
        [0x02, 0x21, 0x4c, 0x18, ..] => "lz4",
        [0x5d, 0x00, ..] => "lzma",
        [0x89, b'L', b'Z', b'O', ..] => "lzo",
        _ => "an unknown compressor",
    }
}

/// The format of an x86 kernel: an ELF, or a bzImage whose payload libkrun can decompress.
pub fn x86_64(k: &[u8]) -> Result<Format, String> {
    if k.starts_with(b"\x7fELF") {
        return Ok(Format::Elf);
    }
    if k.get(0x202..0x206) != Some(b"HdrS") {
        return Err("the kernel is neither an ELF nor a bzImage (no HdrS setup header)".into());
    }
    // The boot protocol: 0 setup sectors means 4; the protected-mode code follows them and the
    // boot sector; payload_offset is from the start of that code.
    let sects = match k.get(0x1f1).copied().unwrap_or(0) {
        0 => 4,
        n => n as usize,
    };
    let offset = le32(k, 0x248).ok_or("the bzImage header is cut short")? as usize;
    let start = (sects + 1) * 512 + offset;
    let payload = k
        .get(start..)
        .filter(|p| p.len() >= 4)
        .ok_or("the bzImage's payload_offset points past its end")?;
    let (format, magic) = if payload.starts_with(ZSTD) {
        (Format::ImageZstd, ZSTD)
    } else if payload.starts_with(GZIP) {
        (Format::ImageGz, GZIP)
    } else if payload.starts_with(BZIP2) {
        (Format::ImageBz2, BZIP2)
    } else {
        return Err(format!(
            "the bzImage's payload is {}, and libkrun decompresses only zstd, gzip and bzip2",
            compressor(payload)
        ));
    };
    match find(k, magic) {
        Some(first) if first == start => Ok(format),
        Some(first) => Err(format!(
            "the bzImage's payload starts at byte {start}, but its compressor's magic first \
             appears at byte {first}; libkrun would decompress from there"
        )),
        None => unreachable!("the payload itself starts with the magic"),
    }
}

/// The format of an arm64 kernel: a bare `Image`, a gzip of one, or an EFI zboot image of one.
pub fn aarch64(k: &[u8]) -> Result<Format, String> {
    if k.get(0x38..0x3c) == Some(b"ARM\x64") {
        return Ok(Format::Raw);
    }
    if k.starts_with(GZIP) {
        return Ok(Format::PeGz);
    }
    // EFI zboot: a PE file whose header names the payload's offset (at 8) and compressor (at 24).
    if k.starts_with(b"MZ") && k.get(4..8) == Some(b"zimg") {
        let offset = le32(k, 8).ok_or("the zboot header is cut short")? as usize;
        let kind = k.get(24..32).unwrap_or_default();
        if !kind.starts_with(b"gzip") {
            return Err(format!(
                "the zboot kernel's payload is {:?}, and libkrun decompresses only gzip on arm64",
                String::from_utf8_lossy(kind).trim_end_matches('\0')
            ));
        }
        return match find(k, GZIP) {
            Some(first) if first == offset => Ok(Format::PeGz),
            Some(first) => Err(format!(
                "the zboot payload starts at byte {offset}, but gzip's magic first appears at \
                 byte {first}; libkrun would decompress from there"
            )),
            None => Err("the zboot kernel names gzip but holds none".into()),
        };
    }
    Err("the kernel is not an arm64 Image, a gzip of one, or an EFI zboot image".into())
}

/// The format of `k` for the machine this runs on.
pub fn detect(k: &[u8]) -> Result<Format, String> {
    if cfg!(target_arch = "x86_64") {
        x86_64(k)
    } else if cfg!(target_arch = "aarch64") {
        aarch64(k)
    } else {
        Err("libkrun boots x86_64 and aarch64 guests only".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A bzImage with `sects` setup sectors and `payload` at `payload_offset`.
    fn bzimage(sects: u8, payload_offset: u32, payload: &[u8], before: &[u8]) -> Vec<u8> {
        let mut k = vec![0u8; 0x300];
        k[0x1f1] = sects;
        k[0x202..0x206].copy_from_slice(b"HdrS");
        k[0x248..0x24c].copy_from_slice(&payload_offset.to_le_bytes());
        let pm = (if sects == 0 { 4 } else { sects as usize } + 1) * 512;
        k.resize(pm, 0);
        k.extend_from_slice(before);
        k.resize(pm + payload_offset as usize, 0);
        k.extend_from_slice(payload);
        k.extend_from_slice(&[0u8; 64]);
        k
    }

    #[test]
    fn a_zstd_bzimage_is_image_zstd_whatever_its_setup_size() {
        for sects in [0u8, 1, 27, 33] {
            let k = bzimage(sects, 0x3b0, &[0x28, 0xb5, 0x2f, 0xfd, 1, 2, 3], &[]);
            assert_eq!(x86_64(&k), Ok(Format::ImageZstd), "{sects} sectors");
        }
    }

    #[test]
    fn gzip_and_bzip2_bzimages_get_their_own_formats() {
        let k = bzimage(10, 0x100, &[0x1f, 0x8b, 0x08, 0], &[]);
        assert_eq!(x86_64(&k), Ok(Format::ImageGz));
        let k = bzimage(10, 0x100, b"BZh91AY", &[]);
        assert_eq!(x86_64(&k), Ok(Format::ImageBz2));
    }

    #[test]
    fn an_xz_bzimage_is_refused_by_name() {
        let k = bzimage(10, 0x100, &[0xfd, b'7', b'z', b'X', b'Z', 0], &[]);
        let e = x86_64(&k).unwrap_err();
        assert!(e.contains("xz"), "{e}");
    }

    #[test]
    fn a_stray_magic_before_the_payload_is_refused_because_libkrun_would_start_there() {
        let zstd = [0x28, 0xb5, 0x2f, 0xfd];
        let k = bzimage(10, 0x200, &zstd, &zstd);
        let e = x86_64(&k).unwrap_err();
        assert!(e.contains("first appears"), "{e}");
    }

    #[test]
    fn an_elf_is_elf_and_garbage_is_refused() {
        assert_eq!(x86_64(b"\x7fELF\x02\x01\x01"), Ok(Format::Elf));
        assert!(x86_64(&[0u8; 4096]).is_err());
        assert!(x86_64(&[]).is_err());
    }

    #[test]
    fn a_payload_offset_past_the_end_is_an_error_not_a_panic() {
        let mut k = bzimage(4, 0, &[0x28, 0xb5, 0x2f, 0xfd], &[]);
        k[0x248..0x24c].copy_from_slice(&u32::MAX.to_le_bytes());
        assert!(x86_64(&k).unwrap_err().contains("past its end"));
    }

    #[test]
    fn arm64_image_gzip_and_zboot_are_told_apart() {
        let mut image = vec![0u8; 0x40];
        image[0x38..0x3c].copy_from_slice(b"ARM\x64");
        assert_eq!(aarch64(&image), Ok(Format::Raw));
        assert_eq!(aarch64(&[0x1f, 0x8b, 0x08, 0, 0]), Ok(Format::PeGz));

        let mut zboot = vec![0u8; 0x200];
        zboot[0..2].copy_from_slice(b"MZ");
        zboot[4..8].copy_from_slice(b"zimg");
        zboot[8..12].copy_from_slice(&0x100u32.to_le_bytes());
        zboot[24..28].copy_from_slice(b"gzip");
        zboot[0x100..0x103].copy_from_slice(&[0x1f, 0x8b, 0x08]);
        assert_eq!(aarch64(&zboot), Ok(Format::PeGz));

        zboot[24..28].copy_from_slice(b"zstd");
        assert!(aarch64(&zboot).unwrap_err().contains("zstd"));
    }

    #[test]
    fn every_format_round_trips_through_its_name() {
        for f in [
            Format::Elf,
            Format::Raw,
            Format::PeGz,
            Format::ImageGz,
            Format::ImageBz2,
            Format::ImageZstd,
        ] {
            assert_eq!(Format::from_name(f.name()), Some(f));
        }
        assert_eq!(Format::from_name("xz"), None);
    }
}
