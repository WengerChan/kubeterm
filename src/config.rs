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
    /// Optional environment tag for the sidebar badge: prod / staging / testing.
    #[serde(default)]
    pub env: Option<String>,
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

/// The bundled monospace CJK font (Noto Sans Mono CJK SC, SIL OFL 1.1). Its
/// half-width Latin and full-width CJK advances are strictly 2:1, so terminal
/// tables stay aligned (design D14).
pub fn bundled_font() -> &'static [u8] {
    include_bytes!("../assets/NotoSansMonoCJKsc-Regular.otf")
}

/// The terminal font: a user override from `config.toml` (`font = path`), else the
/// bundled Noto Mono CJK.
pub fn terminal_font() -> Vec<u8> {
    if let Some(path) = load_config().font {
        if let Ok(bytes) = fs::read(&path) {
            return bytes;
        }
        eprintln!("kubeterm: could not read terminal font {path}");
    }
    bundled_font().to_vec()
}

/// The CJK fallback for egui labels/chrome. It is the bundled font too, so the UI
/// does not depend on fonts installed on the target machine.
pub fn cjk_font() -> Option<Vec<u8>> {
    Some(bundled_font().to_vec())
}

/// The proportional UI font for egui chrome: Noto Sans CJK SC (GB2312 subset) so
/// Chinese labels are sans-serif instead of falling back to the terminal's
/// monospaced CJK font (docs/gemini_generated spec §2.2: UI sans + CJK fallback).
pub fn ui_font() -> &'static [u8] {
    include_bytes!("../assets/NotoSansCJKsc-Regular.otf")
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
    /// Optional path to a terminal font file; the bundled Noto Mono CJK is the
    /// default (design D14).
    #[serde(default)]
    pub font: Option<String>,
    /// Base URL for kubectl downloads (default https://dl.k8s.io); an internal
    /// mirror can be configured (design D10).
    #[serde(default)]
    pub kubectl_mirror: Option<String>,
    /// Terminal colour scheme id (see `schemes.rs`; `one-dark`, `tokyo-night`, ...).
    /// The application chrome is derived from the scheme, motty style.
    #[serde(default)]
    pub theme: Option<String>,
}

pub fn load_config() -> ConfigFile {
    fs::read_to_string(data_dir().join("config.toml"))
        .ok()
        .and_then(|text| toml::from_str(&text).ok())
        .unwrap_or_default()
}

/// The saved tab/pane structure (design D13): enough to rebuild the layout, never
/// process state or scrollback.
#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct SavedLayout {
    #[serde(default)]
    pub windows: Vec<SavedWindow>,
}

#[derive(Debug, Clone, Default, Deserialize, Serialize, PartialEq)]
pub struct SavedWindow {
    #[serde(default)]
    pub tabs: Vec<SavedTab>,
    #[serde(default)]
    pub active: usize,
    /// Inner window size in physical pixels (None = default 1280x800).
    #[serde(default)]
    pub width: Option<u32>,
    #[serde(default)]
    pub height: Option<u32>,
    /// Outer window position in physical screen pixels (None = center/cascade).
    #[serde(default)]
    pub x: Option<i32>,
    #[serde(default)]
    pub y: Option<i32>,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
pub struct SavedTab {
    pub source: SavedSource,
    pub layout: SavedNode,
    /// Leaf index (in layout traversal order) that had focus.
    #[serde(default)]
    pub focused: usize,
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedSource {
    Local,
    Connection {
        slug: String,
    },
    Logs {
        slug: String,
        namespace: String,
        pod: String,
        #[serde(default)]
        container: Option<String>,
    },
}

#[derive(Debug, Clone, Deserialize, Serialize, PartialEq)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedNode {
    Leaf,
    Split {
        orientation: String,
        ratio: f32,
        first: Box<SavedNode>,
        second: Box<SavedNode>,
    },
}

pub fn load_layout() -> SavedLayout {
    let path = data_dir().join("layout.toml");
    let Ok(text) = fs::read_to_string(&path) else {
        return SavedLayout::default();
    };
    match toml::from_str::<SavedLayout>(&text) {
        Ok(layout) => layout,
        Err(error) => {
            eprintln!("kubeterm: {}: {error}", path.display());
            SavedLayout::default()
        }
    }
}

pub fn save_layout(layout: &SavedLayout) -> io::Result<()> {
    let dir = data_dir();
    fs::create_dir_all(&dir)?;
    let path = dir.join("layout.toml");
    let tmp = dir.join("layout.toml.tmp");
    let text = toml::to_string(layout).map_err(io::Error::other)?;
    fs::write(&tmp, text)?;
    fs::rename(&tmp, &path)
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

pub fn normalize_kubectl_version(version: &str) -> String {
    version.trim().trim_start_matches('v').to_string()
}

/// The download URL for a kubectl version: the configured mirror (or dl.k8s.io)
/// plus the official release layout (design D10).
pub fn kubectl_download_url(version: &str, mirror: Option<&str>) -> String {
    let base = mirror
        .map(str::trim)
        .filter(|base| !base.is_empty())
        .unwrap_or("https://dl.k8s.io")
        .trim_end_matches('/');
    let version = normalize_kubectl_version(version);
    format!("{base}/release/v{version}/bin/windows/amd64/kubectl.exe")
}

/// Downloads kubectl into `bin/kubectl/<version>/kubectl.exe` via PowerShell (which
/// exists on every Server 2016 and can enable TLS 1.2; design D10). Non-Windows
/// builds cannot download the Windows binary.
pub fn install_kubectl(version: &str) -> io::Result<PathBuf> {
    let version = normalize_kubectl_version(version);
    if version.is_empty()
        || !version
            .chars()
            .all(|ch| ch.is_ascii_digit() || ch == '.' || ch == '-')
    {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("invalid kubectl version: {version}"),
        ));
    }
    let target = kubectl(&version);
    if target.is_file() {
        return Ok(target);
    }
    #[cfg(windows)]
    {
        use std::process::Command;
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent)?;
        }
        let tmp = target.with_extension("exe.tmp");
        let url = kubectl_download_url(&version, load_config().kubectl_mirror.as_deref());
        let tmp_text = tmp.to_string_lossy().replace('\'', "''");
        let script = format!(
            "$ProgressPreference='SilentlyContinue'; $ErrorActionPreference='Stop'; [Net.ServicePointManager]::SecurityProtocol=[Net.SecurityProtocolType]::Tls12; Invoke-WebRequest -UseBasicParsing -Uri '{url}' -OutFile '{tmp_text}'"
        );
        let status = Command::new("powershell.exe")
            .args([
                "-NoProfile",
                "-NonInteractive",
                "-ExecutionPolicy",
                "Bypass",
                "-Command",
                &script,
            ])
            .status()?;
        if !status.success() {
            let _ = fs::remove_file(&tmp);
            return Err(io::Error::other(format!(
                "kubectl {version} download failed ({status})"
            )));
        }
        fs::rename(&tmp, &target)?;
        Ok(target)
    }
    #[cfg(not(windows))]
    {
        let _ = target;
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "kubectl downloads are implemented on Windows only",
        ))
    }
}

pub fn save_config(config: &ConfigFile) -> io::Result<()> {
    fs::create_dir_all(data_dir())?;
    let text = toml::to_string(config).map_err(io::Error::other)?;
    fs::write(data_dir().join("config.toml"), text)
}

/// The kubectl binary's self-reported version (without leading `v`), cached per
/// path. Falls back to None when the binary is missing or does not answer.
pub fn kubectl_version(path: &Path) -> Option<String> {
    use std::collections::HashMap;
    use std::process::Command;
    use std::sync::{Mutex, OnceLock};
    static CACHE: OnceLock<Mutex<HashMap<PathBuf, Option<String>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Ok(guard) = cache.lock() {
        if let Some(version) = guard.get(path) {
            return version.clone();
        }
    }
    let version = Command::new(path)
        .args(["version", "--client", "-o", "json"])
        .output()
        .ok()
        .filter(|output| output.status.success())
        .and_then(|output| {
            serde_yaml::from_str::<serde_yaml::Value>(&String::from_utf8_lossy(&output.stdout)).ok()
        })
        .and_then(|value| {
            value
                .get("clientVersion")?
                .get("gitVersion")?
                .as_str()
                .map(|version| version.trim_start_matches('v').to_string())
        });
    if let Ok(mut guard) = cache.lock() {
        guard.insert(path.to_path_buf(), version.clone());
    }
    version
}

/// The effective context, namespace and API-server URL for a connection. The
/// kubeconfig is read and parsed once per call; the sidebar draws all three items
/// from this single result.
pub fn kubeconfig_details(
    connection: &Connection,
) -> (Option<String>, Option<String>, Option<String>) {
    let parsed = fs::read_to_string(connection.dir.join("kubeconfig.yaml"))
        .ok()
        .and_then(|text| serde_yaml::from_str::<serde_yaml::Value>(&text).ok());
    let context = connection.file.context.clone().or_else(|| {
        parsed
            .as_ref()?
            .get("current-context")?
            .as_str()
            .map(str::to_string)
    });
    let namespace = connection.file.namespace.clone().or_else(|| {
        let value = parsed.as_ref()?;
        let wanted = context.as_deref()?;
        for entry in value.get("contexts")?.as_sequence()? {
            if entry.get("name").and_then(|name| name.as_str()) == Some(wanted) {
                return entry
                    .get("context")?
                    .get("namespace")?
                    .as_str()
                    .map(str::to_string);
            }
        }
        None
    });
    let server = (|| {
        let value = parsed.as_ref()?;
        let cluster_name = context.as_deref().and_then(|wanted| {
            value
                .get("contexts")?
                .as_sequence()?
                .iter()
                .find(|entry| entry.get("name").and_then(|name| name.as_str()) == Some(wanted))?
                .get("context")?
                .get("cluster")?
                .as_str()
                .map(str::to_string)
        });
        let clusters = value.get("clusters")?.as_sequence()?;
        let cluster = cluster_name
            .as_deref()
            .and_then(|wanted| {
                clusters
                    .iter()
                    .find(|entry| entry.get("name").and_then(|name| name.as_str()) == Some(wanted))
            })
            .or_else(|| clusters.first())?;
        cluster
            .get("cluster")?
            .get("server")?
            .as_str()
            .map(str::to_string)
    })();
    (context, namespace, server)
}

/// The context and namespace a connection actually uses: the connection.toml
/// overrides, then the kubeconfig current-context / its namespace.
pub fn kubeconfig_context_namespace(connection: &Connection) -> (Option<String>, Option<String>) {
    let (context, namespace, _) = kubeconfig_details(connection);
    (context, namespace)
}

/// The API server URL for a connection's effective context, used by the quiet
/// right-hand line in the minimal sidebar/status strip. Falls back to the first
/// cluster entry when the context cannot be resolved; a missing URL is fine.
pub fn kubeconfig_server(connection: &Connection) -> Option<String> {
    kubeconfig_details(connection).2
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
pub fn session_env(kubeconfig: Option<&Path>, kubectl: Option<&Path>) -> Vec<(String, String)> {
    let mut env = Vec::new();
    if let Some(kubeconfig) = kubeconfig {
        env.push((
            "KUBECONFIG".to_string(),
            kubeconfig.to_string_lossy().into_owned(),
        ));
    }
    // `kubectl` has to work by name in the shell, not only through the full path
    // under bin/kubectl/<version>/: the connection's chosen version comes first on
    // PATH, then the user's tools directory.
    let mut prefix: Vec<PathBuf> = Vec::new();
    if let Some(kubectl) = kubectl {
        if kubectl.is_file() {
            if let Some(dir) = kubectl.parent() {
                prefix.push(dir.to_path_buf());
            }
        }
    }
    let tools = tools_dir();
    if tools.is_dir() {
        prefix.push(tools);
    }
    if !prefix.is_empty() {
        let current = std::env::var("PATH").unwrap_or_default();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let joined = prefix
            .iter()
            .map(|dir| dir.to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join(sep);
        env.push(("PATH".to_string(), format!("{joined}{sep}{current}")));
    }
    // BusyBox ash reads $ENV for interactive shells. That profile sets the
    // console codepage to UTF-8 without wrapping the shell in a second process
    // (a `sh -c "chcp ...; exec sh"` wrapper doubled every shell and hid the
    // initial prompt). ENV is harmless on the non-Windows dev host.
    let shell_env = data_dir().join("shell.env");
    let _ = fs::create_dir_all(data_dir());
    let _ = fs::write(&shell_env, "chcp.com 65001 >/dev/null 2>&1\n");
    env.push(("ENV".to_string(), shell_env.to_string_lossy().into_owned()));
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
    color: Option<&str>,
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
        color: color.map(str::to_string),
        context: context.map(str::to_string),
        namespace: namespace.map(str::to_string),
        kubectl: kubectl.map(str::to_string),
        env: None,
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
                env: None,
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
    fn kubectl_download_urls_use_the_mirror_and_normalize_v_prefix() {
        assert_eq!(
            kubectl_download_url("1.34", None),
            "https://dl.k8s.io/release/v1.34/bin/windows/amd64/kubectl.exe"
        );
        assert_eq!(
            kubectl_download_url("v1.34.2", Some("https://mirror.example/")),
            "https://mirror.example/release/v1.34.2/bin/windows/amd64/kubectl.exe"
        );
    }

    #[test]
    fn saved_layout_roundtrips_through_toml() {
        let layout = SavedLayout {
            windows: vec![SavedWindow {
                active: 1,
                width: Some(1280),
                height: Some(800),
                x: Some(120),
                y: Some(80),
                tabs: vec![
                    SavedTab {
                        source: SavedSource::Local,
                        layout: SavedNode::Leaf,
                        focused: 0,
                    },
                    SavedTab {
                        source: SavedSource::Connection {
                            slug: "prod".into(),
                        },
                        layout: SavedNode::Split {
                            orientation: "horizontal".into(),
                            ratio: 0.4,
                            first: Box::new(SavedNode::Leaf),
                            second: Box::new(SavedNode::Split {
                                orientation: "vertical".into(),
                                ratio: 0.6,
                                first: Box::new(SavedNode::Leaf),
                                second: Box::new(SavedNode::Leaf),
                            }),
                        },
                        focused: 2,
                    },
                    SavedTab {
                        source: SavedSource::Logs {
                            slug: "prod".into(),
                            namespace: "default".into(),
                            pod: "web-1".into(),
                            container: Some("sidecar".into()),
                        },
                        layout: SavedNode::Leaf,
                        focused: 0,
                    },
                ],
            }],
        };
        let text = toml::to_string(&layout).unwrap();
        let back: SavedLayout = toml::from_str(&text).unwrap();
        assert_eq!(back, layout);
    }

    #[test]
    fn effective_context_and_namespace_come_from_the_kubeconfig_when_not_configured() {
        let dir = scratch("effective");
        fs::write(
            dir.join("kubeconfig.yaml"),
            "apiVersion: v1\nkind: Config\ncurrent-context: prod\ncontexts:\n- name: prod\n  context:\n    cluster: prod\n    namespace: kube-system\nclusters: []\nusers: []\n",
        )
        .unwrap();
        let connection = Connection {
            slug: "prod".into(),
            file: ConnectionFile {
                name: "prod".into(),
                color: None,
                context: None,
                namespace: None,
                kubectl: None,
                env: None,
            },
            dir: dir.clone(),
        };
        let (context, namespace) = kubeconfig_context_namespace(&connection);
        assert_eq!(context.as_deref(), Some("prod"));
        assert_eq!(namespace.as_deref(), Some("kube-system"));
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_connection_server_follows_the_effective_context_cluster() {
        let dir = scratch("server-url");
        fs::write(
            dir.join("kubeconfig.yaml"),
            "apiVersion: v1\nkind: Config\ncurrent-context: prod\ncontexts:\n- name: prod\n  context:\n    cluster: prod-cluster\nclusters:\n- name: other\n  cluster:\n    server: https://other.example:6443\n- name: prod-cluster\n  cluster:\n    server: https://prod.example:6443\n",
        )
        .unwrap();
        let connection = Connection {
            slug: "prod".into(),
            file: ConnectionFile {
                name: "prod".into(),
                color: None,
                context: None,
                namespace: None,
                kubectl: None,
                env: None,
            },
            dir: dir.clone(),
        };
        assert_eq!(
            kubeconfig_server(&connection).as_deref(),
            Some("https://prod.example:6443")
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
                env: None,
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
        let env = session_env(Some(Path::new("C:/x/kubeconfig.yaml")), None);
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
    fn the_chosen_kubectl_directory_is_prepended_to_path_before_tools() {
        let _env = ENV_LOCK.lock().unwrap();
        let dir = scratch("env-kubectl");
        fs::create_dir_all(dir.join("bin").join("tools")).unwrap();
        let kube_bin = dir.join("bin").join("kubectl").join("1.34.2");
        fs::create_dir_all(&kube_bin).unwrap();
        let kube_exe = kube_bin.join("kubectl.exe");
        fs::write(&kube_exe, b"kubectl").unwrap();
        let saved = std::env::var("KUBETERM_DATA_DIR").ok();
        unsafe { std::env::set_var("KUBETERM_DATA_DIR", &dir) };
        let env = session_env(None, Some(&kube_exe));
        if let Some(saved) = saved {
            unsafe { std::env::set_var("KUBETERM_DATA_DIR", saved) };
        } else {
            unsafe { std::env::remove_var("KUBETERM_DATA_DIR") };
        }
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .expect("PATH entry")
            .1
            .clone();
        let sep = if cfg!(windows) { ";" } else { ":" };
        let tools = dir.join("bin").join("tools");
        assert!(
            path.starts_with(&format!(
                "{}{sep}{}{sep}",
                kube_bin.display(),
                tools.display()
            )),
            "kubectl dir must come before tools: {path}"
        );
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_kubectl_path_that_is_not_a_file_does_not_change_path() {
        let _env = ENV_LOCK.lock().unwrap();
        let dir = scratch("env-none");
        fs::create_dir_all(dir.join("bin").join("tools")).unwrap();
        let saved = std::env::var("KUBETERM_DATA_DIR").ok();
        unsafe { std::env::set_var("KUBETERM_DATA_DIR", &dir) };
        let env = session_env(None, Some(Path::new("kubectl")));
        if let Some(saved) = saved {
            unsafe { std::env::set_var("KUBETERM_DATA_DIR", saved) };
        } else {
            unsafe { std::env::remove_var("KUBETERM_DATA_DIR") };
        }
        let path = env
            .iter()
            .find(|(key, _)| key == "PATH")
            .expect("PATH entry")
            .1
            .clone();
        let tools = dir.join("bin").join("tools");
        assert!(path.starts_with(&format!(
            "{}{}",
            tools.display(),
            if cfg!(windows) { ";" } else { ":" }
        )));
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
            Some("#ff8800"),
        )
        .unwrap();
        let again = import_kubeconfig("生产 A", &source, None, None, None, None).unwrap();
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
        assert_eq!(imported.file.color.as_deref(), Some("#ff8800"));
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
        let result = import_kubeconfig("bad", &source, None, None, None, None);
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
