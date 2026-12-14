use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};

pub(crate) const MAX_PRIVATE_CREDENTIAL_FILE_BYTES: usize = 64 * 1024;

#[cfg(windows)]
fn to_windows_api_path(path: &Path) -> io::Result<Vec<u16>> {
    use std::os::windows::ffi::OsStrExt;

    const LEGACY_MAX_PATH: usize = 248;
    const SEP: u16 = b'\\' as u16;
    const ALT_SEP: u16 = b'/' as u16;
    const QUERY: u16 = b'?' as u16;
    const COLON: u16 = b':' as u16;
    const DOT: u16 = b'.' as u16;
    const VERBATIM_PREFIX: &[u16] = &[SEP, SEP, QUERY, SEP];
    const NT_PREFIX: &[u16] = &[SEP, QUERY, QUERY, SEP];
    const UNC_PREFIX: &[u16] = &[
        SEP,
        SEP,
        QUERY,
        SEP,
        b'U' as u16,
        b'N' as u16,
        b'C' as u16,
        SEP,
    ];

    let encode = |path: &Path| -> io::Result<Vec<u16>> {
        let mut encoded: Vec<u16> = path.as_os_str().encode_wide().collect();
        if encoded.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "Windows paths cannot contain null characters",
            ));
        }
        encoded.push(0);
        Ok(encoded)
    };

    let encoded = encode(path)?;
    if encoded.starts_with(VERBATIM_PREFIX)
        || encoded.starts_with(NT_PREFIX)
        || encoded.as_slice() == [0]
    {
        return Ok(encoded);
    }
    if encoded.len() < LEGACY_MAX_PATH {
        match encoded.as_slice() {
            [drive, COLON, 0] | [drive, COLON, SEP | ALT_SEP, ..]
                if *drive != SEP && *drive != ALT_SEP =>
            {
                return Ok(encoded);
            }
            [SEP | ALT_SEP, SEP | ALT_SEP, ..] => return Ok(encoded),
            _ => {}
        }
    }

    let absolute = std::path::absolute(path)?;
    let encoded = encode(&absolute)?;
    let (prefix, suffix) = match encoded.as_slice() {
        [_, COLON, SEP, ..] => (VERBATIM_PREFIX, encoded.as_slice()),
        [SEP, SEP, DOT, SEP, rest @ ..] => (VERBATIM_PREFIX, rest),
        [SEP, SEP, QUERY, SEP, ..] | [SEP, QUERY, QUERY, SEP, ..] => (&[][..], encoded.as_slice()),
        [SEP, SEP, rest @ ..] => (UNC_PREFIX, rest),
        _ => (&[][..], encoded.as_slice()),
    };
    let mut normalized = Vec::with_capacity(prefix.len() + suffix.len());
    normalized.extend_from_slice(prefix);
    normalized.extend_from_slice(suffix);
    Ok(normalized)
}

#[cfg(windows)]
fn create_owner_only_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::io::{FromRawHandle, RawHandle};
    use std::ptr;
    use winapi::shared::minwindef::HLOCAL;
    use winapi::shared::sddl::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use winapi::um::fileapi::{CreateFileW, CREATE_NEW};
    use winapi::um::handleapi::INVALID_HANDLE_VALUE;
    use winapi::um::minwinbase::SECURITY_ATTRIBUTES;
    use winapi::um::winbase::LocalFree;
    use winapi::um::winnt::{
        FILE_ATTRIBUTE_TEMPORARY, FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE,
        GENERIC_READ, GENERIC_WRITE, PSECURITY_DESCRIPTOR,
    };

    let sddl: Vec<u16> = "D:P(A;;FA;;;OW)\0".encode_utf16().collect();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();

    if unsafe {
        ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            SDDL_REVISION_1 as u32,
            &mut descriptor,
            ptr::null_mut(),
        )
    } == 0
    {
        return Err(io::Error::last_os_error());
    }

    let mut security_attributes = SECURITY_ATTRIBUTES {
        nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
        lpSecurityDescriptor: descriptor,
        bInheritHandle: 0,
    };
    let path = to_windows_api_path(path)?;
    let handle = unsafe {
        CreateFileW(
            path.as_ptr(),
            GENERIC_READ | GENERIC_WRITE,
            FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
            &mut security_attributes,
            CREATE_NEW,
            FILE_ATTRIBUTE_TEMPORARY,
            ptr::null_mut(),
        )
    };
    let error = (handle == INVALID_HANDLE_VALUE).then(io::Error::last_os_error);

    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    if let Some(error) = error {
        Err(error)
    } else {
        Ok(unsafe { std::fs::File::from_raw_handle(handle as RawHandle) })
    }
}

#[cfg(windows)]
pub(crate) fn create_private_named_temp_file(
    builder: &mut tempfile::Builder<'_, '_>,
    parent: &Path,
) -> io::Result<tempfile::NamedTempFile> {
    builder.make_in(parent, create_owner_only_file)
}

#[cfg(windows)]
fn create_private_temporary_file(parent: &Path) -> io::Result<tempfile::NamedTempFile> {
    create_private_named_temp_file(&mut tempfile::Builder::new(), parent)
}

#[cfg(windows)]
fn persist_private_temporary_file(
    temporary: tempfile::NamedTempFile,
    path: &Path,
) -> io::Result<()> {
    use winapi::um::fileapi::SetFileAttributesW;
    use winapi::um::winbase::{MoveFileExW, MOVEFILE_REPLACE_EXISTING, MOVEFILE_WRITE_THROUGH};
    use winapi::um::winnt::{FILE_ATTRIBUTE_NORMAL, FILE_ATTRIBUTE_TEMPORARY};

    let temporary_path = to_windows_api_path(temporary.path())?;
    let destination_path = to_windows_api_path(path)?;
    if unsafe { SetFileAttributesW(temporary_path.as_ptr(), FILE_ATTRIBUTE_NORMAL) } == 0 {
        return Err(io::Error::last_os_error());
    }
    if unsafe {
        MoveFileExW(
            temporary_path.as_ptr(),
            destination_path.as_ptr(),
            MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
        )
    } == 0
    {
        let error = io::Error::last_os_error();
        unsafe {
            SetFileAttributesW(temporary_path.as_ptr(), FILE_ATTRIBUTE_TEMPORARY);
        }
        return Err(error);
    }

    let (_file, mut temporary_path) = temporary.into_parts();
    temporary_path.disable_cleanup(true);
    Ok(())
}

pub(crate) fn private_file_target_path(path: &Path) -> io::Result<PathBuf> {
    match std::fs::symlink_metadata(path) {
        Ok(metadata) if private_file_is_link_or_reparse_point(&metadata) => Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file path is an alias",
        )),
        Ok(_) => Ok(path.to_path_buf()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(path.to_path_buf()),
        Err(error) => Err(error),
    }
}

#[cfg(unix)]
fn private_file_is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

#[cfg(windows)]
fn private_file_is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    use std::os::windows::fs::MetadataExt;
    use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

    metadata.file_type().is_symlink()
        || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
}

#[cfg(not(any(unix, windows)))]
fn private_file_is_link_or_reparse_point(metadata: &std::fs::Metadata) -> bool {
    metadata.file_type().is_symlink()
}

fn private_file_parent(path: &Path) -> &Path {
    path.parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."))
}

#[cfg(unix)]
fn open_private_parent(path: &Path, create: bool) -> io::Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt;

    let parent = private_file_parent(path);
    let directory = match std::fs::symlink_metadata(parent) {
        Ok(_) => open_verified_private_directory(parent)?,
        Err(error) if error.kind() == io::ErrorKind::NotFound && create => {
            create_private_directory_path(parent)?
        }
        Err(error) => return Err(error),
    };
    let metadata = directory.metadata()?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o022 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file parent is not owner controlled",
        ));
    }
    Ok(directory)
}

#[cfg(unix)]
fn open_verified_private_directory(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, OpenOptionsExt};

    validate_private_directory_ancestors(path)?;
    let expected = std::fs::symlink_metadata(path)?;
    if expected.file_type().is_symlink() || !expected.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file parent is invalid",
        ));
    }
    let canonical = path.canonicalize()?;
    let directory = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW)
        .open(canonical)?;
    let opened = directory.metadata()?;
    if (opened.dev(), opened.ino()) != (expected.dev(), expected.ino()) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private file parent changed while opening",
        ));
    }
    Ok(directory)
}

#[cfg(unix)]
fn validate_private_directory_ancestors(path: &Path) -> io::Result<()> {
    use std::os::unix::fs::MetadataExt;

    let absolute = std::path::absolute(path)?;
    let mut current = std::path::PathBuf::new();
    for component in absolute.components() {
        current.push(component.as_os_str());
        if current == absolute {
            break;
        }
        let metadata = std::fs::symlink_metadata(&current)?;
        if metadata.file_type().is_symlink() && metadata.uid() != 0 {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "private file parent traverses an untrusted alias",
            ));
        }
    }
    Ok(())
}

#[cfg(unix)]
fn create_private_directory_path(path: &Path) -> io::Result<std::fs::File> {
    let mut missing = Vec::new();
    let mut ancestor = path;
    let directory = loop {
        match std::fs::symlink_metadata(ancestor) {
            Ok(_) => break open_verified_private_directory(ancestor)?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                missing.push(
                    ancestor
                        .file_name()
                        .ok_or_else(private_file_path_error)?
                        .to_os_string(),
                );
                ancestor = ancestor.parent().ok_or_else(private_file_path_error)?;
            }
            Err(error) => return Err(error),
        }
    };
    missing
        .into_iter()
        .rev()
        .try_fold(directory, |parent, name| {
            create_private_directory_at(&parent, &name)?;
            open_private_directory_at(&parent, &name)
        })
}

#[cfg(unix)]
fn create_private_directory_at(parent: &std::fs::File, name: &std::ffi::OsStr) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let name = private_file_name(name)?;
    if unsafe { libc::mkdirat(parent.as_raw_fd(), name.as_ptr(), 0o700) } != 0 {
        let error = io::Error::last_os_error();
        if error.kind() != io::ErrorKind::AlreadyExists {
            return Err(error);
        }
    }
    Ok(())
}

#[cfg(unix)]
fn open_private_directory_at(
    parent: &std::fs::File,
    name: &std::ffi::OsStr,
) -> io::Result<std::fs::File> {
    private_open_at(
        parent,
        name,
        libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NONBLOCK,
        0,
    )
}

#[cfg(unix)]
fn private_open_at(
    parent: &std::fs::File,
    name: &std::ffi::OsStr,
    flags: libc::c_int,
    mode: libc::mode_t,
) -> io::Result<std::fs::File> {
    use std::os::fd::{AsRawFd, FromRawFd};

    let name = private_file_name(name)?;
    let descriptor = unsafe {
        libc::openat(
            parent.as_raw_fd(),
            name.as_ptr(),
            flags | libc::O_CLOEXEC | libc::O_NOFOLLOW,
            mode as libc::c_uint,
        )
    };
    if descriptor < 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(unsafe { std::fs::File::from_raw_fd(descriptor) })
}

#[cfg(unix)]
fn private_file_name(name: &std::ffi::OsStr) -> io::Result<std::ffi::CString> {
    use std::os::unix::ffi::OsStrExt;

    let mut components = Path::new(name).components();
    if !matches!(components.next(), Some(std::path::Component::Normal(_)))
        || components.next().is_some()
    {
        return Err(private_file_path_error());
    }
    std::ffi::CString::new(name.as_bytes()).map_err(|_| private_file_path_error())
}

#[cfg(unix)]
fn private_file_path_error() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private file path is invalid",
    )
}

pub(crate) fn read_private_credential_file(path: &Path) -> io::Result<String> {
    read_private_text_file(path, MAX_PRIVATE_CREDENTIAL_FILE_BYTES)
}

pub(crate) fn read_private_text_file(path: &Path, max_bytes: usize) -> io::Result<String> {
    let read_path = private_file_target_path(path)?;
    let file = open_private_credential_file(&read_path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.len() > max_bytes as u64 {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "private text file is invalid",
        ));
    }

    let mut bytes = Vec::with_capacity(metadata.len() as usize);
    file.take(max_bytes.saturating_add(1) as u64)
        .read_to_end(&mut bytes)?;
    if bytes.len() > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            "private text file is too large",
        ));
    }
    String::from_utf8(bytes)
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidData, "private text file is not UTF-8"))
}

#[cfg(unix)]
pub(crate) fn list_private_file_names(
    directory_path: &Path,
    max_entries: usize,
) -> io::Result<Vec<std::ffi::OsString>> {
    use std::os::unix::fs::MetadataExt;

    let directory = open_verified_private_directory(directory_path)?;
    let metadata = directory.metadata()?;
    if metadata.uid() != unsafe { libc::geteuid() } || metadata.mode() & 0o077 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private directory ownership or permissions are invalid",
        ));
    }
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::fd::AsRawFd;

        let descriptor_path = PathBuf::from(format!("/proc/self/fd/{}", directory.as_raw_fd()));
        let mut names = Vec::new();
        for entry in std::fs::read_dir(descriptor_path)? {
            if names.len() >= max_entries {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "private directory contains too many entries",
                ));
            }
            names.push(entry?.file_name());
        }
        Ok(names)
    }

    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        use std::ffi::CStr;
        use std::os::fd::IntoRawFd;
        use std::os::unix::ffi::OsStrExt;

        struct DirGuard(*mut libc::DIR);
        impl Drop for DirGuard {
            fn drop(&mut self) {
                unsafe {
                    libc::closedir(self.0);
                }
            }
        }

        let dir_ptr = unsafe { libc::fdopendir(directory.into_raw_fd()) };
        if dir_ptr.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _guard = DirGuard(dir_ptr);

        let mut names = Vec::new();
        loop {
            #[cfg(target_vendor = "apple")]
            unsafe {
                *libc::__error() = 0;
            }
            let entry = unsafe { libc::readdir(dir_ptr) };
            if entry.is_null() {
                #[cfg(target_vendor = "apple")]
                {
                    let errno = unsafe { *libc::__error() };
                    if errno != 0 {
                        return Err(io::Error::from_raw_os_error(errno));
                    }
                }
                break;
            }
            let name_bytes = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()).to_bytes() };
            if name_bytes == b"." || name_bytes == b".." {
                continue;
            }
            if names.len() >= max_entries {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidData,
                    "private directory contains too many entries",
                ));
            }
            names.push(std::ffi::OsStr::from_bytes(name_bytes).to_os_string());
        }
        Ok(names)
    }
}

#[cfg(not(unix))]
pub(crate) fn list_private_file_names(
    _directory_path: &Path,
    _max_entries: usize,
) -> io::Result<Vec<std::ffi::OsString>> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private directory enumeration is unavailable on this platform",
    ))
}

pub(crate) async fn read_private_credential_file_async(path: PathBuf) -> io::Result<String> {
    tokio::task::spawn_blocking(move || read_private_credential_file(&path))
        .await
        .map_err(|_| io::Error::other("private credential reader failed"))?
}

#[cfg(unix)]
pub(crate) fn open_private_lock_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    let path = private_file_target_path(path)?;
    let parent = open_private_parent(&path, true)?;
    let name = path.file_name().ok_or_else(private_file_path_error)?;
    let file = private_open_at(
        &parent,
        name,
        libc::O_RDWR | libc::O_CREAT | libc::O_NONBLOCK,
        0o600,
    )?;
    file.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private lock file is invalid",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
pub(crate) fn open_private_lock_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use winapi::um::winbase::FILE_FLAG_OPEN_REPARSE_POINT;
    use winapi::um::winnt::FILE_ATTRIBUTE_REPARSE_POINT;

    let path = private_file_target_path(path)?;
    let parent = private_file_parent(&path);
    std::fs::create_dir_all(parent)?;
    let file = std::fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private lock file is invalid",
        ));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn open_private_lock_file(_path: &Path) -> io::Result<std::fs::File> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private lock files are unavailable on this platform",
    ))
}

#[cfg(unix)]
fn open_private_credential_file(path: &Path) -> io::Result<std::fs::File> {
    use std::os::unix::fs::MetadataExt;

    let parent = open_private_parent(path, false)?;
    let name = path.file_name().ok_or_else(private_file_path_error)?;
    let file = private_open_at(&parent, name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
    let metadata = file.metadata()?;
    if !metadata.is_file()
        || metadata.uid() != unsafe { libc::geteuid() }
        || metadata.mode() & 0o077 != 0
        || metadata.nlink() != 1
    {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private credential file ownership or permissions are invalid",
        ));
    }
    Ok(file)
}

#[cfg(windows)]
fn open_private_credential_file(path: &Path) -> io::Result<std::fs::File> {
    use std::ffi::c_void;
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    use std::os::windows::io::AsRawHandle;
    use std::ptr;
    use winapi::shared::minwindef::HLOCAL;
    use winapi::shared::winerror::ERROR_SUCCESS;
    use winapi::um::accctrl::SE_FILE_OBJECT;
    use winapi::um::aclapi::GetSecurityInfo;
    use winapi::um::securitybaseapi::{
        CreateWellKnownSid, EqualSid, GetAce, GetSecurityDescriptorControl,
    };
    use winapi::um::winbase::{LocalFree, FILE_FLAG_OPEN_REPARSE_POINT};
    use winapi::um::winnt::{
        WinCreatorOwnerRightsSid, ACCESS_ALLOWED_ACE, ACCESS_ALLOWED_ACE_TYPE,
        DACL_SECURITY_INFORMATION, FILE_ALL_ACCESS, FILE_ATTRIBUTE_REPARSE_POINT,
        OWNER_SECURITY_INFORMATION, PACL, PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE,
        SE_DACL_PROTECTED,
    };

    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() || metadata.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private credential file is not a regular file",
        ));
    }

    let mut owner: PSID = ptr::null_mut();
    let mut dacl: PACL = ptr::null_mut();
    let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
    let status = unsafe {
        GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut dacl,
            ptr::null_mut(),
            &mut descriptor,
        )
    };
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32));
    }

    let permissions_are_private = (|| {
        let mut control = 0;
        let mut revision = 0;
        if unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) } == 0
            || control & SE_DACL_PROTECTED == 0
            || dacl.is_null()
            || unsafe { (*dacl).AceCount } != 1
        {
            return false;
        }

        let mut ace: *mut c_void = ptr::null_mut();
        if unsafe { GetAce(dacl, 0, &mut ace) } == 0 {
            return false;
        }
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        if unsafe { (*allowed).Header.AceType } != ACCESS_ALLOWED_ACE_TYPE
            || unsafe { (*allowed).Mask } & FILE_ALL_ACCESS != FILE_ALL_ACCESS
        {
            return false;
        }

        let mut expected_sid = [0u8; SECURITY_MAX_SID_SIZE];
        let mut expected_sid_size = expected_sid.len() as u32;
        if unsafe {
            CreateWellKnownSid(
                WinCreatorOwnerRightsSid,
                ptr::null_mut(),
                expected_sid.as_mut_ptr().cast(),
                &mut expected_sid_size,
            )
        } == 0
        {
            return false;
        }
        let actual_sid = unsafe { &mut (*allowed).SidStart as *mut u32 as PSID };
        unsafe { EqualSid(actual_sid, expected_sid.as_mut_ptr().cast()) != 0 }
    })();
    unsafe {
        LocalFree(descriptor as HLOCAL);
    }
    if !permissions_are_private {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private credential file permissions are invalid",
        ));
    }
    Ok(file)
}

#[cfg(not(any(unix, windows)))]
fn open_private_credential_file(path: &Path) -> io::Result<std::fs::File> {
    let file = std::fs::OpenOptions::new().read(true).open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "private credential file is not a regular file",
        ));
    }
    Ok(file)
}

#[cfg(unix)]
pub(crate) fn write_private_file(path: &Path, contents: &str) -> io::Result<()> {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;

    let write_path = private_file_target_path(path)?;
    let parent = open_private_parent(&write_path, true)?;
    let destination_name = write_path.file_name().ok_or_else(private_file_path_error)?;
    let temporary_name = format!(".private-{}.tmp", uuid::Uuid::new_v4());
    let mut temporary = private_open_at(
        &parent,
        temporary_name.as_ref(),
        libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NONBLOCK,
        0o600,
    )?;
    let result = (|| {
        temporary.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        temporary.write_all(contents.as_bytes())?;
        temporary.sync_all()?;
        let temporary_name = private_file_name(temporary_name.as_ref())?;
        let destination_name = private_file_name(destination_name)?;
        if unsafe {
            libc::renameat(
                parent.as_raw_fd(),
                temporary_name.as_ptr(),
                parent.as_raw_fd(),
                destination_name.as_ptr(),
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        parent.sync_all()?;
        Ok(())
    })();
    if result.is_err() {
        if let Ok(temporary_name) = private_file_name(temporary_name.as_ref()) {
            unsafe {
                libc::unlinkat(parent.as_raw_fd(), temporary_name.as_ptr(), 0);
            }
        }
    }
    result
}

#[cfg(windows)]
pub(crate) fn write_private_file(path: &Path, contents: &str) -> io::Result<()> {
    let write_path = private_file_target_path(path)?;
    let parent = private_file_parent(&write_path);
    std::fs::create_dir_all(parent)?;

    let mut temporary = create_private_temporary_file(parent)?;
    temporary.write_all(contents.as_bytes())?;
    temporary.as_file().sync_all()?;
    persist_private_temporary_file(temporary, &write_path)?;
    Ok(())
}

#[cfg(not(any(unix, windows)))]
pub(crate) fn write_private_file(_path: &Path, _contents: &str) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private file storage is unavailable on this platform",
    ))
}

#[cfg(unix)]
#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(crate) fn remove_private_file(path: &Path) -> io::Result<()> {
    use std::os::fd::AsRawFd;

    let remove_path = private_file_target_path(path)?;
    let file = open_private_credential_file(&remove_path)?;
    drop(file);
    let parent = open_private_parent(&remove_path, false)?;
    let name = private_file_name(
        remove_path
            .file_name()
            .ok_or_else(private_file_path_error)?,
    )?;
    if unsafe { libc::unlinkat(parent.as_raw_fd(), name.as_ptr(), 0) } != 0 {
        return Err(io::Error::last_os_error());
    }
    parent.sync_all()
}

#[cfg(windows)]
#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(crate) fn remove_private_file(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private file removal is unavailable without handle-relative deletion",
    ))
}

#[cfg(not(any(unix, windows)))]
#[cfg_attr(not(feature = "scheduler"), allow(dead_code))]
pub(crate) fn remove_private_file(_path: &Path) -> io::Result<()> {
    Err(io::Error::new(
        io::ErrorKind::PermissionDenied,
        "private file removal is unavailable on this platform",
    ))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::fs::File;
    use std::os::unix::fs::{MetadataExt, PermissionsExt};

    #[test]
    fn private_directory_listing_rejects_alias_roots() {
        let parent = tempfile::tempdir().unwrap();
        let real = parent.path().join("real");
        std::fs::create_dir(&real).unwrap();
        std::fs::set_permissions(&real, std::fs::Permissions::from_mode(0o700)).unwrap();
        std::fs::write(real.join("outside.html"), "outside").unwrap();
        let alias = parent.path().join("alias");
        std::os::unix::fs::symlink(&real, &alias).unwrap();

        assert!(list_private_file_names(&alias, 16).is_err());
    }

    #[test]
    fn replaces_loose_existing_file_with_private_inode() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        std::fs::write(&path, "old").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
        let old_file = File::open(&path).unwrap();
        let old_inode = old_file.metadata().unwrap().ino();

        write_private_file(&path, "new-secret").unwrap();

        let metadata = std::fs::metadata(&path).unwrap();
        assert_ne!(metadata.ino(), old_inode);
        assert_eq!(metadata.permissions().mode() & 0o777, 0o600);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new-secret");
    }

    #[test]
    fn reads_only_private_bounded_regular_files() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        write_private_file(&path, "new-secret").unwrap();

        assert_eq!(read_private_credential_file(&path).unwrap(), "new-secret");

        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o640)).unwrap();
        assert!(read_private_credential_file(&path).is_err());
    }

    #[test]
    fn private_reader_rejects_hardlinks_oversized_and_non_utf8_files() {
        let directory = tempfile::tempdir().unwrap();
        let target = directory.path().join("target.json");
        write_private_file(&target, "new-secret").unwrap();

        let hardlink = directory.path().join("hardlink.json");
        std::fs::hard_link(&target, &hardlink).unwrap();
        assert!(read_private_credential_file(&hardlink).is_err());

        let oversized = directory.path().join("oversized.json");
        std::fs::write(
            &oversized,
            vec![b'x'; MAX_PRIVATE_CREDENTIAL_FILE_BYTES + 1],
        )
        .unwrap();
        std::fs::set_permissions(&oversized, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_private_credential_file(&oversized).is_err());

        let non_utf8 = directory.path().join("non-utf8.json");
        std::fs::write(&non_utf8, [0xff, 0xfe]).unwrap();
        std::fs::set_permissions(&non_utf8, std::fs::Permissions::from_mode(0o600)).unwrap();
        assert!(read_private_credential_file(&non_utf8).is_err());
    }

    #[test]
    fn writer_rejects_symlink_without_replacing_target() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        let target = directory.path().join("managed-token.json");
        std::fs::write(&target, "old").unwrap();
        std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o644)).unwrap();
        let old_inode = std::fs::metadata(&target).unwrap().ino();
        symlink("managed-token.json", &path).unwrap();

        assert!(write_private_file(&path, "new-secret").is_err());

        assert!(std::fs::symlink_metadata(&path)
            .unwrap()
            .file_type()
            .is_symlink());
        let metadata = std::fs::metadata(&target).unwrap();
        assert_eq!(metadata.ino(), old_inode);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "old");
    }

    #[test]
    fn private_reader_rejects_symlink_to_a_private_target() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        let target = directory.path().join("managed-token.json");
        write_private_file(&target, "new-secret").unwrap();
        symlink("managed-token.json", &path).unwrap();

        assert!(read_private_credential_file(&path).is_err());
    }

    #[test]
    fn parentless_relative_path_uses_current_directory() {
        let path = Path::new("token.json");
        let resolved = private_file_target_path(path).unwrap();

        assert_eq!(private_file_parent(&resolved), Path::new("."));
    }

    #[test]
    fn rejects_chained_symlinks() {
        use std::os::unix::fs::symlink;

        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");
        let intermediate = directory.path().join("managed-token.json");
        let target = directory.path().join("actual-token.json");
        std::fs::write(&target, "old").unwrap();
        symlink("actual-token.json", &intermediate).unwrap();
        symlink("managed-token.json", &path).unwrap();

        let error = write_private_file(&path, "new-secret").unwrap_err();

        assert_eq!(error.kind(), io::ErrorKind::PermissionDenied);
        assert_eq!(std::fs::read_to_string(target).unwrap(), "old");
        assert!(std::fs::symlink_metadata(path)
            .unwrap()
            .file_type()
            .is_symlink());
        assert!(std::fs::symlink_metadata(intermediate)
            .unwrap()
            .file_type()
            .is_symlink());
    }
}

#[cfg(all(test, windows))]
mod windows_tests {
    use super::*;
    use std::ffi::c_void;
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;
    use std::ptr;
    use winapi::shared::minwindef::HLOCAL;
    use winapi::shared::winerror::ERROR_SUCCESS;
    use winapi::um::accctrl::SE_FILE_OBJECT;
    use winapi::um::aclapi::GetSecurityInfo;
    use winapi::um::securitybaseapi::{
        CreateWellKnownSid, EqualSid, GetAce, GetSecurityDescriptorControl,
    };
    use winapi::um::winbase::LocalFree;
    use winapi::um::winnt::{
        WinCreatorOwnerRightsSid, ACCESS_ALLOWED_ACE, ACCESS_ALLOWED_ACE_TYPE,
        DACL_SECURITY_INFORMATION, FILE_ALL_ACCESS, OWNER_SECURITY_INFORMATION, PACL,
        PSECURITY_DESCRIPTOR, PSID, SECURITY_MAX_SID_SIZE, SE_DACL_PROTECTED,
    };

    fn assert_owner_only_protected_dacl(file: &File) {
        let mut owner: PSID = ptr::null_mut();
        let mut dacl: PACL = ptr::null_mut();
        let mut descriptor: PSECURITY_DESCRIPTOR = ptr::null_mut();
        let status = unsafe {
            GetSecurityInfo(
                file.as_raw_handle(),
                SE_FILE_OBJECT,
                OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
                &mut owner,
                ptr::null_mut(),
                &mut dacl,
                ptr::null_mut(),
                &mut descriptor,
            )
        };
        assert_eq!(status, ERROR_SUCCESS);

        let mut control = 0;
        let mut revision = 0;
        assert_ne!(
            unsafe { GetSecurityDescriptorControl(descriptor, &mut control, &mut revision) },
            0
        );
        assert_ne!(control & SE_DACL_PROTECTED, 0);
        assert!(!dacl.is_null());
        assert_eq!(unsafe { (*dacl).AceCount }, 1);

        let mut ace: *mut c_void = ptr::null_mut();
        assert_ne!(unsafe { GetAce(dacl, 0, &mut ace) }, 0);
        let allowed = ace.cast::<ACCESS_ALLOWED_ACE>();
        assert_eq!(
            unsafe { (*allowed).Header.AceType },
            ACCESS_ALLOWED_ACE_TYPE
        );
        assert_eq!(
            unsafe { (*allowed).Mask } & FILE_ALL_ACCESS,
            FILE_ALL_ACCESS
        );

        let mut expected_sid = [0u8; SECURITY_MAX_SID_SIZE];
        let mut expected_sid_size = expected_sid.len() as u32;
        assert_ne!(
            unsafe {
                CreateWellKnownSid(
                    WinCreatorOwnerRightsSid,
                    ptr::null_mut(),
                    expected_sid.as_mut_ptr().cast(),
                    &mut expected_sid_size,
                )
            },
            0
        );
        let actual_sid = unsafe { &mut (*allowed).SidStart as *mut u32 as PSID };
        assert_ne!(
            unsafe { EqualSid(actual_sid, expected_sid.as_mut_ptr().cast()) },
            0
        );
        unsafe {
            LocalFree(descriptor as HLOCAL);
        }
    }

    #[test]
    fn creates_temporary_file_with_owner_only_protected_dacl() {
        let directory = tempfile::tempdir().unwrap();
        let temporary = create_private_temporary_file(directory.path()).unwrap();

        assert_owner_only_protected_dacl(temporary.as_file());
    }

    #[test]
    fn normalizes_long_windows_paths_to_verbatim_form() {
        let path = std::path::PathBuf::from(format!(r"C:\{}", "a".repeat(250)));

        let encoded = to_windows_api_path(&path).unwrap();

        let prefix: Vec<u16> = r"\\?\C:\".encode_utf16().collect();
        assert!(encoded.starts_with(&prefix));
        assert_eq!(encoded.last(), Some(&0));
    }

    #[test]
    fn writes_owner_only_protected_dacl() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("token.json");

        write_private_file(&path, "new-secret").unwrap();

        let file = File::open(&path).unwrap();
        assert_owner_only_protected_dacl(&file);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new-secret");
    }

    #[test]
    fn writes_owner_only_file_beyond_legacy_path_limit() {
        let directory = tempfile::tempdir().unwrap();
        let path = directory
            .path()
            .join("a".repeat(120))
            .join("b".repeat(120))
            .join("token.json");

        write_private_file(&path, "new-secret").unwrap();

        let file = File::open(&path).unwrap();
        assert_owner_only_protected_dacl(&file);
        assert_eq!(std::fs::read_to_string(path).unwrap(), "new-secret");
    }
}
