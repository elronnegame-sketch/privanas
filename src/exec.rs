//! Exécution de commandes et accès aux fichiers système, avec mode simulation.

use std::path::{Path, PathBuf};
use std::process::Stdio;

use anyhow::{bail, Context, Result};
use serde::{de::DeserializeOwned, Serialize};
use tokio::io::AsyncWriteExt;
use tokio::process::Command;

pub fn dry_run() -> bool {
    cfg!(not(target_os = "linux")) || std::env::var_os("PRIVANAS_DRY_RUN").is_some()
}

/// Chemin réel d'un fichier système (préfixé par ./dev-root en simulation).
pub fn path(p: &str) -> PathBuf {
    if dry_run() {
        Path::new("dev-root").join(p.trim_start_matches('/'))
    } else {
        PathBuf::from(p)
    }
}

pub struct Output {
    pub ok: bool,
    pub stdout: String,
    pub stderr: String,
}

pub async fn run(cmd: &str, args: &[&str]) -> Result<Output> {
    run_stdin(cmd, args, None).await
}

pub async fn run_stdin(cmd: &str, args: &[&str], stdin: Option<&str>) -> Result<Output> {
    if dry_run() {
        tracing::info!("[simulation] {cmd} {}", args.join(" "));
        return Ok(Output { ok: true, stdout: String::new(), stderr: String::new() });
    }
    let mut child = Command::new(cmd)
        .args(args)
        .stdin(if stdin.is_some() { Stdio::piped() } else { Stdio::null() })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("impossible de lancer {cmd}"))?;
    if let Some(input) = stdin {
        let mut si = child.stdin.take().expect("stdin piped");
        si.write_all(input.as_bytes()).await?;
        drop(si);
    }
    let out = child.wait_with_output().await?;
    Ok(Output {
        ok: out.status.success(),
        stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
        stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
    })
}

/// Lance une commande et échoue si son code de sortie n'est pas 0.
pub async fn check(cmd: &str, args: &[&str]) -> Result<String> {
    check_stdin(cmd, args, None).await
}

pub async fn check_stdin(cmd: &str, args: &[&str], stdin: Option<&str>) -> Result<String> {
    let o = run_stdin(cmd, args, stdin).await?;
    if !o.ok {
        let msg = if o.stderr.trim().is_empty() { o.stdout.trim() } else { o.stderr.trim() };
        bail!("{cmd} a échoué : {msg}");
    }
    Ok(o.stdout)
}

pub fn read_file(p: &str) -> Result<Option<String>> {
    match std::fs::read_to_string(path(p)) {
        Ok(s) => Ok(Some(s)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e).with_context(|| format!("lecture de {p}")),
    }
}

/// Écriture atomique (fichier temporaire + rename).
pub fn write_file(p: &str, content: &str) -> Result<()> {
    let real = path(p);
    if let Some(dir) = real.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = real.with_extension("privanas-tmp");
    std::fs::write(&tmp, content).with_context(|| format!("écriture de {p}"))?;
    std::fs::rename(&tmp, &real).with_context(|| format!("écriture de {p}"))?;
    Ok(())
}

pub fn read_json<T: DeserializeOwned>(p: &str) -> Result<Option<T>> {
    match read_file(p)? {
        Some(s) => Ok(Some(serde_json::from_str(&s).with_context(|| format!("JSON invalide dans {p}"))?)),
        None => Ok(None),
    }
}

pub fn write_json<T: Serialize>(p: &str, v: &T) -> Result<()> {
    write_file(p, &serde_json::to_string_pretty(v)?)
}

/// Restreint un fichier à root (0600). Sans effet en simulation.
pub fn chmod_private(p: &str) -> Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path(p), std::fs::Permissions::from_mode(0o600))?;
    }
    let _ = p;
    Ok(())
}

pub fn mkdir(p: &str) -> Result<()> {
    std::fs::create_dir_all(path(p)).with_context(|| format!("création de {p}"))
}

/// Remplace le bloc géré par PrivaNAS dans un fichier (fstab, exports…).
pub fn replace_block(original: &str, body: &str) -> String {
    const BEGIN: &str = "# BEGIN privanas (généré automatiquement, ne pas modifier)";
    const END: &str = "# END privanas";
    let mut out = String::new();
    let mut inside = false;
    for line in original.lines() {
        if line.starts_with("# BEGIN privanas") {
            inside = true;
            continue;
        }
        if line.starts_with(END) {
            inside = false;
            continue;
        }
        if !inside {
            out.push_str(line);
            out.push('\n');
        }
    }
    if !body.trim().is_empty() {
        out.push_str(BEGIN);
        out.push('\n');
        out.push_str(body.trim_end());
        out.push('\n');
        out.push_str(END);
        out.push('\n');
    }
    out
}

/// Nom simple : lettres, chiffres, `_` et `-`.
pub fn is_simple_name(s: &str, max: usize) -> bool {
    !s.is_empty() && s.len() <= max && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// Texte libre sur une ligne, sans caractères de contrôle.
pub fn is_single_line(s: &str, max: usize) -> bool {
    s.len() <= max && !s.chars().any(|c| c.is_control())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replace_block_is_idempotent() {
        let base = "UUID=a / ext4 defaults 0 1\n";
        let once = replace_block(base, "x y z\n");
        let twice = replace_block(&once, "x y z\n");
        assert_eq!(once, twice);
        assert!(once.contains("x y z"));
        assert_eq!(replace_block(&once, ""), base);
    }

    #[test]
    fn names() {
        assert!(is_simple_name("Films_4K", 32));
        assert!(!is_simple_name("a b", 32));
        assert!(!is_simple_name("../etc", 32));
        assert!(!is_single_line("a\nb", 64));
    }
}
