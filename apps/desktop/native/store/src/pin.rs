//! 钉住的目录（W3 r2 P1-R2-01）：写入与搬动期间，目录的身份不能被换掉。
//!
//! Windows 上持有目录句柄、不给 `FILE_SHARE_DELETE`：这个目录本身不能改名、不能删除，它的每一层祖先也不能改名
//! （实测：钉住子目录时改祖先的名得到 ERROR_ACCESS_DENIED，改它自己的名得到 ERROR_SHARING_VIOLATION）。
//! 所以钉住之后，句柄的最终路径（`GetFinalPathNameByHandleW`，不含任何 junction / 符号链接）一直指向这个目录。
//!
//! 新目录用 `NtCreateFile(FILE_CREATE)` 相对父目录的句柄排他新建，建出来就是钉住的：名字已经存在
//! （目录、文件、junction）就失败，中间没有「先建再打开」的空档可以被换掉。
//!
//! macOS 没有这层保护：按路径打开、新建，身份是设备号 + inode。

use std::ffi::OsStr;
use std::fs::File;
use std::path::{Path, PathBuf};

/// 要搬走的一个已有目录（peer W6 r4 P1-03：恢复把暂存换入成项目附件目录）。不跟随链接地打开，句柄带 DELETE
/// 权限、共享方式不含 `FILE_SHARE_DELETE`；打开时核对它是目录、不是链接、最终路径就是钉住的父目录里的那个名字。
/// 从打开到 [`Movable::move_into`] 生效，别人改不了它的名、删不掉它，这个名字上也换不成别的东西——核对的
/// 与搬走的是同一个对象。改名按句柄做。
pub(crate) struct Movable {
    file: File,
    path: PathBuf,
}

/// [`open_movable`] 发现这个名字上是链接、不是目录，或者打开的不是父目录里的这一项。
pub(crate) const NOT_MOVABLE: &str = "not a plain directory inside its pinned parent";

/// 打开 `parent` 里的 `name` 准备搬走（见 [`Movable`]）。不存在时报 NotFound；是链接、普通文件或别处的目录时报
/// [`NOT_MOVABLE`]（`ErrorKind::InvalidData`）。
pub(crate) fn open_movable(parent: &Dir, name: &OsStr) -> std::io::Result<Movable> {
    single(name)?;
    let path = parent.path().join(name);
    let file = imp::open_movable(&path)?;
    Ok(Movable { file, path })
}

impl Movable {
    /// 按句柄改名成钉住的 `dir` 里的 `name`；名字已存在就失败（不替换）。成功后刷盘。
    pub(crate) fn move_into(self, dir: &Dir, name: &OsStr) -> std::io::Result<()> {
        single(name)?;
        let to = dir.path().join(name);
        imp::rename_handle(&self.file, &self.path, &to)?;
        self.file
            .sync_all()
            .map_err(|e| std::io::Error::new(e.kind(), format!("flush {}: {e}", to.display())))
    }
}

/// 交给 SQLite 打开的写法：`\\?\C:\…` 换成普通的 `C:\…`。指的是同一个文件，只是换个写法。
///
/// SQLite 3.51.0～3.53.x 只看开头两个反斜杠，把 `\\?\` 写法当成网络路径，走另一套加锁办法；读连接池里两条连接
/// 同时动同一个读槽时会漏掉一把读锁，从此 WAL 收不回来，只增不减直到进程退出（ATM-T-1326）。3.54 修了这个判断，
/// 但它同时改了子查询里 JSON 的类型，不能只为这个升级。
///
/// 只有 `\\?\` 写法才能指到的位置原样保留：太长的、带尾点或尾空格的、与设备同名的，以及真正的网络路径。
pub(crate) fn for_sqlite(path: &Path) -> std::borrow::Cow<'_, Path> {
    use std::borrow::Cow;
    /// 普通写法最长 259 个字符，还要给 `-journal` 这类后缀留地方。
    const PLAIN_MAX: usize = 240;
    let plain = path
        .to_str()
        .and_then(|p| p.strip_prefix(r"\\?\"))
        .filter(|p| p.as_bytes().get(1..3) == Some(br":\") && p.encode_utf16().count() <= PLAIN_MAX)
        .map(Path::new)
        // 系统对普通写法会做的归一化（去尾点、认设备名）一样都用不上，才是同一个文件。
        .filter(|p| std::path::absolute(p).is_ok_and(|full| full.as_os_str() == p.as_os_str()));
    plain.map_or(Cow::Borrowed(path), Cow::Borrowed)
}

/// 一个钉住的目录。
pub(crate) struct Dir {
    #[cfg_attr(not(windows), allow(dead_code))]
    file: File,
    path: PathBuf,
    /// (卷序列号, 文件号)；macOS 是 (设备号, inode)。
    id: (u32, u64),
}

impl Dir {
    /// 句柄的最终路径：真实位置，不含链接。钉住期间不变。
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// (卷序列号, 文件号)：同一个目录任何时候读到的都相同。
    pub(crate) fn id(&self) -> (u32, u64) {
        self.id
    }

    /// `path`（跟随链接）现在就是这个目录。
    #[cfg(not(windows))]
    pub(crate) fn is(&self, path: &Path) -> bool {
        std::fs::metadata(path).is_ok_and(|meta| imp::identity(&meta) == self.id)
    }

    /// 测试用：让守卫的身份核对对不上，等于「钉住之后这个名字被换成了别的目录」。
    #[cfg(test)]
    pub(crate) fn forge_identity(&mut self) {
        self.id.1 ^= 1;
    }
}

/// 打开一个已存在的目录并钉住（跟随链接：钉住的是链接的目标）。
pub(crate) fn open(path: &Path) -> std::io::Result<Dir> {
    imp::open(path)
}

/// 在 `parent` 里排他新建子目录 `name` 并钉住。`name` 必须是单个分量。
pub(crate) fn create(parent: &Dir, name: &OsStr) -> std::io::Result<Dir> {
    single(name)?;
    imp::create(parent, name)
}

fn single(name: &OsStr) -> std::io::Result<()> {
    let single = Path::new(name).components().count() == 1
        && matches!(
            Path::new(name).components().next(),
            Some(std::path::Component::Normal(_))
        );
    if !single {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidInput,
            format!(
                "{} is not a single path component",
                Path::new(name).display()
            ),
        ));
    }
    Ok(())
}

#[cfg(windows)]
mod imp {
    use super::Dir;
    use std::ffi::{OsStr, OsString, c_void};
    use std::fs::File;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use std::os::windows::io::{AsRawHandle, FromRawHandle, RawHandle};
    use std::path::{Path, PathBuf};

    const FILE_LIST_DIRECTORY: u32 = 0x0001;
    const FILE_ADD_FILE: u32 = 0x0002;
    const FILE_ADD_SUBDIRECTORY: u32 = 0x0004;
    const FILE_TRAVERSE: u32 = 0x0020;
    const FILE_READ_ATTRIBUTES: u32 = 0x0080;
    const DELETE: u32 = 0x0001_0000;
    const SYNCHRONIZE: u32 = 0x0010_0000;
    /// 钉住要的权限：列目录、在里面建东西、读属性。不要 DELETE：持有 DELETE 的句柄会让目录里的条目都改不了名
    /// （实测 ERROR_SHARING_VIOLATION），里面的原子改名就做不成了。
    const ACCESS: u32 = FILE_LIST_DIRECTORY
        | FILE_ADD_FILE
        | FILE_ADD_SUBDIRECTORY
        | FILE_TRAVERSE
        | FILE_READ_ATTRIBUTES
        | SYNCHRONIZE;
    const FILE_SHARE_READ: u32 = 0x1;
    const FILE_SHARE_WRITE: u32 = 0x2;
    /// 共享方式里故意没有 FILE_SHARE_DELETE：这就是「钉住」。
    const SHARE: u32 = FILE_SHARE_READ | FILE_SHARE_WRITE;
    const OPEN_EXISTING: u32 = 3;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_ATTRIBUTE_NORMAL: u32 = 0x80;
    const FILE_CREATE: u32 = 2;
    const FILE_DIRECTORY_FILE: u32 = 0x0000_0001;
    const FILE_SYNCHRONOUS_IO_NONALERT: u32 = 0x0000_0020;
    const FILE_OPEN_FOR_BACKUP_INTENT: u32 = 0x0000_4000;
    const OBJ_CASE_INSENSITIVE: u32 = 0x40;
    const FILE_RENAME_INFO_CLASS: i32 = 3;
    const INVALID_HANDLE_VALUE: isize = -1;

    #[repr(C)]
    struct UnicodeString {
        length: u16,
        maximum_length: u16,
        buffer: *mut u16,
    }

    #[repr(C)]
    struct ObjectAttributes {
        length: u32,
        root_directory: RawHandle,
        object_name: *mut UnicodeString,
        attributes: u32,
        security_descriptor: *mut c_void,
        security_quality_of_service: *mut c_void,
    }

    #[repr(C)]
    struct IoStatusBlock {
        status: usize,
        information: usize,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn CreateFileW(
            name: *const u16,
            access: u32,
            share: u32,
            security: *mut c_void,
            disposition: u32,
            flags: u32,
            template: RawHandle,
        ) -> RawHandle;
        fn GetFinalPathNameByHandleW(handle: RawHandle, buf: *mut u16, len: u32, flags: u32)
        -> u32;
        fn GetFileInformationByHandle(handle: RawHandle, info: *mut [u32; 13]) -> i32;
        fn SetFileInformationByHandle(
            handle: RawHandle,
            class: i32,
            info: *const c_void,
            size: u32,
        ) -> i32;
    }

    #[link(name = "ntdll")]
    unsafe extern "system" {
        fn NtCreateFile(
            handle: *mut RawHandle,
            access: u32,
            attributes: *mut ObjectAttributes,
            status: *mut IoStatusBlock,
            allocation: *mut i64,
            file_attributes: u32,
            share: u32,
            disposition: u32,
            options: u32,
            ea: *mut c_void,
            ea_length: u32,
        ) -> i32;
        fn RtlNtStatusToDosError(status: i32) -> u32;
    }

    fn wide(s: &OsStr) -> Vec<u16> {
        s.encode_wide().collect()
    }

    /// 句柄的最终路径（`\\?\` 形，链接都已解析）。
    fn final_path(file: &File) -> std::io::Result<PathBuf> {
        let mut buf = vec![0u16; 512];
        loop {
            // SAFETY: 句柄在 `file` 存活期间有效；缓冲区长度如实传入，函数只写 `len` 个以内的 u16。
            let n = unsafe {
                GetFinalPathNameByHandleW(
                    file.as_raw_handle(),
                    buf.as_mut_ptr(),
                    buf.len() as u32,
                    0,
                )
            } as usize;
            if n == 0 {
                return Err(std::io::Error::last_os_error());
            }
            if n < buf.len() {
                return Ok(PathBuf::from(OsString::from_wide(&buf[..n])));
            }
            buf.resize(n + 1, 0);
        }
    }

    /// BY_HANDLE_FILE_INFORMATION 里的 (卷序列号, 文件号)。
    fn identity(file: &File) -> std::io::Result<(u32, u64)> {
        let mut info = [0u32; 13];
        // SAFETY: 句柄有效；结构是 13 个 DWORD，按 Win32 布局：7 卷序列号、11/12 文件号的高/低位。
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok((info[7], (u64::from(info[11]) << 32) | u64::from(info[12])))
    }

    fn checked(file: File) -> std::io::Result<Dir> {
        let meta = file.metadata()?;
        if !meta.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::NotADirectory,
                "not a directory",
            ));
        }
        let path = final_path(&file)?;
        let id = identity(&file)?;
        Ok(Dir { file, path, id })
    }

    /// 要搬走的目录打开时的共享方式：同样不含 FILE_SHARE_DELETE，打开期间别人改不了它的名（peer W6 r4 P1-03）。
    const MOVABLE_SHARE: u32 = SHARE;

    fn open_shared(path: &Path, access: u32, share: u32, flags: u32) -> std::io::Result<File> {
        let name: Vec<u16> = wide(path.as_os_str()).into_iter().chain(Some(0)).collect();
        // SAFETY: `name` 以 0 结尾、调用期间存活；其余指针参数按文档可为空。
        let h = unsafe {
            CreateFileW(
                name.as_ptr(),
                access,
                share,
                std::ptr::null_mut(),
                OPEN_EXISTING,
                FILE_FLAG_BACKUP_SEMANTICS | flags,
                std::ptr::null_mut(),
            )
        };
        if h as isize == INVALID_HANDLE_VALUE {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: 刚打开的有效句柄，所有权交给 File（drop 时关闭）。
        Ok(unsafe { File::from_raw_handle(h) })
    }

    pub(super) fn open(path: &Path) -> std::io::Result<Dir> {
        checked(open_shared(path, ACCESS, SHARE, 0)?)
    }

    pub(super) fn create(parent: &Dir, name: &OsStr) -> std::io::Result<Dir> {
        let mut units = wide(name);
        let bytes = u16::try_from(units.len() * 2)
            .map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidInput, "name too long"))?;
        let mut object_name = UnicodeString {
            length: bytes,
            maximum_length: bytes,
            buffer: units.as_mut_ptr(),
        };
        let mut attributes = ObjectAttributes {
            length: std::mem::size_of::<ObjectAttributes>() as u32,
            root_directory: parent.file.as_raw_handle(),
            object_name: &mut object_name,
            attributes: OBJ_CASE_INSENSITIVE,
            security_descriptor: std::ptr::null_mut(),
            security_quality_of_service: std::ptr::null_mut(),
        };
        let mut io = IoStatusBlock {
            status: 0,
            information: 0,
        };
        let mut h: RawHandle = std::ptr::null_mut();
        // SAFETY: 所有指针指向本函数里存活到调用结束的局部值；名字相对父目录句柄解析，父句柄由 `parent` 持有。
        let status = unsafe {
            NtCreateFile(
                &mut h,
                ACCESS,
                &mut attributes,
                &mut io,
                std::ptr::null_mut(),
                FILE_ATTRIBUTE_NORMAL,
                SHARE,
                FILE_CREATE,
                FILE_DIRECTORY_FILE | FILE_SYNCHRONOUS_IO_NONALERT | FILE_OPEN_FOR_BACKUP_INTENT,
                std::ptr::null_mut(),
                0,
            )
        };
        if status < 0 {
            // SAFETY: 纯函数，参数是 NTSTATUS。
            let code = unsafe { RtlNtStatusToDosError(status) };
            return Err(std::io::Error::from_raw_os_error(code as i32));
        }
        // SAFETY: 成功时 `h` 是新建目录的有效句柄，所有权交给 File。
        checked(unsafe { File::from_raw_handle(h) })
    }

    /// 见 [`super::open_movable`]。FILE_ADD_FILE（目录的写数据权限）是为了改名后能刷盘。
    pub(super) fn open_movable(path: &Path) -> std::io::Result<File> {
        const FILE_ATTRIBUTE_DIRECTORY: u32 = 0x10;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        let file = transient(|| {
            open_shared(
                path,
                DELETE | FILE_ADD_FILE | FILE_READ_ATTRIBUTES | SYNCHRONIZE,
                MOVABLE_SHARE,
                FILE_FLAG_OPEN_REPARSE_POINT,
            )
        })?;
        let mut info = [0u32; 13];
        // SAFETY: 同 `identity`；第 0 个 DWORD 是文件属性。
        if unsafe { GetFileInformationByHandle(file.as_raw_handle(), &mut info) } == 0 {
            return Err(std::io::Error::last_os_error());
        }
        let refused = || {
            std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                format!("{}: {}", path.display(), super::NOT_MOVABLE),
            )
        };
        if info[0] & FILE_ATTRIBUTE_DIRECTORY == 0 || info[0] & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
            return Err(refused());
        }
        // 不跟随链接打开的就是这个名字本身；最终路径再对一次，确认它就在钉住的父目录里。
        let actual = final_path(&file)?;
        if actual.to_string_lossy().to_lowercase() != path.to_string_lossy().to_lowercase() {
            return Err(refused());
        }
        Ok(file)
    }

    /// 共享冲突（32）与锁冲突（33）重试约 2 秒；其余错误立即返回。
    fn transient<T>(mut f: impl FnMut() -> std::io::Result<T>) -> std::io::Result<T> {
        let mut delay = std::time::Duration::from_millis(10);
        let mut waited = std::time::Duration::ZERO;
        loop {
            match f() {
                Err(e)
                    if matches!(e.raw_os_error(), Some(32 | 33))
                        && waited < std::time::Duration::from_secs(2) =>
                {
                    std::thread::sleep(delay);
                    waited += delay;
                    delay = (delay * 2).min(std::time::Duration::from_millis(250));
                }
                other => return other,
            }
        }
    }

    /// FILE_RENAME_INFO（ReplaceIfExists = FALSE、RootDirectory = NULL、完整目标路径）。
    pub(super) fn rename_handle(file: &File, from: &Path, to: &Path) -> std::io::Result<()> {
        let name = wide(to.as_os_str());
        let bytes = name.len() * 2;
        // 布局（x64）：Flags u32 @0、RootDirectory @8、FileNameLength u32 @16、FileName @20。按 u64 分配保证对齐。
        let size = 20 + bytes + 2;
        let mut buf = vec![0u64; size.div_ceil(8)];
        let base = buf.as_mut_ptr().cast::<u8>();
        // SAFETY: 缓冲区至少 `size` 字节且 8 字节对齐；各字段按上面的偏移写入，名字之后留 0 结尾。
        unsafe {
            std::ptr::write(base.add(16).cast::<u32>(), bytes as u32);
            std::ptr::copy_nonoverlapping(name.as_ptr().cast::<u8>(), base.add(20), bytes);
        }
        // SAFETY: 句柄有效且带 DELETE 权限；信息结构按上面的布局构造，长度如实传入。
        let ok = unsafe {
            SetFileInformationByHandle(
                file.as_raw_handle(),
                FILE_RENAME_INFO_CLASS,
                base.cast(),
                size as u32,
            )
        };
        if ok == 0 {
            let e = std::io::Error::last_os_error();
            return Err(std::io::Error::new(
                e.kind(),
                format!("{} -> {}: {e}", from.display(), to.display()),
            ));
        }
        Ok(())
    }
}

#[cfg(not(windows))]
mod imp {
    use super::Dir;
    use std::ffi::OsStr;
    use std::fs::{File, Metadata};
    use std::os::unix::fs::MetadataExt;
    use std::path::{Path, PathBuf};

    pub(super) fn identity(meta: &Metadata) -> (u32, u64) {
        // 设备号本来就是 32 位。
        (meta.dev() as u32, meta.ino())
    }

    fn hold(path: PathBuf) -> std::io::Result<Dir> {
        let file = File::open(&path)?;
        let meta = file.metadata()?;
        if !meta.is_dir() {
            return Err(std::io::Error::from(std::io::ErrorKind::NotADirectory));
        }
        Ok(Dir {
            file,
            path,
            id: identity(&meta),
        })
    }

    pub(super) fn open(path: &Path) -> std::io::Result<Dir> {
        hold(std::fs::canonicalize(path)?)
    }

    pub(super) fn create(parent: &Dir, name: &OsStr) -> std::io::Result<Dir> {
        let path = parent.path.join(name);
        std::fs::create_dir(&path)?;
        hold(path)
    }

    pub(super) fn open_movable(path: &Path) -> std::io::Result<File> {
        let meta = std::fs::symlink_metadata(path)?;
        if !meta.is_dir() {
            return Err(std::io::Error::new(
                std::io::ErrorKind::InvalidData,
                super::NOT_MOVABLE,
            ));
        }
        File::open(path)
    }

    pub(super) fn rename_handle(_: &File, from: &Path, to: &Path) -> std::io::Result<()> {
        if std::fs::symlink_metadata(to).is_ok() {
            return Err(std::io::Error::from(std::io::ErrorKind::AlreadyExists));
        }
        std::fs::rename(from, to)
    }
}

#[cfg(all(test, windows))]
mod tests {
    use super::*;

    #[test]
    fn sqlite_gets_the_plain_spelling_when_it_names_the_same_file() {
        let given = |p: &str| for_sqlite(Path::new(p)).display().to_string();
        assert_eq!(given(r"\\?\C:\data\atm.sqlite"), r"C:\data\atm.sqlite");
        assert_eq!(
            given(r"\\?\R:\数据 根\atm.sqlite"),
            r"R:\数据 根\atm.sqlite"
        );
        let long = format!(r"\\?\C:\{}\atm.sqlite", "d".repeat(240));
        for kept in [
            r"C:\data\atm.sqlite",
            r"\\?\UNC\server\share\atm.sqlite",
            r"\\server\share\atm.sqlite",
            r"\\?\C:\data.\atm.sqlite",
            r"\\?\C:\data\atm ",
            r"\\?\C:\data\nul",
            r"\\?\C:\a\..\atm.sqlite",
            r"\\?\Volume{0}\atm.sqlite",
            long.as_str(),
        ] {
            assert_eq!(given(kept), kept);
        }
    }

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::var_os("CARGO_TARGET_DIR")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
                    .parent()
                    .unwrap()
                    .join("target")
            })
            .join("store-unit")
            .join(name);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn junction(alias: &Path, target: &Path) {
        let status = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(alias)
            .arg(target)
            .stdout(std::process::Stdio::null())
            .status()
            .unwrap();
        assert!(status.success());
    }

    /// 钉住的目录与它的祖先都改不了名、删不掉；钉住的目录里照常能建东西。
    #[test]
    fn a_pinned_directory_keeps_its_place() {
        let base = scratch("pin-place");
        let outer = open(&base).unwrap();
        let a = create(&outer, OsStr::new("a")).unwrap();
        let b = create(&a, OsStr::new("b")).unwrap();
        assert!(std::fs::rename(base.join("a"), base.join("a2")).is_err());
        assert!(std::fs::rename(base.join("a/b"), base.join("a/b2")).is_err());
        assert!(std::fs::remove_dir_all(base.join("a/b")).is_err());
        assert!(base.join("a/b").is_dir());
        std::fs::write(b.path().join("f"), b"x").unwrap();
        assert_eq!(std::fs::read(base.join("a/b/f")).unwrap(), b"x");
        // 钉住的目录里的条目照常能改名。
        std::fs::rename(b.path().join("f"), b.path().join("g")).unwrap();
        // 阳性对照：放开之后就能改名。
        drop((b, a));
        std::fs::rename(base.join("a"), base.join("a2")).unwrap();
        drop(outer);
        std::fs::remove_dir_all(&base).unwrap();
    }

    /// 排他新建：名字被目录、文件或 junction 占了都失败，junction 的目标不变。名字只能是单个分量。
    #[test]
    fn create_never_reuses_an_existing_name() {
        let base = scratch("pin-exclusive");
        let elsewhere = base.join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        std::fs::create_dir(base.join("taken-dir")).unwrap();
        std::fs::write(base.join("taken-file"), b"x").unwrap();
        junction(&base.join("taken-link"), &elsewhere);
        let outer = open(&base).unwrap();
        for name in ["taken-dir", "taken-file", "taken-link", "TAKEN-DIR"] {
            let e = create(&outer, OsStr::new(name)).err();
            assert_eq!(
                e.map(|e| e.kind()),
                Some(std::io::ErrorKind::AlreadyExists),
                "{name}"
            );
        }
        for name in ["..", "a\\b", "a/b", "."] {
            assert!(create(&outer, OsStr::new(name)).is_err(), "{name}");
        }
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        let fresh = create(&outer, OsStr::new("fresh")).unwrap();
        assert_eq!(
            fresh.path().file_name(),
            Some(OsStr::new("fresh")),
            "{}",
            fresh.path().display()
        );
        drop((fresh, outer));
        std::fs::remove_dir(base.join("taken-link")).unwrap();
        std::fs::remove_dir_all(&base).unwrap();
    }
}
