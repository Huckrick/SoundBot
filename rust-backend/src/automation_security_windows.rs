// SPDX-License-Identifier: GPL-3.0-or-later

use super::*;
use std::io;
use std::os::windows::{
    ffi::OsStrExt,
    fs::{MetadataExt, OpenOptionsExt},
    io::AsRawHandle,
};
use std::ptr::{self, addr_of};
use windows_sys::Win32::Foundation::{CloseHandle, LocalFree};
use windows_sys::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, GetSecurityInfo,
    SE_FILE_OBJECT,
};
use windows_sys::Win32::Security::Cryptography::{
    BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptGenRandom,
};
use windows_sys::Win32::Security::{
    ACCESS_ALLOWED_ACE, ACL, DACL_SECURITY_INFORMATION, EqualSid, GetAce, GetTokenInformation,
    OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSID, SetFileSecurityW,
    TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows_sys::Win32::Storage::FileSystem::{
    FILE_ATTRIBUTE_REPARSE_POINT, FILE_FLAG_OPEN_REPARSE_POINT,
};
use windows_sys::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};

struct LocalAllocation(*mut std::ffi::c_void);

impl Drop for LocalAllocation {
    fn drop(&mut self) {
        if !self.0.is_null() {
            unsafe { LocalFree(self.0) };
        }
    }
}

fn check(success: i32) -> Result<()> {
    if success == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

fn with_sid<T>(work: impl FnOnce(PSID) -> Result<T>) -> Result<T> {
    let mut token = ptr::null_mut();
    unsafe {
        check(OpenProcessToken(
            GetCurrentProcess(),
            TOKEN_QUERY,
            &mut token,
        ))?;
        let mut size = 0;
        GetTokenInformation(token, TokenUser, ptr::null_mut(), 0, &mut size);
        let mut buffer = vec![0_usize; (size as usize).div_ceil(size_of::<usize>())];
        let result = GetTokenInformation(
            token,
            TokenUser,
            buffer.as_mut_ptr().cast(),
            size,
            &mut size,
        );
        let failure = (result == 0).then(io::Error::last_os_error);
        CloseHandle(token);
        if let Some(failure) = failure {
            return Err(failure.into());
        }
        work((*buffer.as_ptr().cast::<TOKEN_USER>()).User.Sid)
    }
}

fn secure(path: &Path, directory: bool) -> Result<()> {
    with_sid(|sid| unsafe {
        let mut text = ptr::null_mut();
        check(ConvertSidToStringSidW(sid, &mut text))?;
        let _local = LocalAllocation(text.cast());
        let size = (0..)
            .take_while(|position| *text.add(*position) != 0)
            .count();
        let sid = String::from_utf16(std::slice::from_raw_parts(text, size))?;
        let inheritance = if directory { "OICI" } else { "" };
        let sddl: Vec<_> = format!("D:P(A;{inheritance};FA;;;{sid})\0")
            .encode_utf16()
            .collect();
        let mut descriptor = ptr::null_mut();
        check(ConvertStringSecurityDescriptorToSecurityDescriptorW(
            sddl.as_ptr(),
            1,
            &mut descriptor,
            ptr::null_mut(),
        ))?;
        let _descriptor = LocalAllocation(descriptor);
        let name: Vec<_> = path.as_os_str().encode_wide().chain([0]).collect();
        check(SetFileSecurityW(
            name.as_ptr(),
            DACL_SECURITY_INFORMATION | PROTECTED_DACL_SECURITY_INFORMATION,
            descriptor,
        ))
    })
}

pub fn random(bytes: &mut [u8]) -> Result<()> {
    let result = unsafe {
        BCryptGenRandom(
            ptr::null_mut(),
            bytes.as_mut_ptr(),
            bytes.len().try_into()?,
            BCRYPT_USE_SYSTEM_PREFERRED_RNG,
        )
    };
    ensure!(result >= 0, "Windows system RNG failed");
    Ok(())
}

pub fn directory(path: &Path) -> Result<()> {
    fs::create_dir_all(path)?;
    let info = path.symlink_metadata()?;
    ensure!(
        info.is_dir() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Invalid automation directory"
    );
    secure(path, true)
}

pub fn open(path: &Path) -> Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT)
        .open(path)?;
    let info = file.metadata()?;
    ensure!(
        info.is_file() && info.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT == 0,
        "Invalid automation file"
    );
    with_sid(|sid| unsafe {
        let mut owner = ptr::null_mut();
        let mut acl: *mut ACL = ptr::null_mut();
        let mut descriptor = ptr::null_mut();
        let status = GetSecurityInfo(
            file.as_raw_handle(),
            SE_FILE_OBJECT,
            OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION,
            &mut owner,
            ptr::null_mut(),
            &mut acl,
            ptr::null_mut(),
            &mut descriptor,
        );
        let _descriptor = LocalAllocation(descriptor);
        if status != 0 {
            return Err(io::Error::from_raw_os_error(status as i32).into());
        }
        ensure!(
            !owner.is_null() && EqualSid(owner, sid) != 0 && !acl.is_null() && (*acl).AceCount > 0,
            "Invalid automation file permissions"
        );
        for index in 0..u32::from((*acl).AceCount) {
            let mut ace = ptr::null_mut();
            check(GetAce(acl, index, &mut ace))?;
            let ace = ace.cast::<ACCESS_ALLOWED_ACE>();
            ensure!(
                (*ace).Header.AceType == 0
                    && EqualSid(addr_of!((*ace).SidStart).cast_mut().cast(), sid) != 0,
                "Automation file is accessible to another user"
            );
        }
        Ok(())
    })?;
    Ok(file)
}

pub fn create(path: &Path) -> Result<File> {
    let file = OpenOptions::new().write(true).create_new(true).open(path)?;
    secure(path, false)?;
    Ok(file)
}
