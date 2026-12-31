use std::fs;
use std::path::Path;
use std::path::PathBuf;

use anyhow::Result;

use super::include;
use super::models::Network;
use super::models::Stack;
use super::models::StackLayout;

/// Known compose file names, in priority order.
const COMPOSE_FILE_NAMES: &[&str] = &[
    "docker-compose.yml",
    "docker-compose.yaml",
    "compose.yml",
    "compose.yaml",
];

/// Scan a root directory for stacks (each subdirectory is potentially a stack).
pub fn scan_root(root_path: &Path) -> Result<Vec<Stack>> {
    let mut stacks = Vec::new();
    if !root_path.exists() || !root_path.is_dir() {
        return Ok(stacks);
    }

    for entry in fs::read_dir(root_path)? {
        let entry = entry?;
        let path = entry.path();
        if path.is_dir() {
            // Skip hidden directories
            if path
                .file_name()
                .is_some_and(|n| n.to_string_lossy().starts_with('.'))
            {
                continue;
            }

            match scan_stack(&path) {
                Ok(stack) => stacks.push(stack),
                Err(e) => log::error!("Failed to scan stack {}: {e}", path.display()),
            }
        }
    }

    stacks.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(stacks)
}

/// Scan a single directory as a stack, detecting its layout and parsing compose files.
///
/// A compose file that can't be parsed doesn't fail the scan. It is reported in `Stack::error`, so
/// that the stack stays visible.
pub fn scan_stack(stack_path: &Path) -> Result<Stack> {
    let name = stack_path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("unknown")
        .to_string();

    let layout = detect_layout(stack_path);
    let mut services = Vec::new();
    let mut networks: Vec<Network> = Vec::new();
    let mut errors = Vec::new();

    for compose_file in list_compose_files(stack_path, &layout) {
        let tree = include::read_tree(&compose_file);

        services.extend(tree.services.into_iter().map(|mut service| {
            if layout == StackLayout::Nested {
                service.folder_path = compose_file.parent().map(Path::to_owned);
            }
            service
        }));
        for network in tree.networks {
            if !networks.iter().any(|known| known.name == network.name) {
                networks.push(network);
            }
        }
        errors.extend(tree.errors.into_iter().map(|(file, e)| {
            log::warn!("Problem in {}: {e}", file.display());
            let file = file.strip_prefix(stack_path).unwrap_or(&file);
            format!("{}: {e}", file.display())
        }));
    }

    Ok(Stack {
        name,
        root_path: stack_path.to_path_buf(),
        layout,
        services,
        networks,
        error: (!errors.is_empty()).then(|| errors.join("\n")),
    })
}

/// Scan a specific stack by name from a root directory.
#[allow(dead_code)]
pub fn focused_stack(root_path: &Path, stack_name: &str) -> Result<Stack> {
    let stack_path = root_path.join(stack_name);
    scan_stack(&stack_path)
}

/// Detect which layout a stack uses.
///
/// - FLAT: The stack directory itself contains a compose file
/// - MODULAR: That compose file includes others
/// - NESTED: The stack directory contains subdirectories with compose files
pub fn detect_layout(stack_path: &Path) -> StackLayout {
    // If the root has a compose file, it's FLAT or MODULAR
    if let Some(compose_file) = find_compose_file(stack_path) {
        return if include::has_includes(&compose_file) {
            StackLayout::Modular
        } else {
            StackLayout::Flat
        };
    }

    // Otherwise check if any subdirectory has a compose file → NESTED
    if let Ok(entries) = fs::read_dir(stack_path) {
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() && find_compose_file(&path).is_some() {
                return StackLayout::Nested;
            }
        }
    }

    // Default to Nested (allows creating new nested stacks in empty dirs)
    StackLayout::Nested
}

/// Find a compose file in a directory, checking multiple naming variants.
pub fn find_compose_file(dir: &Path) -> Option<PathBuf> {
    for name in COMPOSE_FILE_NAMES {
        let path = dir.join(name);
        if path.exists() {
            return Some(path);
        }
    }
    None
}

/// Check if a directory looks like it could be a stack root
/// (has compose files directly or in subdirectories).
#[allow(dead_code)]
pub fn is_stack_directory(path: &Path) -> bool {
    if !path.is_dir() {
        return false;
    }

    // Direct compose file
    if find_compose_file(path).is_some() {
        return true;
    }

    // Subdirectories with compose files
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            let child = entry.path();
            if child.is_dir() && find_compose_file(&child).is_some() {
                return true;
            }
        }
    }

    false
}

/// Get the compose files that a stack is run with. They may include others.
pub fn list_compose_files(stack_path: &Path, layout: &StackLayout) -> Vec<PathBuf> {
    let mut files = Vec::new();

    match layout {
        StackLayout::Flat | StackLayout::Modular => {
            if let Some(f) = find_compose_file(stack_path) {
                files.push(f);
            }
        }
        StackLayout::Nested => {
            if let Ok(entries) = fs::read_dir(stack_path) {
                for entry in entries.flatten() {
                    let path = entry.path();
                    let is_hidden = entry.file_name().to_string_lossy().starts_with('.');
                    if path.is_dir()
                        && !is_hidden
                        && let Some(f) = find_compose_file(&path)
                    {
                        files.push(f);
                    }
                }
            }
            files.sort();
        }
    }

    files
}

/// Get all files that define a stack, including those that others include.
pub fn source_files(stack_path: &Path) -> Vec<PathBuf> {
    list_compose_files(stack_path, &detect_layout(stack_path))
        .iter()
        .flat_map(|file| include::read_tree(file).files)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixtures_dir() -> PathBuf {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
    }

    #[test]
    fn test_detect_flat_layout() {
        let flat_path = fixtures_dir().join("flat_stack");
        if flat_path.exists() {
            assert_eq!(detect_layout(&flat_path), StackLayout::Flat);
        }
    }

    #[test]
    fn test_detect_nested_layout() {
        let nested_path = fixtures_dir().join("nested_stack");
        if nested_path.exists() {
            assert_eq!(detect_layout(&nested_path), StackLayout::Nested);
        }
    }

    #[test]
    fn test_scan_flat_stack() {
        let flat_path = fixtures_dir().join("flat_stack");
        if flat_path.exists() {
            let stack = scan_stack(&flat_path).unwrap();
            assert_eq!(stack.name, "flat_stack");
            assert_eq!(stack.layout, StackLayout::Flat);
            assert_eq!(stack.services.len(), 2); // nginx + php
            assert_eq!(stack.networks.len(), 2); // frontend + backend
        }
    }

    #[test]
    fn test_scan_nested_stack() {
        let nested_path = fixtures_dir().join("nested_stack");
        if nested_path.exists() {
            let stack = scan_stack(&nested_path).unwrap();
            assert_eq!(stack.name, "nested_stack");
            assert_eq!(stack.layout, StackLayout::Nested);
            assert!(stack.services.len() >= 2); // grafana + prometheus
        }
    }

    #[test]
    fn test_scan_root_multi_stack() {
        let root_path = fixtures_dir().join("docker_stacks_root");
        if root_path.exists() {
            let stacks = scan_root(&root_path).unwrap();
            assert!(stacks.len() >= 2); // monitoring + web
            assert!(stacks.iter().any(|s| s.name == "monitoring"));
            assert!(stacks.iter().any(|s| s.name == "web"));
        }
    }

    #[test]
    fn test_is_stack_directory() {
        let flat_path = fixtures_dir().join("flat_stack");
        if flat_path.exists() {
            assert!(is_stack_directory(&flat_path));
        }

        let nested_path = fixtures_dir().join("nested_stack");
        if nested_path.exists() {
            assert!(is_stack_directory(&nested_path));
        }
    }

    #[test]
    fn test_find_compose_file_variants() {
        let flat_path = fixtures_dir().join("flat_stack");
        if flat_path.exists() {
            let found = find_compose_file(&flat_path);
            assert!(found.is_some());
            let path = found.unwrap();
            assert!(
                path.file_name()
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .contains("compose")
            );
        }
    }

    #[test]
    fn test_unreadable_files_are_reported() {
        let tmp = tempfile::TempDir::new().unwrap();
        let write = |file: &str, content: &str| {
            let path = tmp.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, content).unwrap();
        };
        write("flat/compose.yml", "services: [");
        write("nested/bad/compose.yml", "services: [");
        write(
            "nested/good/compose.yml",
            "services:\n  good:\n    image: x\n",
        );

        let stacks = scan_root(tmp.path()).unwrap();
        assert_eq!(stacks.len(), 2);
        assert!(
            stacks[0]
                .error
                .as_ref()
                .unwrap()
                .starts_with("compose.yml: ")
        );
        assert!(
            stacks[1]
                .error
                .as_ref()
                .unwrap()
                .starts_with("bad/compose.yml: ")
        );
        assert_eq!(stacks[1].services.len(), 1);
    }

    #[test]
    fn test_scan_nonexistent_root() {
        let stacks = scan_root(Path::new("/nonexistent/path")).unwrap();
        assert!(stacks.is_empty());
    }

    #[test]
    fn test_focused_stack() {
        let root = fixtures_dir().join("docker_stacks_root");
        if root.exists() {
            let stack = focused_stack(&root, "web");
            assert!(stack.is_ok());
            let stack = stack.unwrap();
            assert_eq!(stack.name, "web");
        }
    }

    #[test]
    fn test_scan_modular_stack() {
        let path = fixtures_dir().join("modular_stack");
        let stack = scan_stack(&path).unwrap();
        assert_eq!(stack.layout, StackLayout::Modular);
        assert_eq!(stack.error, None);

        let services: Vec<_> = stack
            .services
            .iter()
            .map(|s| (s.name.as_str(), s.compose_file.clone().unwrap()))
            .collect();
        assert_eq!(
            services,
            [
                ("traefik", path.join("traefik/compose.yml")),
                ("whoami", path.join("whoami/compose.yaml")),
            ]
        );
        // The network that the services share is only listed once.
        assert_eq!(stack.networks.len(), 1);

        // Docker Compose is only run for the parent file.
        assert_eq!(
            list_compose_files(&path, &stack.layout),
            [path.join("compose.yml")]
        );
        assert_eq!(source_files(&path).len(), 3);
    }

    /// Verifies that when both a root-level compose file AND service subdirectories exist,
    /// the layout is detected as FLAT (root compose file takes priority over subdirs).
    #[test]
    fn test_detect_mixed_layout() {
        let mixed_path = fixtures_dir().join("mixed_stack");
        if mixed_path.exists() {
            // mixed_stack has docker-compose.yml at root AND a web/ subdir with compose.yml
            // Current policy: root-level compose → FLAT takes priority
            assert_eq!(detect_layout(&mixed_path), StackLayout::Flat);
        }
    }

    /// Verifies that a mixed stack scanned as FLAT reads only the root compose file.
    #[test]
    fn test_scan_mixed_stack() {
        let mixed_path = fixtures_dir().join("mixed_stack");
        if mixed_path.exists() {
            let stack = scan_stack(&mixed_path).unwrap();
            assert_eq!(stack.name, "mixed_stack");
            assert_eq!(stack.layout, StackLayout::Flat);
            // Only the root compose file's service (proxy) should be read
            assert!(stack.services.iter().any(|s| s.name == "proxy"));
            // The web/ subdir service should NOT appear (flat layout only reads root file)
            assert!(!stack.services.iter().any(|s| s.name == "nginx"));
        }
    }
}
