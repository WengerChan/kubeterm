//! The configuration directory: `.kubeterm/`.
//!
//! Everything the app knows about clusters lives under one directory, laid out so it
//! can be committed to a private git repository (design D8, D9):
//!
//!   config.toml                    defaults (kubectl version, ...)
//!   clusters/<slug>/connection.toml  name, colour, context, namespace, kubectl
//!   clusters/<slug>/kubeconfig.yaml  the cluster's own kubeconfig
//!   bin/kubectl/<version>/kubectl.exe
//!   bin/tools/                     PATH prefix (file-provided or drop-in)
//!   bin/busybox.exe
//!
//! A session is pinned to one context by a derived kubeconfig written *next to* the
//! original (design D19): kubeconfig files often refer to certificates by relative
//! path, so a copy in %TEMP% would lose them. The original file is never written.

use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use serde::Deserialize;

#[derive(Debug, Clone, Deserialize)]
pub struct ConnectionFile {
    pub name: String,
    #[serde(default)]
    pub color: Option<String>,
    /// Which context in the kubeconfig this connection is.
    #[serde(default)]
    pub context: Option<String>,
    /// Default namespace for the session.
    #[serde(default)]
    pub namespace: Option<String>,
    /// Which kubectl version under bin/kubectl; None means the default.
    #[serde(default)]
    pub kubectl: Option<String>,
}

#[derive(Debug, Clone)]
pub struct Connection {
    pub slug: String,
    pub file: ConnectionFile,
    pub dir: PathBuf,
}

/// `KUBETERM_DATA_DIR` wins (tests and portable profiles); then `%USERPROFILE%`,
/// then `$HOME`.
pub fn data_dir() -> PathBuf {
    if let Ok(dir) = std::env::var("KUBETERM_DATA_DIR") {
        if !dir.is_empty() {
            return PathBuf::from(dir);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_else(|_| ".".to_string());
    PathBuf::from(home).join(".kubeterm")
}

pub fn clusters_dir() -> PathBuf {
    data_dir().join("clusters")
}

pub fn bin_dir() -> PathBuf {
    data_dir().join("bin")
}

/// File-provided and user-dropped tools; prepended to PATH for every session (D5).
pub fn tools_dir() -> PathBuf {
    bin_dir().join("tools")
}

pub fn busybox() -> PathBuf {
    bin_dir().join("busybox.exe")
}

/// The winpty pair sits beside the executable, like every other DLL the app ships.
pub fn winpty_dll() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.join("winpty.dll")))
        .unwrap_or_else(|| PathBuf::from("winpty.dll"))
}

pub fn kubectl(version: &str) -> PathBuf {
    bin_dir().join("kubectl").join(version).join("kubectl.exe")
}

/// Versions installed under bin/kubectl (one directory each).
pub fn kubectl_versions() -> Vec<String> {
    let mut versions: Vec<String> = fs::read_dir(bin_dir().join("kubectl"))
        .map(|entries| {
            entries
                .flatten()
                .filter(|entry| entry.path().join("kubectl.exe").is_file())
                .map(|entry| entry.file_name().to_string_lossy().into_owned())
                .collect()
        })
        .unwrap_or_default();
    versions.sort();
    versions
}

pub fn load_connections() -> Vec<Connection> {
    let mut connections = Vec::new();
    let Ok(entries) = fs::read_dir(clusters_dir()) else {
        return connections;
    };
    for entry in entries.flatten() {
        let dir = entry.path();
        let file = dir.join("connection.toml");
        let Ok(text) = fs::read_to_string(&file) else {
            continue;
        };
        match toml::from_str::<ConnectionFile>(&text) {
            Ok(parsed) => connections.push(Connection {
                slug: entry.file_name().to_string_lossy().into_owned(),
                file: parsed,
                dir,
            }),
            Err(error) => eprintln!("kubeterm: {}: {error}", file.display()),
        }
    }
    connections.sort_by(|a, b| a.file.name.cmp(&b.file.name));
    connections
}

/// Builds the per-session kubeconfig: the cluster's file with `current-context` and
/// the default namespace applied, written next to the original so relative
/// certificate paths keep resolving.
pub fn derive_kubeconfig(connection: &Connection) -> io::Result<PathBuf> {
    let source = connection.dir.join("kubeconfig.yaml");
    let text = fs::read_to_string(&source)?;
    let mut value: serde_yaml::Value = serde_yaml::from_str(&text).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {error}", source.display()),
        )
    })?;

    if let Some(context) = connection.file.context.as_deref() {
        if let Some(map) = value.as_mapping_mut() {
            map.insert(
                serde_yaml::Value::String("current-context".into()),
                serde_yaml::Value::String(context.to_string()),
            );
        }
    }
    if let Some(namespace) = connection.file.namespace.as_deref() {
        let wanted = connection.file.context.clone();
        if let Some(contexts) = value
            .as_mapping_mut()
            .and_then(|map| map.get_mut(serde_yaml::Value::String("contexts".into())))
            .and_then(|contexts| contexts.as_sequence_mut())
        {
            for entry in contexts {
                let matches = match (&wanted, entry.get("name")) {
                    (Some(wanted), Some(serde_yaml::Value::String(name))) => name == wanted,
                    (None, _) => true,
                    _ => false,
                };
                if !matches {
                    continue;
                }
                if let Some(context) = entry.get_mut("context").and_then(|c| c.as_mapping_mut()) {
                    context.insert(
                        serde_yaml::Value::String("namespace".into()),
                        serde_yaml::Value::String(namespace.to_string()),
                    );
                }
            }
        }
    }

    let derived = connection
        .dir
        .join(format!(".session-{}.yaml", std::process::id()));
    let yaml = serde_yaml::to_string(&value).map_err(io::Error::other)?;
    fs::write(&derived, yaml)?;
    Ok(derived)
}

/// What a cluster session layers over the parent environment: its kubeconfig and
/// the tools directory in front of PATH. The parent's environment is kept (the winpty
/// block starts from it, spike P2).
pub fn session_env(kubeconfig: Option<&Path>) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(kubeconfig) = kubeconfig {
        env.push((
            "KUBECONFIG".to_string(),
            kubeconfig.to_string_lossy().into_owned(),
        ));
    }
    let tools = tools_dir();
    if tools.is_dir() {
        let current = std::env::var("PATH").unwrap_or_default();
        let sep = if cfg!(windows) { ";" } else { ":" };
        env.push((
            "PATH".to_string(),
            format!("{}{sep}{current}", tools.to_string_lossy()),
        ));
    }
    env
}

/// Creates the directory tree the app expects on first run. Existing files are
/// left alone.
pub fn ensure_layout() {
    for dir in [
        clusters_dir(),
        bin_dir().join("tools"),
        bin_dir().join("kubectl"),
    ] {
        let _ = fs::create_dir_all(dir);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("kubeterm-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn derived_kubeconfig_pins_context_and_namespace_and_sits_next_to_the_original() {
        let dir = scratch("derive");
        let original = r#"apiVersion: v1
kind: Config
current-context: other
contexts:
- name: prod
  context:
    cluster: prod
    namespace: old
- name: other
  context:
    cluster: other
clusters:
- name: prod
  cluster:
    certificate-authority: ./ca.crt
users: []
"#;
        fs::write(dir.join("kubeconfig.yaml"), original).unwrap();
        let connection = Connection {
            slug: "prod".into(),
            file: ConnectionFile {
                name: "prod".into(),
                color: None,
                context: Some("prod".into()),
                namespace: Some("kube-system".into()),
                kubectl: None,
            },
            dir: dir.clone(),
        };
        let derived = derive_kubeconfig(&connection).unwrap();

        // Next to the original: a relative certificate path must still resolve.
        assert_eq!(derived.parent().unwrap(), dir.as_path());
        let text = fs::read_to_string(&derived).unwrap();
        let parsed: serde_yaml::Value = serde_yaml::from_str(&text).unwrap();
        assert_eq!(parsed["current-context"].as_str(), Some("prod"));
        let contexts = parsed["contexts"].as_sequence().unwrap();
        assert_eq!(
            contexts[0]["context"]["namespace"].as_str(),
            Some("kube-system")
        );
        assert_eq!(contexts[1]["context"]["namespace"].as_str(), None);
        assert_eq!(
            parsed["clusters"][0]["cluster"]["certificate-authority"].as_str(),
            Some("./ca.crt")
        );

        // The configured file is never rewritten.
        assert_eq!(
            fs::read_to_string(dir.join("kubeconfig.yaml")).unwrap(),
            original
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_connection_without_context_leaves_the_kubeconfig_alone() {
        let dir = scratch("keep");
        let original = "apiVersion: v1\nkind: Config\ncurrent-context: keep\ncontexts: []\n";
        fs::write(dir.join("kubeconfig.yaml"), original).unwrap();
        let connection = Connection {
            slug: "keep".into(),
            file: ConnectionFile {
                name: "keep".into(),
                color: None,
                context: None,
                namespace: None,
                kubectl: None,
            },
            dir: dir.clone(),
        };
        let derived = derive_kubeconfig(&connection).unwrap();
        let parsed: serde_yaml::Value =
            serde_yaml::from_str(&fs::read_to_string(&derived).unwrap()).unwrap();
        assert_eq!(parsed["current-context"].as_str(), Some("keep"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn session_env_keeps_the_parent_path_and_prepends_tools() {
        // KUBETERM_DATA_DIR points at a scratch tree with a tools directory in it.
        let dir = scratch("env");
        fs::create_dir_all(dir.join("bin").join("tools")).unwrap();
        // SAFETY: the test is single-threaded around this call and restores the value.
        let saved = std::env::var("KUBETERM_DATA_DIR").ok();
        unsafe { std::env::set_var("KUBETERM_DATA_DIR", &dir) };
        let env = session_env(Some(Path::new("C:/x/kubeconfig.yaml")));
        if let Some(saved) = saved {
            unsafe { std::env::set_var("KUBETERM_DATA_DIR", saved) };
        } else {
            unsafe { std::env::remove_var("KUBETERM_DATA_DIR") };
        }
        assert!(env.iter().any(|(key, _)| key == "KUBECONFIG"));
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .expect("PATH entry");
        assert!(path
            .1
            .starts_with(&format!("{}", dir.join("bin").join("tools").display())));
        let _ = fs::remove_dir_all(&dir);
    }
}
