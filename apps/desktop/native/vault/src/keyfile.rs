//! `<数据目录>/vault/keyring.dpapi` 的读写（规格 §3.2，ADR-020 §2.1）。
//!
//! - 文件 = DPAPI（当前用户、`CRYPTPROTECT_UI_FORBIDDEN`、用途 [`KEYRING_ENTROPY`]）封存的明文，原样字节；
//!   DPAPI 调用经 [`Sealer`] 注入（正式实现是 `atm_sync::dpapi` 带上这个用途，宿主接线），本 crate 不另写一份；
//! - 写：`keyring.dpapi.<pid>.tmp` → `FlushFileBuffers` → `MoveFileExW(REPLACE_EXISTING | WRITE_THROUGH)`；
//!   目录与文件设仅当前用户 + SYSTEM 的受保护 ACL（[`crate::acl`]）。macOS 上加密用旁边的主钥文件
//!   （`atm_sync::dpapi::protect_in`），改名之后把目录也落盘；
//! - 打开前自检：16 个随机字节 protect→unprotect 往返，且密文里不含这 16 个字节（[`self_test`]）。
//!   不通过就整个密钥库不可用，**绝不退回明文**。
//!
//! [`KEYRING_ENTROPY`]: crate::limits::KEYRING_ENTROPY

use std::fs::{self, OpenOptions};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

use crate::keyring::Keyring;
use crate::limits::{KEYRING_FILE, KEYRING_FILE_MAX, KEYRING_PLAIN_MAX};
use crate::secret::SecretBytes;
use crate::{VaultError, acl};

/// DPAPI 端口：用途已经绑定好（keyring 用 `KEYRING_ENTROPY`）。用例可以换成坏掉或假的实现。
pub trait Sealer: Send + Sync {
    fn protect(&self, data: &[u8]) -> Option<Vec<u8>>;
    fn unprotect(&self, sealed: &[u8]) -> Option<Vec<u8>>;
}

/// 自检（§3.2）：16 个随机字节往返，密文里不得含明文。取不到随机数也算失败。
pub fn self_test(sealer: &dyn Sealer) -> bool {
    let Some(probe) = atm_sync_protocol::encoding::random_bytes::<16>() else {
        return false;
    };
    let Some(sealed) = sealer.protect(&probe) else {
        return false;
    };
    if sealed.windows(probe.len()).any(|w| w == probe) {
        return false;
    }
    sealer
        .unprotect(&sealed)
        .map(SecretBytes::new)
        .is_some_and(|back| back.expose_secret() == probe)
}

/// keyring 文件读不出来的原因（只给诊断用，不含钥匙）。
#[derive(Debug)]
pub enum KeyringError {
    /// 文件在，但 DPAPI 解不开（换了 Windows 用户或电脑、文件被改）。
    Unsealable,
    /// 解得开，但内容不是合法的 keyring。
    Corrupt,
    /// 这一次加密失败。
    Protect,
    Io(io::Error),
}

impl std::fmt::Display for KeyringError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Unsealable => f.write_str("keyring.dpapi cannot be opened by this account"),
            Self::Corrupt => f.write_str("keyring.dpapi is not a valid keyring"),
            Self::Protect => f.write_str("the keyring could not be sealed"),
            Self::Io(e) => write!(f, "keyring.dpapi: {e}"),
        }
    }
}

impl From<KeyringError> for VaultError {
    fn from(e: KeyringError) -> Self {
        match e {
            KeyringError::Corrupt => VaultError::Corrupt,
            other => VaultError::Unavailable(other.to_string()),
        }
    }
}

/// `<数据目录>/vault/` 下的 keyring 文件。
pub struct KeyringFile {
    dir: PathBuf,
    sealer: Box<dyn Sealer>,
}

impl KeyringFile {
    /// `dir` 是 `<数据目录>/vault`。不碰磁盘。
    pub fn new(dir: &Path, sealer: Box<dyn Sealer>) -> Self {
        Self {
            dir: dir.to_path_buf(),
            sealer,
        }
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn path(&self) -> PathBuf {
        self.dir.join(KEYRING_FILE)
    }

    pub fn sealer(&self) -> &dyn Sealer {
        self.sealer.as_ref()
    }

    /// 读 keyring。文件不存在为 `Ok(None)`（这台电脑还没有密钥库）。
    ///
    /// 有界读取（评审 r3 P2-02）：文件超过 [`KEYRING_FILE_MAX`] 当作损坏，不把任意大的文件读进内存；解出的明文
    /// 由会清零的 [`SecretBytes`] 持有，超过 [`KEYRING_PLAIN_MAX`] 由 [`Keyring::parse`] 的解析预算拒绝（损坏）。
    pub fn load(&self) -> Result<Option<Keyring>, KeyringError> {
        let file = match fs::File::open(self.path()) {
            Ok(f) => f,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(KeyringError::Io(e)),
        };
        let mut sealed = Vec::new();
        file.take(KEYRING_FILE_MAX as u64 + 1)
            .read_to_end(&mut sealed)
            .map_err(KeyringError::Io)?;
        if sealed.len() > KEYRING_FILE_MAX {
            return Err(KeyringError::Corrupt);
        }
        let plain = self
            .sealer
            .unprotect(&sealed)
            .map(SecretBytes::new)
            .ok_or(KeyringError::Unsealable)?;
        Keyring::parse(&plain)
            .map(Some)
            .map_err(|_| KeyringError::Corrupt)
    }

    /// 原子替换整个文件（§3.2「写入」）。目录不在就建，目录与文件都设受保护 ACL。
    pub fn save(&self, keyring: &Keyring) -> Result<(), KeyringError> {
        let plain = keyring.to_plain().map_err(|_| KeyringError::Corrupt)?;
        // 不写一份自己读不回来的 keyring（评审 r3 P2-02）。
        if plain.len() > KEYRING_PLAIN_MAX {
            return Err(KeyringError::Corrupt);
        }
        let sealed = self
            .sealer
            .protect(plain.expose_secret())
            .ok_or(KeyringError::Protect)?;
        drop(plain);
        fs::create_dir_all(&self.dir).map_err(KeyringError::Io)?;
        acl::protect_dir(&self.dir).map_err(KeyringError::Io)?;
        let tmp = self
            .dir
            .join(format!("{KEYRING_FILE}.{}.tmp", std::process::id()));
        let written = write_tmp(&tmp, &sealed).and_then(|()| replace(&tmp, &self.path()));
        if written.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        written.map_err(KeyringError::Io)
    }
}

fn write_tmp(tmp: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut f = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .open(tmp)?;
    // 写内容之前先收紧 ACL：密文从不出现在继承来的 ACL 下。
    acl::protect_file(tmp)?;
    f.write_all(bytes)?;
    // Windows 上是 FlushFileBuffers。
    f.sync_all()
}

#[cfg(windows)]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::Storage::FileSystem::{
        MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH, MoveFileExW,
    };
    let wide = |p: &Path| -> Vec<u16> { p.as_os_str().encode_wide().chain(Some(0)).collect() };
    let (a, b) = (wide(from), wide(to));
    // SAFETY: both paths are NUL-terminated UTF-16 buffers alive for the call.
    let ok = unsafe {
        MoveFileExW(
            a.as_ptr(),
            b.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    };
    if ok == 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(())
    }
}

#[cfg(not(windows))]
fn replace(from: &Path, to: &Path) -> io::Result<()> {
    fs::rename(from, to)?;
    // 库马上就要引用新钥匙：改名没落盘就断电的话，库里的值再也解不开。
    fs::File::open(to.parent().unwrap_or(Path::new(".")))?.sync_all()
}
