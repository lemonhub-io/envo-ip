use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    net::IpAddr,
    path::{Path, PathBuf},
};

use anyhow::{Context, Result, anyhow, ensure};
use clap::Subcommand;
use tempfile::NamedTempFile;

const BEGIN: &str = "# BEGIN ENVO HOSTS";
const END: &str = "# END ENVO HOSTS";
const BOM: &[u8] = b"\xef\xbb\xbf";

#[derive(Subcommand)]
pub enum Command {
    /// Print the entries managed by Envo IP as JSON
    List {
        #[arg(long)]
        hosts_file: Option<PathBuf>,
    },
    /// Apply entries from a verified scan to the managed hosts block
    Apply {
        #[arg(long, value_parser = parse_entry, required = true)]
        entry: Vec<(String, IpAddr)>,
        #[arg(long)]
        hosts_file: Option<PathBuf>,
    },
}

pub fn run(command: Command) -> Result<()> {
    match command {
        Command::List { hosts_file } => {
            let file = HostsFile::new(hosts_file)?;
            let document = Document::parse(&fs::read(&file.path)?)?;
            let mut output = io::stdout().lock();
            serde_json::to_writer(&mut output, &document.entries)?;
            writeln!(output)?;
            Ok(())
        }
        Command::Apply { entry, hosts_file } => {
            let count = entry.len();
            let entries: BTreeMap<_, _> = entry.into_iter().collect();
            ensure!(entries.len() == count, "duplicate mapping hostname");
            HostsFile::new(hosts_file)?.apply_mappings(&entries)
        }
    }
}

fn parse_entry(raw: &str) -> Result<(String, IpAddr), String> {
    let (name, ip) = raw.split_once('=').ok_or("expected HOSTNAME=IP")?;
    let ip = ip.parse().map_err(|_| "expected a valid IP address")?;
    Ok((hostname(name)?, ip))
}

pub fn hostname(raw: &str) -> Result<String, String> {
    let name = raw.strip_suffix('.').unwrap_or(raw);
    if name.len() > 253
        || name.parse::<IpAddr>().is_ok()
        || !name.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label
                    .bytes()
                    .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        })
    {
        return Err("expected a DNS hostname such as example.com".into());
    }
    Ok(name.to_ascii_lowercase())
}

pub struct Mapping {
    file: HostsFile,
    names: Vec<String>,
}

impl Mapping {
    pub fn new(
        path: Option<PathBuf>,
        names: Vec<String>,
        output: Option<&Path>,
    ) -> Result<Option<Self>> {
        if names.is_empty() {
            return Ok(None);
        }
        let file = HostsFile::new(path)?;
        file.check_output(output)?;
        Ok(Some(Self { file, names }))
    }

    pub fn apply(&self, ip: IpAddr) -> Result<()> {
        self.file.apply(&self.names, ip)
    }
}

pub struct HostsFile {
    path: PathBuf,
}

impl HostsFile {
    pub fn new(path: Option<PathBuf>) -> Result<Self> {
        let path = match path {
            Some(path) => path,
            #[cfg(windows)]
            None => PathBuf::from(std::env::var_os("SystemRoot").context("missing SystemRoot")?)
                .join("System32/drivers/etc/hosts"),
            #[cfg(not(windows))]
            None => PathBuf::from("/etc/hosts"),
        };
        let path = fs::canonicalize(&path)
            .with_context(|| format!("locating hosts file {}", path.display()))?;
        ensure!(path.is_file(), "hosts path must be a regular file");
        Ok(Self { path })
    }

    pub fn check_output(&self, output: Option<&Path>) -> Result<()> {
        let resolved = output.and_then(|path| {
            fs::canonicalize(path).ok().or_else(|| {
                let parent = path
                    .parent()
                    .filter(|parent| !parent.as_os_str().is_empty());
                let parent = fs::canonicalize(parent.unwrap_or_else(|| Path::new("."))).ok()?;
                Some(parent.join(path.file_name()?))
            })
        });
        if let Some(path) = resolved {
            ensure!(
                path != self.path && path != self.lock_path()?,
                "report output conflicts with the hosts file or its lock"
            );
        }
        Ok(())
    }

    fn apply(&self, names: &[String], ip: IpAddr) -> Result<()> {
        self.apply_mappings(&names.iter().map(|name| (name.clone(), ip)).collect())
    }

    pub fn apply_mappings(&self, entries: &BTreeMap<String, IpAddr>) -> Result<()> {
        if entries.is_empty() {
            return Ok(());
        }
        self.edit(|document| {
            for (name, &ip) in entries {
                ensure!(
                    !has_mapping(&document.unmanaged, name.as_bytes()),
                    "hostname {name} already has a mapping outside the Envo IP block"
                );
                document.entries.insert(name.clone(), ip);
            }
            Ok(())
        })
    }

    pub fn clear(&self, names: &[String]) -> Result<()> {
        self.edit(|document| {
            if names.is_empty() {
                document.entries.clear();
            }
            for name in names {
                document.entries.remove(name);
            }
            Ok(())
        })
    }

    fn edit(&self, change: impl FnOnce(&mut Document) -> Result<()>) -> Result<()> {
        self.edit_locked(change)
            .with_context(|| format!("updating hosts file {}", self.path.display()))
    }

    fn lock_path(&self) -> Result<PathBuf> {
        let mut lock_name = OsString::from(".");
        lock_name.push(self.path.file_name().context("missing hosts filename")?);
        lock_name.push(".envo.lock");
        Ok(self.path.with_file_name(lock_name))
    }

    fn edit_locked(&self, change: impl FnOnce(&mut Document) -> Result<()>) -> Result<()> {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .create(true)
            .truncate(false)
            .open(self.lock_path()?)?;
        lock.try_lock()
            .map_err(|error| anyhow!("could not lock hosts file: {error}"))?;

        let mut source = File::open(&self.path)?;
        ensure!(
            source.metadata()?.is_file(),
            "hosts path must be a regular file"
        );
        let mut original = Vec::new();
        source.read_to_end(&mut original)?;
        let mut document = Document::parse(&original)?;
        change(&mut document)?;
        let updated = document.render();
        if updated == original {
            return Ok(());
        }

        let directory = self.path.parent().context("missing hosts directory")?;
        let mut replacement = NamedTempFile::new_in(directory)?;
        replacement.write_all(&updated)?;
        #[cfg(unix)]
        preserve_metadata(&source, replacement.as_file())?;
        replacement.as_file().sync_all()?;
        ensure!(
            fs::read(&self.path)? == original,
            "hosts file changed during the update"
        );
        drop(source);
        replace(replacement, &self.path)
    }
}

struct Document {
    bom: bool,
    newline: &'static str,
    unmanaged: Vec<u8>,
    entries: BTreeMap<String, IpAddr>,
}

impl Document {
    fn parse(original: &[u8]) -> Result<Self> {
        ensure!(
            !original.contains(&0),
            "hosts file must use an ASCII-compatible text encoding"
        );
        let body = original.strip_prefix(BOM).unwrap_or(original);
        let newline = match body.iter().position(|&byte| byte == b'\n') {
            Some(index) if index > 0 && body[index - 1] == b'\r' => "\r\n",
            None if cfg!(windows) => "\r\n",
            _ => "\n",
        };
        let mut document = Self {
            bom: original.starts_with(BOM),
            newline,
            unmanaged: Vec::with_capacity(body.len()),
            entries: BTreeMap::new(),
        };
        let mut inside = false;
        let mut found = false;
        for line in body.split_inclusive(|&byte| byte == b'\n') {
            let contents = line.strip_suffix(b"\n").unwrap_or(line);
            let contents = contents.strip_suffix(b"\r").unwrap_or(contents);
            if contents == BEGIN.as_bytes() {
                ensure!(!found, "more than one Envo IP hosts block");
                found = true;
                inside = true;
            } else if contents == END.as_bytes() {
                ensure!(inside, "unexpected end of Envo IP hosts block");
                inside = false;
            } else if inside {
                let mut fields = std::str::from_utf8(contents)?.split_ascii_whitespace();
                let ip = fields
                    .next()
                    .context("missing managed IP")?
                    .parse::<IpAddr>()?;
                let name = fields.next().context("missing managed hostname")?;
                ensure!(fields.next().is_none(), "invalid entry in Envo IP hosts block");
                let name = hostname(name).map_err(|error| anyhow!(error))?;
                ensure!(
                    document.entries.insert(name, ip).is_none(),
                    "duplicate managed hostname"
                );
            } else {
                document.unmanaged.extend_from_slice(line);
            }
        }
        ensure!(!inside, "unterminated Envo IP hosts block");
        Ok(document)
    }

    fn render(self) -> Vec<u8> {
        let mut bytes = Vec::with_capacity(self.unmanaged.len());
        if self.bom {
            bytes.extend_from_slice(BOM);
        }
        if !self.entries.is_empty() {
            let newline = self.newline;
            bytes.extend_from_slice(BEGIN.as_bytes());
            bytes.extend_from_slice(newline.as_bytes());
            for (name, ip) in self.entries {
                bytes.extend_from_slice(format!("{ip}\t{name}{newline}").as_bytes());
            }
            bytes.extend_from_slice(END.as_bytes());
            bytes.extend_from_slice(newline.as_bytes());
        }
        bytes.extend_from_slice(&self.unmanaged);
        bytes
    }
}

fn has_mapping(body: &[u8], name: &[u8]) -> bool {
    body.split(|&byte| byte == b'\n').any(|line| {
        let contents = line.split(|&byte| byte == b'#').next().unwrap_or_default();
        contents
            .split(|byte| byte.is_ascii_whitespace())
            .filter(|field| !field.is_empty())
            .skip(1)
            .any(|alias| {
                alias
                    .strip_suffix(b".")
                    .unwrap_or(alias)
                    .eq_ignore_ascii_case(name)
            })
    })
}

#[cfg(unix)]
fn preserve_metadata(source: &File, target: &File) -> Result<()> {
    use std::os::unix::fs::{MetadataExt, fchown};

    let metadata = source.metadata()?;
    let target_metadata = target.metadata()?;
    if metadata.uid() != target_metadata.uid() || metadata.gid() != target_metadata.gid() {
        fchown(target, Some(metadata.uid()), Some(metadata.gid()))?;
    }
    target.set_permissions(metadata.permissions())?;
    #[cfg(any(target_os = "linux", target_os = "macos"))]
    {
        use xattr::FileExt;

        let names = match source.list_xattr() {
            Ok(names) => names,
            Err(error) if error.kind() == std::io::ErrorKind::Unsupported => return Ok(()),
            Err(error) => return Err(error.into()),
        };
        #[cfg(target_os = "linux")]
        {
            let acl = "system.posix_acl_access";
            if source.get_xattr(acl)?.is_none() && target.get_xattr(acl)?.is_some() {
                target.remove_xattr(acl)?;
            }
        }
        for name in names {
            if let Some(value) = source.get_xattr(&name)?
                && target.get_xattr(&name)?.as_ref() != Some(&value)
            {
                target.set_xattr(&name, &value)?;
            }
        }
    }
    Ok(())
}

#[cfg(not(windows))]
fn replace(replacement: NamedTempFile, path: &Path) -> Result<()> {
    replacement.persist(path)?;
    Ok(())
}

#[cfg(windows)]
fn replace(replacement: NamedTempFile, path: &Path) -> Result<()> {
    use std::{io, os::windows::ffi::OsStrExt, ptr};
    use windows_sys::Win32::Storage::FileSystem::ReplaceFileW;

    let wide = |path: &Path| {
        path.as_os_str()
            .encode_wide()
            .chain([0])
            .collect::<Vec<_>>()
    };
    let replacement = replacement.into_temp_path();
    let backup = tempfile::tempdir_in(path.parent().context("missing hosts directory")?)?;
    let original = backup.path().join("hosts");
    let path_wide = wide(path);
    let replacement_wide = wide(&replacement);
    let original_wide = wide(&original);
    // All paths are NUL-terminated and remain alive through the system call.
    let replaced = unsafe {
        ReplaceFileW(
            path_wide.as_ptr(),
            replacement_wide.as_ptr(),
            original_wide.as_ptr(),
            0,
            ptr::null_mut(),
            ptr::null_mut(),
        )
    };
    if replaced == 0 {
        let error = io::Error::last_os_error();
        if original.exists()
            && !path.exists()
            && let Err(restore) = fs::rename(&original, path)
        {
            let backup = backup.keep();
            return Err(error).context(format!("restoring {} failed: {restore}", backup.display()));
        }
        return Err(error.into());
    }
    Ok(())
}
