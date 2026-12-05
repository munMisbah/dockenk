use std::collections::{BTreeMap, HashSet};
use std::path::{Component, Path};

/// Normalized summary of a Docker container used in the Explorer tree and snapshots.
#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ContainerSummary {
    pub id: String,
    pub short_id: String,
    pub name: String,
    pub image: String,
    pub state: String,
    pub status: String,
    pub healthy_or_zero_exit: bool,
    pub ports_summary: String,
    pub compose_project: Option<String>,
    pub compose_service: Option<String>,
    pub compose_working_dir: Option<String>,
    pub compose_config_files: Option<String>,
}

/// Compose project grouping indices into the current container snapshot.
struct ComposeGroup {
    project: String,
    working_dir: Option<String>,
    running_count: usize,
    total_count: usize,
    containers: Vec<usize>,
}

/// Flattened tree row rendered inside the `[1] Explorer` Bento card.
#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ExplorerItem {
    ComposeHeader {
        project: String,
        working_dir: Option<String>,
        running: usize,
        total: usize,
        expanded: bool,
    },
    StandaloneHeader {
        count: usize,
        expanded: bool,
    },
    /// Index into the container snapshot used to build this tree.
    Container(usize),
}

/// Supported stack-level Docker Compose actions executed without a shell wrapper.
#[derive(Copy, Clone, Debug, Eq, PartialEq)]
pub enum ComposeAction {
    Up,
    Down { remove_volumes: bool },
    Restart,
    Pull,
    Build,
}

impl ComposeAction {
    pub const MENU: [(Self, &'static str); 5] = [
        (Self::Up, "Start / recreate Compose stack in detached mode"),
        (Self::Restart, "Restart all services in this Compose stack"),
        (Self::Pull, "Pull latest images for all stack services"),
        (Self::Build, "Build or rebuild stack service images"),
        (
            Self::Down {
                remove_volumes: false,
            },
            "Stop & remove stack (confirm; press [v] for -v)",
        ),
    ];

    pub const fn label(self) -> &'static str {
        match self {
            Self::Up => "up -d",
            Self::Down {
                remove_volumes: false,
            } => "down",
            Self::Down {
                remove_volumes: true,
            } => "down -v",
            Self::Restart => "restart",
            Self::Pull => "pull",
            Self::Build => "build",
        }
    }
}

/// Groups containers deterministically into sorted Compose project groups and standalone items.
fn build_compose_groups(containers: &[ContainerSummary]) -> (Vec<ComposeGroup>, Vec<usize>) {
    let mut grouped: BTreeMap<&str, ComposeGroup> = BTreeMap::new();
    let mut standalone: Vec<usize> = Vec::new();

    for (index, container) in containers.iter().enumerate() {
        if let Some(project) = container
            .compose_project
            .as_deref()
            .filter(|p| !p.trim().is_empty())
        {
            let entry = grouped.entry(project).or_insert_with(|| ComposeGroup {
                project: project.to_string(),
                working_dir: container.compose_working_dir.clone(),
                running_count: 0,
                total_count: 0,
                containers: Vec::new(),
            });

            if entry.working_dir.is_none() {
                entry.working_dir = container.compose_working_dir.clone();
            }
            if container.state.eq_ignore_ascii_case("running") {
                entry.running_count += 1;
            }
            entry.total_count += 1;
            entry.containers.push(index);
        } else {
            standalone.push(index);
        }
    }

    let mut groups: Vec<ComposeGroup> = grouped.into_values().collect();
    for group in &mut groups {
        group.containers.sort_by(|&a, &b| {
            let a = &containers[a];
            let b = &containers[b];
            let a_svc = a.compose_service.as_deref().unwrap_or(&a.name);
            let b_svc = b.compose_service.as_deref().unwrap_or(&b.name);
            a_svc
                .cmp(b_svc)
                .then_with(|| a.name.cmp(&b.name))
                .then_with(|| a.id.cmp(&b.id))
        });
    }

    standalone.sort_by(|&a, &b| {
        let a = &containers[a];
        let b = &containers[b];
        a.name.cmp(&b.name).then_with(|| a.id.cmp(&b.id))
    });
    (groups, standalone)
}

/// Flattens grouped Compose projects and standalone containers into `ExplorerItem` rows
/// respecting each group's expand/collapse state.
pub fn group_containers(
    containers: &[ContainerSummary],
    expanded_projects: &HashSet<String>,
    standalone_expanded: bool,
) -> Vec<ExplorerItem> {
    let (groups, standalone) = build_compose_groups(containers);
    let mut items = Vec::with_capacity(groups.len() + containers.len() + 1);

    for group in groups {
        let expanded = expanded_projects.contains(&group.project);
        items.push(ExplorerItem::ComposeHeader {
            project: group.project,
            working_dir: group.working_dir,
            running: group.running_count,
            total: group.total_count,
            expanded,
        });
        if expanded {
            for index in group.containers {
                items.push(ExplorerItem::Container(index));
            }
        }
    }

    if !standalone.is_empty() {
        items.push(ExplorerItem::StandaloneHeader {
            count: standalone.len(),
            expanded: standalone_expanded,
        });
        if standalone_expanded {
            for index in standalone {
                items.push(ExplorerItem::Container(index));
            }
        }
    }

    items
}

/// Validates a Docker Compose project name to prevent CLI option injection and shell metacharacters.
///
/// Rejects empty names, names exceeding 128 bytes, names starting with `'-'` or non-alphanumeric
/// characters, and any character outside `[A-Za-z0-9_-]`.
pub fn validate_compose_project_name(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Compose project name must not be empty".to_string());
    }
    if name.len() > 128 {
        return Err("Compose project name exceeds 128 characters".to_string());
    }
    if name.starts_with('-') {
        return Err("Compose project name must not start with '-'".to_string());
    }
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return Err("Compose project name must not be empty".to_string());
    };
    if !first.is_ascii_alphanumeric() {
        return Err(format!(
            "Compose project name must start with an ASCII letter or digit, got '{first}'"
        ));
    }
    for ch in chars {
        if !(ch.is_ascii_alphanumeric() || ch == '_' || ch == '-') {
            return Err(format!(
                "Compose project name contains forbidden character '{ch}'"
            ));
        }
    }
    Ok(())
}

fn validate_compose_path_arg(raw_path: &str, kind: &str) -> Result<String, String> {
    let trimmed = raw_path.trim();
    if trimmed.is_empty() {
        return Err(format!("Compose {kind} path must not be empty"));
    }
    if trimmed.starts_with('-') {
        return Err(format!("Compose {kind} path must not start with '-'"));
    }
    if trimmed.chars().any(|c| c.is_control() || c == '\0') {
        return Err(format!("Compose {kind} path contains control characters"));
    }
    let path = Path::new(trimmed);
    if !path.is_absolute() {
        return Err(format!("Compose {kind} path must be absolute: '{trimmed}'"));
    }
    if path.components().any(|c| matches!(c, Component::ParentDir)) {
        return Err(format!(
            "Compose {kind} path must not contain '..' traversal components"
        ));
    }
    Ok(trimmed.to_string())
}

/// Builds a safe explicit argv vector for `tokio::process::Command::new("docker").args(...)`
/// without ever invoking a shell (`sh -c`).
pub fn build_compose_args(
    project: &str,
    working_dir: Option<&str>,
    config_files: Option<&str>,
    action: ComposeAction,
) -> Result<Vec<String>, String> {
    validate_compose_project_name(project)?;

    let mut args = vec!["compose".to_string(), "-p".to_string(), project.to_string()];

    if let Some(dir) = working_dir.map(str::trim).filter(|s| !s.is_empty()) {
        let safe_dir = validate_compose_path_arg(dir, "working_dir")?;
        args.push("--project-directory".to_string());
        args.push(safe_dir);
    }

    if let Some(files) = config_files.map(str::trim).filter(|s| !s.is_empty()) {
        for raw_file in files.split(',') {
            let trimmed = raw_file.trim();
            if trimmed.is_empty() {
                continue;
            }
            let safe_file = validate_compose_path_arg(trimmed, "config_file")?;
            args.push("-f".to_string());
            args.push(safe_file);
        }
    }

    match action {
        ComposeAction::Up => {
            args.push("up".to_string());
            args.push("-d".to_string());
        }
        ComposeAction::Down {
            remove_volumes: false,
        } => {
            args.push("down".to_string());
        }
        ComposeAction::Down {
            remove_volumes: true,
        } => {
            args.push("down".to_string());
            args.push("-v".to_string());
        }
        ComposeAction::Restart => {
            args.push("restart".to_string());
        }
        ComposeAction::Pull => {
            args.push("pull".to_string());
        }
        ComposeAction::Build => {
            args.push("build".to_string());
        }
    }

    Ok(args)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_container(
        id: &str,
        name: &str,
        state: &str,
        project: Option<&str>,
        service: Option<&str>,
    ) -> ContainerSummary {
        ContainerSummary {
            id: id.to_string(),
            short_id: id.chars().take(12).collect(),
            name: name.to_string(),
            image: "nginx:alpine".to_string(),
            state: state.to_string(),
            status: "Up 1 hour".to_string(),
            healthy_or_zero_exit: state == "running",
            ports_summary: "8080->80/tcp".to_string(),
            compose_project: project.map(str::to_string),
            compose_service: service.map(str::to_string),
            compose_working_dir: project.map(|p| format!("/srv/{p}")),
            compose_config_files: project.map(|p| format!("/srv/{p}/compose.yaml")),
        }
    }

    #[test]
    fn group_containers_organizes_compose_and_standalone_respecting_expansion() {
        let containers = vec![
            sample_container("c1", "web-api", "running", Some("web-stack"), Some("api")),
            sample_container("c2", "web-db", "exited", Some("web-stack"), Some("db")),
            sample_container("c3", "solo-redis", "running", None, None),
        ];

        let mut expanded = HashSet::new();
        expanded.insert("web-stack".to_string());

        let items = group_containers(&containers, &expanded, false);
        assert_eq!(items.len(), 4);
        assert!(matches!(
            &items[0],
            ExplorerItem::ComposeHeader {
                project,
                running: 1,
                total: 2,
                expanded: true,
                ..
            } if project == "web-stack"
        ));
        assert!(
            matches!(&items[1], ExplorerItem::Container(index) if containers[*index].id == "c1")
        );
        assert!(
            matches!(&items[2], ExplorerItem::Container(index) if containers[*index].id == "c2")
        );
        assert!(matches!(
            &items[3],
            ExplorerItem::StandaloneHeader {
                count: 1,
                expanded: false
            }
        ));

        let items_all = group_containers(&containers, &expanded, true);
        assert_eq!(items_all.len(), 5);
        assert!(
            matches!(&items_all[4], ExplorerItem::Container(index) if containers[*index].id == "c3")
        );
    }

    #[test]
    fn validate_compose_project_name_blocks_injection_and_options() {
        assert!(validate_compose_project_name("web-stack_01").is_ok());
        assert!(validate_compose_project_name("app").is_ok());

        assert!(validate_compose_project_name("").is_err());
        assert!(validate_compose_project_name("-evil").is_err());
        assert!(validate_compose_project_name("--file=/etc/passwd").is_err());
        assert!(validate_compose_project_name("web;rm -rf /").is_err());
        assert!(validate_compose_project_name("$(whoami)").is_err());
        assert!(validate_compose_project_name("web stack").is_err());
        assert!(validate_compose_project_name("../escape").is_err());
    }

    #[test]
    fn build_compose_args_produces_safe_argv_without_shell() {
        let args = build_compose_args(
            "web-stack",
            Some("/srv/web-stack"),
            Some("/srv/web-stack/compose.yaml, /srv/web-stack/compose.override.yaml"),
            ComposeAction::Up,
        )
        .expect("valid compose args");

        assert_eq!(
            args,
            vec![
                "compose",
                "-p",
                "web-stack",
                "--project-directory",
                "/srv/web-stack",
                "-f",
                "/srv/web-stack/compose.yaml",
                "-f",
                "/srv/web-stack/compose.override.yaml",
                "up",
                "-d",
            ]
        );
        assert!(!args.iter().any(|a| a == "sh" || a == "-c"));

        let down_v = build_compose_args(
            "web-stack",
            None,
            None,
            ComposeAction::Down {
                remove_volumes: true,
            },
        )
        .unwrap();
        assert_eq!(down_v, vec!["compose", "-p", "web-stack", "down", "-v"]);

        // Reject relative paths or traversal paths
        assert!(
            build_compose_args("web-stack", Some("relative/dir"), None, ComposeAction::Pull)
                .is_err()
        );
        assert!(
            build_compose_args(
                "web-stack",
                None,
                Some("/srv/../etc/passwd"),
                ComposeAction::Build
            )
            .is_err()
        );
    }
}
