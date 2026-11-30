//! Accès aux fichiers sans jamais suivre de lien symbolique.
//!
//! Le démon tourne en root : si un dossier d'un partage ou d'un conteneur contient un lien vers
//! /etc, suivre ce lien permettrait de lire ou d'écrire n'importe où. Ici, chaque composant du
//! chemin est ouvert avec `openat(O_NOFOLLOW)` à partir d'un descripteur, et les opérations finales
//! se font relativement à ce descripteur (`*at`, `O_NOFOLLOW`, `O_EXCL`). Un lien rencontré = refus.
//!
//! Hors Unix (développement Windows en simulation), on retombe sur l'API standard avec une simple
//! vérification `symlink_metadata` de chaque composant.

use std::fs::File;
use std::io;
use std::path::{Path, PathBuf};

/// Dossier ouvert de façon sûre.
pub struct Dir {
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
    #[cfg(not(unix))]
    path: PathBuf,
}

fn bad_name(n: &str) -> bool {
    n.is_empty() || n == "." || n == ".." || n.contains('/') || n.contains('\0')
}

fn invalid(msg: &str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, msg.to_string())
}

#[cfg(unix)]
mod imp {
    use super::*;
    use std::ffi::CString;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    fn cstr(s: &str) -> io::Result<CString> {
        CString::new(s).map_err(|_| invalid("nom invalide"))
    }

    fn check(r: libc::c_int) -> io::Result<libc::c_int> {
        if r < 0 { Err(io::Error::last_os_error()) } else { Ok(r) }
    }

    fn open_at(dirfd: libc::c_int, name: &str, flags: libc::c_int, mode: libc::mode_t) -> io::Result<OwnedFd> {
        let c = cstr(name)?;
        let fd = check(unsafe { libc::openat(dirfd, c.as_ptr(), flags | libc::O_CLOEXEC | libc::O_NOFOLLOW, mode as libc::c_uint) })?;
        Ok(unsafe { OwnedFd::from_raw_fd(fd) })
    }

    impl Dir {
        /// Ouvre `root` puis chaque composant, sans suivre de lien.
        pub fn open(root: &Path, comps: &[&str]) -> io::Result<Dir> {
            let r = cstr(&root.to_string_lossy())?;
            let fd = check(unsafe { libc::open(r.as_ptr(), libc::O_DIRECTORY | libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW) })?;
            let mut dir = Dir { fd: unsafe { OwnedFd::from_raw_fd(fd) } };
            for c in comps {
                if bad_name(c) {
                    return Err(invalid("chemin invalide"));
                }
                dir = Dir { fd: open_at(dir.raw(), c, libc::O_DIRECTORY | libc::O_RDONLY, 0)? };
            }
            Ok(dir)
        }

        fn raw(&self) -> libc::c_int {
            self.fd.as_raw_fd()
        }

        /// Chemin magique /proc/self/fd/N : désigne ce dossier précis, même s'il est renommé.
        pub fn path(&self) -> PathBuf {
            PathBuf::from(format!("/proc/self/fd/{}", self.raw()))
        }

        pub fn child_path(&self, name: &str) -> PathBuf {
            self.path().join(name)
        }

        pub fn open_dir(&self, name: &str) -> io::Result<Dir> {
            if bad_name(name) {
                return Err(invalid("nom invalide"));
            }
            Ok(Dir { fd: open_at(self.raw(), name, libc::O_DIRECTORY | libc::O_RDONLY, 0)? })
        }

        /// Ouvre un fichier ordinaire en lecture (refuse liens, dossiers, périphériques).
        pub fn open_read(&self, name: &str) -> io::Result<File> {
            if bad_name(name) {
                return Err(invalid("nom invalide"));
            }
            let fd = open_at(self.raw(), name, libc::O_RDONLY | libc::O_NONBLOCK, 0)?;
            let f = File::from(fd);
            if !f.metadata()?.is_file() {
                return Err(invalid("ce n'est pas un fichier"));
            }
            Ok(f)
        }

        /// Crée un nouveau fichier (échoue s'il existe, même sous forme de lien).
        pub fn create_new(&self, name: &str, mode: u32) -> io::Result<File> {
            if bad_name(name) {
                return Err(invalid("nom invalide"));
            }
            let fd = open_at(self.raw(), name, libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL, mode as libc::mode_t)?;
            Ok(File::from(fd))
        }

        pub fn mkdir(&self, name: &str, mode: u32) -> io::Result<()> {
            if bad_name(name) {
                return Err(invalid("nom invalide"));
            }
            let c = cstr(name)?;
            check(unsafe { libc::mkdirat(self.raw(), c.as_ptr(), mode as libc::mode_t) }).map(|_| ())
        }

        /// Renomme (le dernier composant n'est jamais suivi par rename).
        pub fn rename(&self, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
            if bad_name(from) || bad_name(to) {
                return Err(invalid("nom invalide"));
            }
            let (a, b) = (cstr(from)?, cstr(to)?);
            check(unsafe { libc::renameat(self.raw(), a.as_ptr(), to_dir.raw(), b.as_ptr()) }).map(|_| ())
        }

        /// Type de l'entrée sans suivre de lien : Some(true) dossier, Some(false) autre, None absente.
        pub fn kind(&self, name: &str) -> io::Result<Option<bool>> {
            if bad_name(name) {
                return Err(invalid("nom invalide"));
            }
            let c = cstr(name)?;
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let r = unsafe { libc::fstatat(self.raw(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
            if r < 0 {
                let e = io::Error::last_os_error();
                return if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) };
            }
            Ok(Some((st.st_mode & libc::S_IFMT) == libc::S_IFDIR))
        }

        pub fn is_symlink(&self, name: &str) -> bool {
            let Ok(c) = cstr(name) else { return false };
            let mut st: libc::stat = unsafe { std::mem::zeroed() };
            let r = unsafe { libc::fstatat(self.raw(), c.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) };
            r == 0 && (st.st_mode & libc::S_IFMT) == libc::S_IFLNK
        }

        /// Supprime un fichier, ou un dossier et son contenu (remove_dir_all ne suit pas les liens).
        pub fn remove(&self, name: &str) -> io::Result<()> {
            match self.kind(name)? {
                None => Err(io::Error::new(io::ErrorKind::NotFound, "introuvable")),
                Some(true) => std::fs::remove_dir_all(self.child_path(name)),
                Some(false) => {
                    let c = cstr(name)?;
                    check(unsafe { libc::unlinkat(self.raw(), c.as_ptr(), 0) }).map(|_| ())
                }
            }
        }

        /// Propriétaire et droits d'une entrée, sans suivre de lien.
        pub fn set_owner_mode(&self, name: &str, uid: Option<u32>, gid: Option<u32>, mode: u32) -> io::Result<()> {
            let dir = self.kind(name)? == Some(true);
            let flags = if dir { libc::O_DIRECTORY | libc::O_RDONLY } else { libc::O_RDONLY | libc::O_NONBLOCK };
            let fd = open_at(self.raw(), name, flags, 0)?;
            let u = uid.map(|u| u as libc::uid_t).unwrap_or(u32::MAX as libc::uid_t);
            let g = gid.map(|g| g as libc::gid_t).unwrap_or(u32::MAX as libc::gid_t);
            check(unsafe { libc::fchown(fd.as_raw_fd(), u, g) })?;
            check(unsafe { libc::fchmod(fd.as_raw_fd(), mode as libc::mode_t) }).map(|_| ())
        }

        /// Écriture atomique d'un fichier dans ce dossier (fichier temporaire exclusif puis renommage).
        pub fn write_atomic(&self, name: &str, content: &[u8], mode: u32) -> io::Result<()> {
            use std::io::Write;
            let tmp = format!(".{name}.privanas-{}", std::process::id());
            let _ = self.remove(&tmp);
            let mut f = self.create_new(&tmp, mode)?;
            f.write_all(content)?;
            f.sync_all()?;
            drop(f);
            self.rename(&tmp, self, name)
        }
    }
}

#[cfg(not(unix))]
mod imp {
    use super::*;

    fn no_link(p: &Path) -> io::Result<()> {
        if std::fs::symlink_metadata(p).map(|m| m.file_type().is_symlink()).unwrap_or(false) {
            return Err(invalid("lien symbolique refusé"));
        }
        Ok(())
    }

    impl Dir {
        pub fn open(root: &Path, comps: &[&str]) -> io::Result<Dir> {
            let mut p = root.to_path_buf();
            no_link(&p)?;
            for c in comps {
                if bad_name(c) {
                    return Err(invalid("chemin invalide"));
                }
                p.push(c);
                no_link(&p)?;
            }
            if !p.is_dir() {
                return Err(io::Error::new(io::ErrorKind::NotFound, "dossier introuvable"));
            }
            Ok(Dir { path: p })
        }
        pub fn path(&self) -> PathBuf {
            self.path.clone()
        }
        pub fn child_path(&self, name: &str) -> PathBuf {
            self.path.join(name)
        }
        pub fn open_dir(&self, name: &str) -> io::Result<Dir> {
            Dir::open(&self.path, &[name])
        }
        pub fn open_read(&self, name: &str) -> io::Result<File> {
            let p = self.child_path(name);
            no_link(&p)?;
            File::open(p)
        }
        pub fn create_new(&self, name: &str, _mode: u32) -> io::Result<File> {
            std::fs::OpenOptions::new().write(true).create_new(true).open(self.child_path(name))
        }
        pub fn mkdir(&self, name: &str, _mode: u32) -> io::Result<()> {
            std::fs::create_dir(self.child_path(name))
        }
        pub fn rename(&self, from: &str, to_dir: &Dir, to: &str) -> io::Result<()> {
            std::fs::rename(self.child_path(from), to_dir.child_path(to))
        }
        pub fn kind(&self, name: &str) -> io::Result<Option<bool>> {
            match std::fs::symlink_metadata(self.child_path(name)) {
                Ok(m) => Ok(Some(m.is_dir())),
                Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
                Err(e) => Err(e),
            }
        }
        pub fn is_symlink(&self, name: &str) -> bool {
            std::fs::symlink_metadata(self.child_path(name)).map(|m| m.file_type().is_symlink()).unwrap_or(false)
        }
        pub fn remove(&self, name: &str) -> io::Result<()> {
            match self.kind(name)? {
                None => Err(io::Error::new(io::ErrorKind::NotFound, "introuvable")),
                Some(true) => std::fs::remove_dir_all(self.child_path(name)),
                Some(false) => std::fs::remove_file(self.child_path(name)),
            }
        }
        pub fn set_owner_mode(&self, _name: &str, _uid: Option<u32>, _gid: Option<u32>, _mode: u32) -> io::Result<()> {
            Ok(())
        }
        pub fn write_atomic(&self, name: &str, content: &[u8], _mode: u32) -> io::Result<()> {
            let tmp = self.child_path(&format!(".{name}.privanas-tmp"));
            std::fs::write(&tmp, content)?;
            std::fs::rename(tmp, self.child_path(name))
        }
    }
}

/// Écrit `rel` (ex. « etc/hostname ») sous `root` sans suivre de lien ; crée les dossiers manquants.
pub fn write_beneath(root: &Path, rel: &str, content: &[u8], mode: u32) -> io::Result<()> {
    let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    let (name, dirs) = parts.split_last().ok_or_else(|| invalid("chemin vide"))?;
    let mut d = Dir::open(root, &[])?;
    for c in dirs {
        if d.kind(c)?.is_none() {
            d.mkdir(c, 0o755)?;
        }
        d = d.open_dir(c)?;
    }
    d.write_atomic(name, content, mode)
}

/// Lit `rel` sous `root` sans suivre de lien. `Ok(None)` si absent.
pub fn read_beneath(root: &Path, rel: &str) -> io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    let (name, dirs) = parts.split_last().ok_or_else(|| invalid("chemin vide"))?;
    let d = match Dir::open(root, dirs) {
        Ok(d) => d,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    match d.kind(name)? {
        None => Ok(None),
        Some(true) => Err(invalid("c'est un dossier")),
        Some(false) => {
            // Fichiers de configuration uniquement : plafond de 1 Mio, pour qu'un fichier géant
            // (ou creux) déposé par le root d'un conteneur n'épuise pas la mémoire du démon.
            const MAX: u64 = 1 << 20;
            let mut buf = Vec::new();
            d.open_read(name)?.take(MAX + 1).read_to_end(&mut buf)?;
            if buf.len() as u64 > MAX {
                return Err(invalid("fichier trop volumineux"));
            }
            Ok(Some(buf))
        }
    }
}

/// Le dossier `rel` existe-t-il sous `root` (sans lien sur le chemin) ?
pub fn dir_exists_beneath(root: &Path, rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    Dir::open(root, &parts).is_ok()
}

/// L'entrée `rel` sous `root` est-elle un lien symbolique (ou sous un lien) ?
pub fn is_link_beneath(root: &Path, rel: &str) -> bool {
    let parts: Vec<&str> = rel.split('/').filter(|s| !s.is_empty()).collect();
    let Some((name, dirs)) = parts.split_last() else { return false };
    match Dir::open(root, dirs) {
        Ok(d) => d.is_symlink(name),
        Err(_) => true,
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn refuses_symlinks() {
        let base = std::env::temp_dir().join(format!("safefs-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("share/real")).unwrap();
        std::fs::create_dir_all(base.join("outside")).unwrap();
        std::os::unix::fs::symlink(base.join("outside"), base.join("share/evil")).unwrap();
        std::os::unix::fs::symlink(base.join("outside/x"), base.join("share/real/.f.part")).unwrap();
        let root = base.join("share");
        assert!(Dir::open(&root, &["evil"]).is_err());
        let d = Dir::open(&root, &["real"]).unwrap();
        assert!(d.create_new(".f.part", 0o600).is_err()); // le lien n'est ni suivi ni écrasé
        assert!(!base.join("outside/x").exists());
        assert!(write_beneath(&root, "evil/pwn", b"x", 0o600).is_err());
        write_beneath(&root, "real/ok/file", b"ok", 0o600).unwrap();
        assert_eq!(read_beneath(&root, "real/ok/file").unwrap().unwrap(), b"ok");
        assert!(read_beneath(&root, "evil/x").is_err());
        let _ = std::fs::remove_dir_all(&base);
    }
}
