//! Local CLI file identity and child lifetime. No shell, PATH lookup,
//! provider-specific argument, permission or protocol lives here.
use crate::storage::Result;
use std::{
    fs,
    io::Read,
    path::{Path, PathBuf},
    process::{Child, Command},
    time::SystemTime,
};

pub(crate) fn local_path(path: &Path) -> bool {
    #[cfg(windows)]
    {
        use std::path::{Component, Prefix};
        if !matches!(path.components().next(),Some(Component::Prefix(v)) if matches!(v.kind(),Prefix::Disk(_)|Prefix::VerbatimDisk(_)))
        {
            return false;
        }
    }
    path.is_absolute()&&path.to_str().is_some_and(|p|!p.starts_with("//")&&p.len()<=4096&&
      !p.chars().any(|c|c.is_control()||matches!(c,'\u{ad}'|'\u{61c}'|'\u{200b}'..='\u{200f}'|'\u{2028}'..='\u{202e}'|'\u{2060}'..='\u{206f}'|'\u{feff}')))
}

#[cfg(unix)]
fn executable_mode(mode: u32) -> Result<()> {
    if mode & 0o111 == 0 {
        return Err("指定的本机程序没有执行权限");
    }
    if mode & 0o002 != 0 {
        return Err("指定的本机程序允许其他用户写入，无法确认可信安装");
    }
    Ok(())
}
#[derive(Eq, PartialEq)]
pub(crate) struct Program {
    pub(crate) requested: PathBuf,
    pub(crate) resolved: PathBuf,
    identity: same_file::Handle,
    length: u64,
    modified: SystemTime,
}
impl Program {
    pub(crate) fn open_named(path: PathBuf, name: &str, reason: &'static str) -> Result<Self> {
        if !local_path(&path)
            || !path
                .file_name()
                .is_some_and(|v| v.eq_ignore_ascii_case(std::ffi::OsStr::new(name)))
        {
            return Err(reason);
        }
        let real = fs::canonicalize(&path).map_err(|_| reason)?;
        if !local_path(&real) || !real.is_file() {
            return Err(reason);
        }
        #[cfg(windows)]
        if !real
            .extension()
            .is_some_and(|v| v.eq_ignore_ascii_case(std::ffi::OsStr::new("exe")))
        {
            return Err(reason);
        }
        let mut options = fs::OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK);
        }
        let mut file = options.open(&real).map_err(|_| reason)?;
        let meta = file.metadata().map_err(|_| reason)?;
        if !meta.is_file() {
            return Err(reason);
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            executable_mode(meta.permissions().mode())?;
        }
        // This filter excludes shell shims. It does not certify the publisher.
        let mut header = [0; 4];
        file.read_exact(&mut header).map_err(|_| reason)?;
        if !native_header(header) {
            return Err("指定的本机程序没有可识别的原生文件头");
        }
        Ok(Self {
            requested: path,
            resolved: real,
            identity: same_file::Handle::from_file(file).map_err(|_| reason)?,
            length: meta.len(),
            modified: meta.modified().map_err(|_| reason)?,
        })
    }
    pub(crate) fn base(&self) -> Command {
        let mut command = Command::new(&self.resolved);
        command.env_clear();
        for key in [
            "HOME",
            "USERPROFILE",
            "LOCALAPPDATA",
            "APPDATA",
            "SystemRoot",
            "TEMP",
            "TMP",
            "TMPDIR",
        ] {
            if let Some(v) = std::env::var_os(key) {
                command.env(key, v);
            }
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            command.creation_flags(0x08000000);
        }
        command
    }
}

fn native_header(bytes: [u8; 4]) -> bool {
    if cfg!(windows) {
        bytes.starts_with(b"MZ")
    } else if cfg!(target_os = "macos") {
        matches!(
            u32::from_be_bytes(bytes),
            0xcffaedfe | 0xcafebabe | 0xcafebabf | 0xbebafeca | 0xbfbafeca
        )
    } else {
        bytes == *b"\x7fELF"
    }
}

pub(crate) struct Owner(pub(crate) Child);
impl Drop for Owner {
    fn drop(&mut self) {
        if !matches!(self.0.try_wait(), Ok(Some(_))) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }
}

#[test]
#[cfg(unix)]
fn cli_permissions_are_classified_without_exposing_the_path() {
    assert!(executable_mode(0o755).is_ok() && executable_mode(0o700).is_ok());
    assert!(executable_mode(0o666).is_err() && executable_mode(0o777).is_err());
    assert_ne!(executable_mode(0o777).err(), executable_mode(0o644).err());
}
