//! 备份文件的就地压缩（ATM-T-1323）。
//!
//! 用 Windows 自带的透明压缩（WOF，`compact /exe:xpress16k` 用的就是它）：内容、长度、哈希都不变，
//! 照常读，只是占的磁盘少了约三分之二（真机的备份 222 MB → 83 MB，约 0.2 秒）。
//!
//! 压缩过的文件一旦以写方式打开就会整份解压回去，所以只用在写完就不再改的文件上，并放在刷盘之后。

#[cfg(windows)]
pub(crate) use wof::compact_in_place;

/// 别的系统不压：只是省磁盘，备份照旧是完整的。
#[cfg(not(windows))]
pub(crate) fn compact_in_place(_path: &std::path::Path) -> bool {
    false
}

#[cfg(windows)]
mod wof {
    use std::fs::OpenOptions;
    use std::os::windows::io::AsRawHandle;
    use std::path::Path;

    use windows_sys::Win32::Storage::FileSystem::{
        FILE_PROVIDER_COMPRESSION_XPRESS16K, WOF_PROVIDER_FILE,
    };
    use windows_sys::Win32::System::IO::DeviceIoControl;
    use windows_sys::Win32::System::Ioctl::{
        FILE_PROVIDER_CURRENT_VERSION, FILE_PROVIDER_EXTERNAL_INFO_V1, FSCTL_SET_EXTERNAL_BACKING,
        WOF_CURRENT_VERSION, WOF_EXTERNAL_INFO,
    };

    #[repr(C)]
    struct Request {
        wof: WOF_EXTERNAL_INFO,
        file: FILE_PROVIDER_EXTERNAL_INFO_V1,
    }

    /// 就地压缩一个写完的文件。做不到（不是 NTFS、压了不省地方、系统关了这项功能）就保持原样：
    /// 只是省磁盘，不能成为备份失败的理由。返回是否压缩了。
    pub(crate) fn compact_in_place(path: &Path) -> bool {
        let Ok(file) = OpenOptions::new().read(true).write(true).open(path) else {
            return false;
        };
        let request = Request {
            wof: WOF_EXTERNAL_INFO {
                Version: WOF_CURRENT_VERSION,
                Provider: WOF_PROVIDER_FILE,
            },
            file: FILE_PROVIDER_EXTERNAL_INFO_V1 {
                Version: FILE_PROVIDER_CURRENT_VERSION,
                Algorithm: FILE_PROVIDER_COMPRESSION_XPRESS16K,
                Flags: 0,
            },
        };
        let mut returned = 0u32;
        // SAFETY: 句柄在调用期间有效；输入缓冲区是上面这个 `repr(C)` 结构，长度如实；没有输出缓冲区。
        let done = unsafe {
            DeviceIoControl(
                file.as_raw_handle(),
                FSCTL_SET_EXTERNAL_BACKING,
                (&raw const request).cast(),
                size_of::<Request>() as u32,
                std::ptr::null_mut(),
                0,
                &mut returned,
                std::ptr::null_mut(),
            )
        };
        done != 0 && file.sync_all().is_ok()
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;
    use std::os::windows::ffi::OsStrExt;
    use std::path::Path;
    use windows_sys::Win32::Storage::FileSystem::GetCompressedFileSizeW;

    fn on_disk(path: &Path) -> u64 {
        let wide: Vec<u16> = path.as_os_str().encode_wide().chain([0]).collect();
        let mut high = 0u32;
        let low = unsafe { GetCompressedFileSizeW(wide.as_ptr(), &mut high) };
        (u64::from(high) << 32) | u64::from(low)
    }

    #[test]
    fn a_compacted_file_reads_the_same_and_takes_less_room() {
        let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../target/store-tests/compact");
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("text.bin");
        let body = "任务、进度与记录 task record progress\n".repeat(60_000);
        std::fs::write(&path, &body).unwrap();
        if !compact_in_place(&path) {
            eprintln!("this volume has no transparent compression; nothing to measure");
            return;
        }
        assert_eq!(std::fs::metadata(&path).unwrap().len(), body.len() as u64);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), body);
        // 刷盘没有把它解压回去。
        assert!(on_disk(&path) * 2 < body.len() as u64, "{}", on_disk(&path));
        // 复制出去的是普通文件，能写。
        let copy = dir.join("copy.bin");
        std::fs::copy(&path, &copy).unwrap();
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), body);
        std::fs::write(&copy, "x").unwrap();
        // 不存在的文件：什么都不做。
        assert!(!compact_in_place(&dir.join("missing.bin")));
    }
}
