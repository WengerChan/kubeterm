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

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Deserialize, Serialize)]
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

/// Where binaries live: `%USERPROFILE%\.kubeterm\bin` when the user has one, else the
/// `bin/` beside the executable. The second keeps the portable zip self-contained:
/// extract it anywhere, run it, no profile setup; the profile still owns clusters/.
pub fn bin_dir() -> PathBuf {
    let in_profile = data_dir().join("bin");
    if in_profile.is_dir() {
        return in_profile;
    }
    exe_dir().join("bin")
}

/// The directory holding the executable (for winpty.dll and the portable bin/).
pub fn exe_dir() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|exe| exe.parent().map(|dir| dir.to_path_buf()))
        .unwrap_or_else(|| PathBuf::from("."))
}

/// File-provided and user-dropped tools; prepended to PATH for every session (D5).
pub fn tools_dir() -> PathBuf {
    bin_dir().join("tools")
}

pub fn busybox() -> PathBuf {
    bin_dir().join("busybox.exe")
}

/// The user's home directory, where a local shell starts.
pub fn home() -> Option<String> {
    std::env::var("USERPROFILE")
        .ok()
        .or_else(|| std::env::var("HOME").ok())
}

/// A system CJK font to fall back to for characters Hack has no glyph for. Windows
/// ships Microsoft YaHei and SimSun; either works. The product will bundle a
/// monospace CJK subset instead (design D14) once the UI is stable.
pub fn cjk_font() -> Option<Vec<u8>> {
    const CANDIDATES: [&str; 3] = [
        r"C:\Windows\Fonts\msyh.ttc",
        r"C:\Windows\Fonts\simsun.ttc",
        r"C:\Windows\Fonts\simhei.ttf",
    ];
    CANDIDATES.iter().find_map(|path| fs::read(path).ok())
}

/// The winpty pair sits beside the executable, like every other DLL the app ships.
pub fn winpty_dll() -> PathBuf {
    exe_dir().join("winpty.dll")
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ConfigFile {
    /// Which kubectl under bin/kubectl a connection uses when it names none.
    #[serde(default)]
    pub default_kubectl: Option<String>,
}

pub fn load_config() -> ConfigFile {
    fs::read_to_string(data_dir().join("config.toml"))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The kubectl to run for a connection: the version it names, else the configured
/// default, else the newest installed one, else plain `kubectl` from PATH.
pub fn kubectl_for(version: Option<&str>) -> PathBuf {
    let pick = |version: &str| {
        let path = kubectl(version);
        path.is_file().then_some(path)
    };
    if let Some(path) = version.and_then(pick) {
        return path;
    }
    if let Some(path) = load_config().default_kubectl.as_deref().and_then(pick) {
        return path;
    }
    if let Some(newest) = kubectl_versions().last().cloned() {
        return kubectl(&newest);
    }
    PathBuf::from("kubectl")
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

/// A directory name for a connection: lowercase, no characters a Windows path or a
/// git checkout would trip over.
pub fn slugify(name: &str) -> String {
    let mut slug = String::new();
    for ch in name.trim().chars() {
        if ch.is_ascii_alphanumeric() {
            slug.push(ch.to_ascii_lowercase());
        } else if ch == '-' || ch == '_' || ch == '.' {
            slug.push(ch);
        } else if !slug.ends_with('-') {
            slug.push('-');
        }
    }
    let slug = slug.trim_matches('-').to_string();
    if slug.is_empty() {
        "cluster".to_string()
    } else {
        slug
    }
}

/// Brings an existing kubeconfig into the config directory as a connection: the file
/// is copied to `clusters/<slug>/kubeconfig.yaml` and `connection.toml` is written
/// beside it. This is the only door by which a kubeconfig enters the app (design D8).
pub fn import_kubeconfig(
    name: &str,
    source: &Path,
    context: Option<&str>,
    namespace: Option<&str>,
    kubectl: Option<&str>,
) -> io::Result<Connection> {
    let text = fs::read_to_string(source)?;
    // Refuse anything that is not a kubeconfig rather than importing a broken one.
    let parsed: serde_yaml::Value = serde_yaml::from_str(&text).map_err(|error| {
        io::Error::new(
            io::ErrorKind::InvalidData,
            format!("{}: {error}", source.display()),
        )
    })?;
    if parsed.get("clusters").is_none() || parsed.get("contexts").is_none() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidData,
            format!(
                "{}: not a kubeconfig (no clusters/contexts)",
                source.display()
            ),
        ));
    }
    ensure_layout();
    let base = slugify(name);
    let mut slug = base.clone();
    let mut attempt = 2;
    while clusters_dir().join(&slug).exists() {
        slug = format!("{base}-{attempt}");
        attempt += 1;
    }
    let dir = clusters_dir().join(&slug);
    fs::create_dir_all(&dir)?;
    fs::write(dir.join("kubeconfig.yaml"), &text)?;
    let file = ConnectionFile {
        name: name.trim().to_string(),
        color: None,
        context: context.map(str::to_string),
        namespace: namespace.map(str::to_string),
        kubectl: kubectl.map(str::to_string),
    };
    let toml_text = toml::to_string(&file).map_err(io::Error::other)?;
    fs::write(dir.join("connection.toml"), toml_text)?;
    Ok(Connection { slug, file, dir })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tests that set KUBETERM_DATA_DIR must not run at the same time as each other.
    static ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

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
        let _env = ENV_LOCK.lock().unwrap();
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

    #[test]
    fn import_copies_the_kubeconfig_and_writes_a_connection() {
        let _env = ENV_LOCK.lock().unwrap();
        let root = scratch("import");
        let source = root.join("incoming.yaml");
        fs::write(
            &source,
            "apiVersion: v1\nkind: Config\nclusters: []\ncontexts: []\nusers: []\n",
        )
        .unwrap();
        // SAFETY: single-threaded around this call; restored below.
        let saved = std::env::var("KUBETERM_DATA_DIR").ok();
        unsafe { std::env::set_var("KUBETERM_DATA_DIR", &root) };
        let imported = import_kubeconfig(
            "生产 A",
            &source,
            Some("prod"),
            Some("kube-system"),
            Some("1.34"),
        )
        .unwrap();
        let again = import_kubeconfig("生产 A", &source, None, None, None).unwrap();
        if let Some(saved) = saved {
            unsafe { std::env::set_var("KUBETERM_DATA_DIR", saved) };
        } else {
            unsafe { std::env::remove_var("KUBETERM_DATA_DIR") };
        }
        assert_eq!(imported.slug, "a");
        assert_eq!(again.slug, "a-2");
        assert!(imported.dir.join("kubeconfig.yaml").is_file());
        assert_eq!(imported.file.name, "生产 A");
        assert_eq!(imported.file.context.as_deref(), Some("prod"));
        assert_eq!(imported.file.kubectl.as_deref(), Some("1.34"));
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn import_refuses_something_that_is_not_a_kubeconfig() {
        let _env = ENV_LOCK.lock().unwrap();
        let root = scratch("reject");
        let source = root.join("not.yaml");
        fs::write(&source, "hello: world\n").unwrap();
        let saved = std::env::var("KUBETERM_DATA_DIR").ok();
        unsafe { std::env::set_var("KUBETERM_DATA_DIR", &root) };
        let result = import_kubeconfig("bad", &source, None, None, None);
        if let Some(saved) = saved {
            unsafe { std::env::set_var("KUBETERM_DATA_DIR", saved) };
        } else {
            unsafe { std::env::remove_var("KUBETERM_DATA_DIR") };
        }
        assert!(result.is_err());
        let _ = fs::remove_dir_all(&root);
    }

    #[test]
    fn slugs_are_safe_directory_names() {
        assert_eq!(slugify("生产 A"), "a");
        assert_eq!(slugify("Prod / Cluster #1"), "prod-cluster-1");
        assert_eq!(slugify("my.cluster_2"), "my.cluster_2");
        assert_eq!(slugify("  "), "cluster");
    }
}
