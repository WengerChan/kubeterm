//! Log panes (design D12): follow one pod, remember its workload's selector, and
//! keep following the selector when the pod is recreated by a rollout.
//!
//! The selector is what makes the pane survive a rolling update: a pod name dies
//! with the pod, the selector does not. A `kubectl logs -f` on a pod ends when the
//! pod ends; the follower then looks up the selector's current pod and starts again.
//!
//! The pure parts (turning kubectl JSON into a selector, building the argument list)
//! are tested on any OS; the process itself only runs on the target.

use std::io;
use std::path::Path;
use std::process::Command;

/// One pod as shown in the log pane picker.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PodSummary {
    pub name: String,
    pub phase: String,
    pub containers: Vec<String>,
}

/// Lists the pods in a namespace (sorted by name). The picker uses this instead of
/// asking the user to type a pod name blind.
pub fn list_pods(
    kubectl: &Path,
    env: &[(String, String)],
    namespace: &str,
) -> io::Result<Vec<PodSummary>> {
    let json = run_json(
        kubectl,
        env,
        &["get", "pods", "-n", namespace, "-o", "json"],
    )?;
    Ok(pods_from_json(&json))
}

/// The pure part of `list_pods`: turns `kubectl get pods -o json` into summaries.
pub fn pods_from_json(json: &str) -> Vec<PodSummary> {
    let Ok(value) = serde_yaml::from_str::<serde_yaml::Value>(json) else {
        return Vec::new();
    };
    let Some(items) = value.get("items").and_then(|items| items.as_sequence()) else {
        return Vec::new();
    };
    let mut pods: Vec<PodSummary> = items
        .iter()
        .filter_map(|item| {
            let name = item.get("metadata")?.get("name")?.as_str()?.to_string();
            let phase = item
                .get("status")
                .and_then(|status| status.get("phase"))
                .and_then(|phase| phase.as_str())
                .unwrap_or("")
                .to_string();
            let containers = item
                .get("spec")
                .and_then(|spec| spec.get("containers"))
                .and_then(|containers| containers.as_sequence())
                .map(|containers| {
                    containers
                        .iter()
                        .filter_map(|container| {
                            container
                                .get("name")
                                .and_then(|name| name.as_str())
                                .map(str::to_string)
                        })
                        .collect()
                })
                .unwrap_or_default();
            Some(PodSummary {
                name,
                phase,
                containers,
            })
        })
        .collect();
    pods.sort_by(|a, b| a.name.cmp(&b.name));
    pods
}

/// The label selector of the workload a pod belongs to, if it has one.
///
/// `kubectl get pod P -o json` names its owner (a ReplicaSet, StatefulSet, DaemonSet,
/// or Job); the owner's own JSON carries the selector. A bare pod has no owner and
/// therefore no selector: it is never recreated, so following its name is enough.
pub fn resolve_selector(
    kubectl: &Path,
    env: &[(String, String)],
    namespace: &str,
    pod: &str,
) -> io::Result<Option<String>> {
    let pod_json = run_json(
        kubectl,
        env,
        &["get", "pod", pod, "-n", namespace, "-o", "json"],
    )?;
    let Some((kind, name)) = owner_of(&pod_json) else {
        return Ok(None);
    };
    let lower = kind.to_ascii_lowercase();
    // The owner's name is what we need: a ReplicaSet's selector is the deployment's
    // selector, and StatefulSet/DaemonSet/Job carry one directly.
    let owner_json = run_json(
        kubectl,
        env,
        &["get", &lower, &name, "-n", namespace, "-o", "json"],
    )?;
    Ok(selector_of(&owner_json))
}

/// The first owner reference of a pod: (kind, name).
pub fn owner_of(pod_json: &str) -> Option<(String, String)> {
    let value: serde_yaml::Value = serde_yaml::from_str(pod_json).ok()?;
    let owner = value
        .get("metadata")?
        .get("ownerReferences")?
        .as_sequence()?
        .first()?;
    let kind = owner.get("kind")?.as_str()?.to_string();
    let name = owner.get("name")?.as_str()?.to_string();
    Some((kind, name))
}

/// The label selector of a workload object (spec.selector), as "k=v,k2=v2".
pub fn selector_of(workload_json: &str) -> Option<String> {
    let value: serde_yaml::Value = serde_yaml::from_str(workload_json).ok()?;
    let selector = value.get("spec")?.get("selector")?;
    // A Deployment uses matchLabels/matchExpressions; StatefulSet, DaemonSet and Job
    // use matchLabels. Labels are the part kubectl logs -l can express.
    let labels = selector
        .get("matchLabels")
        .or(Some(selector))?
        .as_mapping()?;
    let parts: Vec<String> = labels
        .iter()
        .filter_map(|(key, value)| Some(format!("{}={}", key.as_str()?, value.as_str()?)))
        .collect();
    if parts.is_empty() {
        None
    } else {
        Some(parts.join(","))
    }
}

fn run_json(kubectl: &Path, env: &[(String, String)], args: &[&str]) -> io::Result<String> {
    let mut command = Command::new(kubectl);
    command.args(args);
    for (key, value) in env {
        command.env(key, value);
    }
    let output = command.output()?;
    if !output.status.success() {
        return Err(io::Error::other(format!(
            "kubectl {}: {}",
            args.join(" "),
            String::from_utf8_lossy(&output.stderr).trim()
        )));
    }
    Ok(String::from_utf8_lossy(&output.stdout).into_owned())
}

/// The shell loop that follows a selector: `kubectl logs -f` ends when the pod does,
/// so the loop waits a second, asks again, and prints a marker when the pod changes.
///
/// A pod with no selector is followed by name; the loop still retries, because a
/// pod can be rescheduled.
pub fn follow_script(
    kubectl: &str,
    namespace: &str,
    selector: Option<&str>,
    pod: &str,
    container: Option<&str>,
) -> String {
    let quote = |value: &str| value.replace('\'', "");
    let mut script = format!("NS={}; K=\"{}\"; ", quote(namespace), quote(kubectl));
    let container_arg = container
        .map(str::trim)
        .filter(|container| !container.is_empty())
        .map(|container| format!(" -c '{}'", quote(container)))
        .unwrap_or_default();
    if let Some(selector) = selector {
        script.push_str(&format!(
            "SEL='{}'; LAST=''; while true; do P=$(\"$K\" get pod -n \"$NS\" -l \"$SEL\" \
             -o jsonpath='{{.items[0].metadata.name}}' 2>/dev/null); \
             if [ -n \"$P\" ] && [ \"$P\" != \"$LAST\" ]; then LAST=\"$P\"; \
             echo \"--- 跟随 $P ($SEL) ---\"; fi; \
             if [ -n \"$P\" ]; then \"$K\" logs -f --timestamps --tail=200 -n \"$NS\"{} \"$P\"; fi; sleep 1; done",
            quote(selector),
            container_arg
        ));
    } else {
        script.push_str(&format!(
            "while true; do \"$K\" logs -f --timestamps --tail=200 -n \"$NS\"{} '{}'; sleep 1; done",
            container_arg, quote(pod)
        ));
    }
    script
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pod_list_json_becomes_sorted_summaries_with_containers() {
        let json = r#"{"items":[
            {"metadata":{"name":"web-b"},"status":{"phase":"Running"},"spec":{"containers":[{"name":"app"},{"name":"sidecar"}]}},
            {"metadata":{"name":"web-a"},"status":{"phase":"Pending"}},
            {"metadata":{}}
        ]}"#;
        assert_eq!(
            pods_from_json(json),
            vec![
                PodSummary {
                    name: "web-a".into(),
                    phase: "Pending".into(),
                    containers: Vec::new(),
                },
                PodSummary {
                    name: "web-b".into(),
                    phase: "Running".into(),
                    containers: vec!["app".into(), "sidecar".into()],
                },
            ]
        );
    }

    #[test]
    fn an_empty_or_invalid_pod_list_is_empty() {
        assert!(pods_from_json(r#"{"items":[]}"#).is_empty());
        assert!(pods_from_json("not json").is_empty());
    }

    #[test]
    fn a_pod_owned_by_a_replicaset_names_it() {
        let pod = r#"{"metadata":{"name":"web-1","ownerReferences":[{"kind":"ReplicaSet","name":"web-7d9c"}]}}"#;
        assert_eq!(
            owner_of(pod),
            Some(("ReplicaSet".into(), "web-7d9c".into()))
        );
    }

    #[test]
    fn a_bare_pod_has_no_owner() {
        assert_eq!(owner_of(r#"{"metadata":{"name":"web-1"}}"#), None);
    }

    #[test]
    fn a_deployment_selector_is_comma_joined() {
        let deployment = r#"{"spec":{"selector":{"matchLabels":{"app":"web","tier":"frontend"}}}}"#;
        assert_eq!(
            selector_of(deployment),
            Some("app=web,tier=frontend".into())
        );
    }

    #[test]
    fn a_statefulset_selector_is_read_from_the_same_place() {
        let sts = r#"{"spec":{"selector":{"matchLabels":{"app":"db"}}}}"#;
        assert_eq!(selector_of(sts), Some("app=db".into()));
    }

    #[test]
    fn a_selector_without_match_labels_is_none() {
        let job = r#"{"spec":{"selector":{}}}"#;
        assert_eq!(selector_of(job), None);
    }

    #[test]
    fn the_follow_script_uses_the_selector_when_there_is_one() {
        let script = follow_script(
            "C:/bin/kubectl.exe",
            "default",
            Some("app=web"),
            "web-1",
            None,
        );
        assert!(script.contains("SEL='app=web'"));
        assert!(script.contains("\"$K\" get pod -n \"$NS\" -l \"$SEL\""));
        assert!(script.contains("\"$K\" logs -f --timestamps --tail=200"));
    }

    #[test]
    fn the_follow_script_falls_back_to_the_pod_name() {
        let script = follow_script("kubectl", "ns", None, "web-1", Some("sidecar"));
        assert!(script.contains("-c 'sidecar'"));
        assert!(script.contains("'web-1'"));
        assert!(script.contains("\"$K\" logs -f --timestamps"));
        assert!(!script.contains("SEL="));
    }
}
