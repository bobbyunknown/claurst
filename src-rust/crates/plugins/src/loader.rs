/// Plugin discovery and loading — ported from `pluginLoader.ts` / `pluginDirectories.ts`.
///
/// Scan order (matches TS precedence):
/// 1. `~/.claurst/plugins/<name>/`  — user-global plugins
/// 2. `<project>/.claurst/plugins/<name>/`  — project-local plugins
/// 3. Extra paths from `settings.plugin_paths` (if the field exists)
///
/// Each plugin directory must contain a `plugin.json` or `plugin.toml`
/// manifest file.  A bare manifest file (no containing directory) is also
/// accepted.
use crate::manifest::{PluginHooksConfig, PluginManifest, PluginMcpServer};
use crate::plugin::{LoadedPlugin, PluginError, PluginSource};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// Public helpers
// ---------------------------------------------------------------------------

/// Return the default user-level plugins directory: `<claurst home>/plugins`.
pub fn default_user_plugins_dir() -> Option<PathBuf> {
    Some(claurst_core::config::Settings::config_dir().join("plugins"))
}

/// Return the project-level plugins directory: `<project>/.claurst/plugins`.
pub fn project_plugins_dir(project_dir: &Path) -> PathBuf {
    project_dir.join(".claurst").join("plugins")
}

// ---------------------------------------------------------------------------
// Core loader
// ---------------------------------------------------------------------------

/// Discover and load all plugins from the given root directories.
///
/// Each directory in `search_dirs` is scanned at depth 1: every immediate
/// subdirectory (or manifest file) is treated as a candidate plugin.
pub async fn discover_plugins(
    search_dirs: &[PathBuf],
    source: PluginSource,
) -> (Vec<LoadedPlugin>, Vec<PluginError>) {
    let mut plugins: Vec<LoadedPlugin> = Vec::new();
    let mut errors: Vec<PluginError> = Vec::new();

    for dir in search_dirs {
        if !dir.exists() {
            continue;
        }

        let entries = match std::fs::read_dir(dir) {
            Ok(e) => e,
            Err(e) => {
                errors.push(PluginError::Io {
                    path: dir.to_string_lossy().into_owned(),
                    message: e.to_string(),
                });
                continue;
            }
        };

        for entry in entries.flatten() {
            let path = entry.path();
            match try_load_from_path(&path, source.clone()) {
                Ok(Some(plugin)) => plugins.push(plugin),
                Ok(None) => {}
                Err(e) => errors.push(e),
            }
        }
    }

    (plugins, errors)
}

/// Try to load a plugin from a filesystem path.
///
/// `path` can be:
/// - A directory containing `plugin.json` or `plugin.toml`
/// - A direct `plugin.json` or `plugin.toml` file
///
/// Returns `Ok(None)` if the path does not look like a plugin (no manifest
/// found) without adding an error.
pub fn try_load_from_path(
    path: &Path,
    source: PluginSource,
) -> Result<Option<LoadedPlugin>, PluginError> {
    let (plugin_dir, manifest_path) = if path.is_dir() {
        // Look for manifest inside the directory:
        // 1. .claude-plugin/plugin.json (official standard)
        // 2. plugin.json (root manifest)
        // 3. plugin/.claude-plugin/plugin.json or plugin/plugin.json (nested plugin structure)
        // 4. .claude-plugin/marketplace.json or marketplace.json (redirects to source dir)
        // 5. plugin.toml (root TOML manifest)
        let claude_plugin_json = path.join(".claude-plugin").join("plugin.json");
        let json_path = path.join("plugin.json");
        let plugin_sub_claude_json = path
            .join("plugin")
            .join(".claude-plugin")
            .join("plugin.json");
        let plugin_sub_json = path.join("plugin").join("plugin.json");
        let claude_mkt_json = path.join(".claude-plugin").join("marketplace.json");
        let root_mkt_json = path.join("marketplace.json");
        let toml_path = path.join("plugin.toml");

        if claude_plugin_json.exists() {
            (path.to_path_buf(), claude_plugin_json)
        } else if json_path.exists() {
            (path.to_path_buf(), json_path)
        } else if plugin_sub_claude_json.exists() {
            (path.join("plugin"), plugin_sub_claude_json)
        } else if plugin_sub_json.exists() {
            (path.join("plugin"), plugin_sub_json)
        } else if claude_mkt_json.exists() || root_mkt_json.exists() {
            let mkt_file = if claude_mkt_json.exists() {
                claude_mkt_json
            } else {
                root_mkt_json
            };
            if let Ok(content) = std::fs::read_to_string(&mkt_file) {
                if let Ok(val) = serde_json::from_str::<serde_json::Value>(&content) {
                    if let Some(plugins) = val.get("plugins").and_then(|p| p.as_array()) {
                        if let Some(first) = plugins.first() {
                            if let Some(src) = first.get("source").and_then(|s| s.as_str()) {
                                let sub = path.join(src.trim_start_matches("./"));
                                if sub.is_dir() {
                                    if let Ok(Some(loaded)) =
                                        try_load_from_path(&sub, source.clone())
                                    {
                                        return Ok(Some(loaded));
                                    }
                                }
                            }
                        }
                    }
                }
            }
            (path.to_path_buf(), mkt_file)
        } else if toml_path.exists() {
            (path.to_path_buf(), toml_path)
        } else {
            // Directory with no manifest — not a plugin, skip silently.
            return Ok(None);
        }
    } else if path.is_file() {
        // Accept a bare manifest file.
        let name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if name == "plugin.json" || name == "plugin.toml" || name == "marketplace.json" {
            let parent = path.parent().unwrap_or(Path::new("."));
            let plugin_dir =
                if parent.file_name().and_then(|n| n.to_str()) == Some(".claude-plugin") {
                    parent.parent().unwrap_or(parent).to_path_buf()
                } else {
                    parent.to_path_buf()
                };
            (plugin_dir, path.to_path_buf())
        } else {
            return Ok(None);
        }
    } else {
        return Ok(None);
    };

    let mut manifest = load_manifest(&manifest_path)?;
    if manifest.name.trim().is_empty() {
        manifest.name = plugin_dir
            .file_name()
            .and_then(|n| n.to_str())
            .unwrap_or("plugin")
            .to_string();
    }

    // Resolve sub-paths.
    let commands_path = {
        let p = plugin_dir.join("commands");
        if p.is_dir() {
            Some(p)
        } else if let Some(first_cmd) = manifest.commands.first() {
            let p = plugin_dir.join(first_cmd.trim_end_matches('/'));
            if p.is_dir() || p.is_file() {
                Some(p)
            } else {
                None
            }
        } else {
            None
        }
    };
    let agents_path = {
        let p = plugin_dir.join("agents");
        if p.is_dir() {
            Some(p)
        } else if let Some(first_agt) = manifest.agents.first() {
            let p = plugin_dir.join(first_agt.trim_end_matches('/'));
            if p.is_dir() || p.is_file() {
                Some(p)
            } else {
                None
            }
        } else {
            None
        }
    };
    let skills_path = {
        let p = plugin_dir.join("skills");
        if p.is_dir() {
            Some(p)
        } else if let Some(first_skl) = manifest.skills.first() {
            let p = plugin_dir.join(first_skl.trim_end_matches('/'));
            if p.is_dir() {
                Some(p)
            } else {
                None
            }
        } else {
            None
        }
    };
    let output_styles_path = {
        let p = plugin_dir.join("output-styles");
        if p.is_dir() {
            Some(p)
        } else if let Some(first_os) = manifest.output_styles.first() {
            let p = plugin_dir.join(first_os.trim_end_matches('/'));
            if p.is_dir() || p.is_file() {
                Some(p)
            } else {
                None
            }
        } else {
            None
        }
    };

    // Load hooks config (hooks/hooks.json or inline manifest field).
    let hooks_config = load_hooks_config(&plugin_dir, &manifest);

    // Load MCP servers if not already populated.
    load_plugin_mcp_servers(&plugin_dir, &mut manifest);

    let plugin_name = manifest.name.clone();
    let plugin_source_id = format!("{}@{}", plugin_name, source.label());

    Ok(Some(LoadedPlugin {
        name: plugin_name,
        path: plugin_dir,
        source: source.clone(),
        source_id: plugin_source_id,
        manifest,
        enabled: true,
        commands_path,
        agents_path,
        skills_path,
        output_styles_path,
        hooks_config,
    }))
}

fn normalize_plugin_mcp_server(mut srv: PluginMcpServer, plugin_root: &str) -> PluginMcpServer {
    if srv.server_type.is_empty() || srv.server_type == "local" {
        srv.server_type = if srv.url.is_some() {
            "sse".to_string()
        } else {
            "stdio".to_string()
        };
    }
    if let Some(cmd) = srv.command.as_mut() {
        *cmd = expand_plugin_var(cmd, plugin_root);
    }
    for arg in srv.args.iter_mut() {
        *arg = expand_plugin_var(arg, plugin_root);
    }
    if let Some(url) = srv.url.as_mut() {
        *url = expand_plugin_var(url, plugin_root);
    }

    // Set standard Claude Code plugin root environment variables
    srv.env
        .entry("CLAUDE_PLUGIN_ROOT".to_string())
        .or_insert_with(|| plugin_root.to_string());
    srv.env
        .entry("COPILOT_PLUGIN_ROOT".to_string())
        .or_insert_with(|| plugin_root.to_string());
    srv.env
        .entry("PLUGIN_ROOT".to_string())
        .or_insert_with(|| plugin_root.to_string());

    for v in srv.env.values_mut() {
        *v = expand_plugin_var(v, plugin_root);
    }
    srv
}

pub fn load_plugin_mcp_servers(plugin_dir: &Path, manifest: &mut PluginManifest) {
    let plugin_root = plugin_dir.to_string_lossy().to_string();
    if !manifest.mcp_servers.is_empty() {
        manifest.mcp_servers = manifest
            .mcp_servers
            .drain(..)
            .map(|srv| normalize_plugin_mcp_server(srv, &plugin_root))
            .collect();
        return;
    }

    let candidates = [
        ".mcp.copilot.json",
        ".mcp.json",
        "mcp.json",
        ".claude/mcp.json",
    ];

    for filename in &candidates {
        let p = plugin_dir.join(filename);
        if p.exists() {
            if let Ok(bytes) = std::fs::read(&p) {
                if let Ok(val) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(servers) = parse_mcp_servers_json(&val, plugin_dir) {
                        manifest.mcp_servers = servers;
                        return;
                    }
                }
            }
        }
    }
}

fn parse_mcp_servers_json(
    val: &serde_json::Value,
    plugin_dir: &Path,
) -> Option<Vec<PluginMcpServer>> {
    let servers_obj = if let Some(mcp) = val.get("mcpServers") {
        mcp
    } else {
        val
    };

    let plugin_root = plugin_dir.to_string_lossy().to_string();

    if let Some(obj) = servers_obj.as_object() {
        let mut result = Vec::new();
        for (name, srv_val) in obj {
            let mut srv_val_clone = srv_val.clone();
            if let Some(o) = srv_val_clone.as_object_mut() {
                o.entry("name".to_string())
                    .or_insert_with(|| serde_json::Value::String(name.clone()));
            }
            match serde_json::from_value::<PluginMcpServer>(srv_val_clone) {
                Ok(mut srv) => {
                    if srv.name.is_empty() {
                        srv.name = name.clone();
                    }
                    result.push(normalize_plugin_mcp_server(srv, &plugin_root));
                }
                Err(e) => {
                    tracing::warn!("Failed to parse plugin MCP server '{}': {}", name, e);
                }
            }
        }
        if !result.is_empty() {
            return Some(result);
        }
    } else if let Some(arr) = servers_obj.as_array() {
        let mut result = Vec::new();
        for srv_val in arr {
            if let Ok(srv) = serde_json::from_value::<PluginMcpServer>(srv_val.clone()) {
                result.push(normalize_plugin_mcp_server(srv, &plugin_root));
            }
        }
        if !result.is_empty() {
            return Some(result);
        }
    }
    None
}

fn expand_plugin_var(s: &str, plugin_root: &str) -> String {
    let substituted = s
        .replace("${CLAUDE_PLUGIN_ROOT}", plugin_root)
        .replace("${COPILOT_PLUGIN_ROOT}", plugin_root)
        .replace("${PLUGIN_ROOT}", plugin_root)
        .replace("$CLAUDE_PLUGIN_ROOT", plugin_root)
        .replace("$COPILOT_PLUGIN_ROOT", plugin_root)
        .replace("$PLUGIN_ROOT", plugin_root);
    expand_env_fallback(&substituted)
}

fn expand_env_fallback(v: &str) -> String {
    if v.starts_with("${") && v.ends_with('}') {
        let inner = &v[2..v.len() - 1];
        if let Some((var_name, fallback)) = inner.split_once(":-") {
            if let Ok(val) = std::env::var(var_name) {
                if !val.is_empty() {
                    return val;
                }
            }
            return fallback.to_string();
        } else if let Ok(val) = std::env::var(inner) {
            return val;
        }
    }
    v.to_string()
}

// ---------------------------------------------------------------------------
// Manifest loading
// ---------------------------------------------------------------------------

fn load_manifest(path: &Path) -> Result<PluginManifest, PluginError> {
    let bytes = std::fs::read(path).map_err(|e| PluginError::Io {
        path: path.to_string_lossy().into_owned(),
        message: e.to_string(),
    })?;

    let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("json");

    let manifest = match ext {
        "toml" => PluginManifest::from_toml(&bytes).map_err(|e| PluginError::InvalidManifest {
            path: path.to_string_lossy().into_owned(),
            message: e.to_string(),
        })?,
        _ => PluginManifest::from_json(&bytes).map_err(|e| PluginError::InvalidManifest {
            path: path.to_string_lossy().into_owned(),
            message: e.to_string(),
        })?,
    };

    Ok(manifest)
}

// ---------------------------------------------------------------------------
// Hooks loading
// ---------------------------------------------------------------------------

/// Load hooks for a plugin.
///
/// Priority:
/// 1. Manifest string path to hooks file (e.g. `hooks/hooks.copilot.json`)
/// 2. `hooks/hooks.json` or `hooks/hooks.copilot.json` in plugin dir
/// 3. Inline `hooks` object in the manifest
pub fn load_hooks_config(
    plugin_dir: &Path,
    manifest: &PluginManifest,
) -> Option<PluginHooksConfig> {
    // 1. Manifest path reference
    if let Some(ref inline) = manifest.hooks {
        if let Some(path_str) = inline.as_str() {
            let custom_file = plugin_dir.join(path_str);
            if custom_file.exists() {
                if let Ok(bytes) = std::fs::read(&custom_file) {
                    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                        if let Some(config) = crate::hooks::parse_hooks_value(&value) {
                            return Some(config);
                        }
                    }
                }
            }
        } else if let Some(config) = crate::hooks::parse_hooks_value(inline) {
            return Some(config);
        }
    }

    // 2. Standard hooks filenames in hooks/
    for filename in &["hooks.json", "hooks.copilot.json", "hooks.claude.json"] {
        let hooks_file = plugin_dir.join("hooks").join(filename);
        if hooks_file.exists() {
            if let Ok(bytes) = std::fs::read(&hooks_file) {
                if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
                    if let Some(config) = crate::hooks::parse_hooks_value(&value) {
                        return Some(config);
                    }
                }
            }
        }
    }

    None
}

// ---------------------------------------------------------------------------
// Command definitions collected from a plugin
// ---------------------------------------------------------------------------

/// Scan a plugin's commands directory and return all `PluginCommandDef` items.
pub fn collect_command_defs(plugin: &LoadedPlugin) -> Vec<crate::plugin::PluginCommandDef> {
    let mut defs: Vec<crate::plugin::PluginCommandDef> = Vec::new();
    let capabilities = plugin.manifest.capabilities.clone();

    // Commands from the `commands/` directory.
    if let Some(ref cmd_dir) = plugin.commands_path {
        collect_markdown_commands(cmd_dir, &plugin.name, capabilities.clone(), &mut defs);
    }

    // Commands/skills from the `skills/` directory.
    if let Some(ref skills_dir) = plugin.skills_path {
        collect_markdown_commands(skills_dir, &plugin.name, capabilities.clone(), &mut defs);
    }

    // Extra commands declared in the manifest.
    for rel_path in &plugin.manifest.commands {
        let abs = plugin.path.join(rel_path.trim_start_matches("./"));
        if abs.is_file() && abs.extension().map(|e| e == "md").unwrap_or(false) {
            let cmd_name = command_name_from_file(&abs, &plugin.name);
            defs.push(crate::plugin::PluginCommandDef {
                name: cmd_name,
                description: extract_description_from_markdown_file(&abs)
                    .unwrap_or_else(|| "Plugin command".to_string()),
                plugin_name: plugin.name.clone(),
                plugin_source_id: plugin.source_id.clone(),
                run_action: crate::plugin::CommandRunAction::MarkdownPrompt {
                    file_path: abs.to_string_lossy().into_owned(),
                    plugin_root: plugin.path.to_string_lossy().into_owned(),
                },
                plugin_capabilities: capabilities.clone(),
            });
        } else if abs.is_dir() {
            collect_markdown_commands(&abs, &plugin.name, capabilities.clone(), &mut defs);
        }
    }

    defs
}

/// Recursively collect .md files from `dir` into `PluginCommandDef` items.
fn collect_markdown_commands(
    dir: &Path,
    plugin_name: &str,
    capabilities: Option<Vec<String>>,
    defs: &mut Vec<crate::plugin::PluginCommandDef>,
) {
    use walkdir::WalkDir;

    for entry in WalkDir::new(dir)
        .min_depth(1)
        .into_iter()
        .filter_map(|e| e.ok())
    {
        let path = entry.path();
        if !path.is_file() {
            continue;
        }
        let file_name = path.file_name().and_then(|n| n.to_str()).unwrap_or("");

        // SKILL.md — use parent directory name as command name.
        if file_name.eq_ignore_ascii_case("skill.md") {
            let skill_dir = path.parent().unwrap_or(dir);
            let base_name = skill_dir
                .file_name()
                .and_then(|n| n.to_str())
                .unwrap_or("skill");
            let cmd_name = format!("{}:{}", plugin_name, base_name);
            defs.push(crate::plugin::PluginCommandDef {
                name: cmd_name,
                description: extract_description_from_markdown_file(path)
                    .unwrap_or_else(|| "Plugin skill".to_string()),
                plugin_name: plugin_name.to_string(),
                plugin_source_id: String::new(),
                run_action: crate::plugin::CommandRunAction::MarkdownPrompt {
                    file_path: path.to_string_lossy().into_owned(),
                    plugin_root: dir.to_string_lossy().into_owned(),
                },
                plugin_capabilities: capabilities.clone(),
            });
            continue;
        }

        if path.extension().map(|e| e == "md").unwrap_or(false) {
            let cmd_name = command_name_from_file(path, plugin_name);
            defs.push(crate::plugin::PluginCommandDef {
                name: cmd_name,
                description: extract_description_from_markdown_file(path)
                    .unwrap_or_else(|| "Plugin command".to_string()),
                plugin_name: plugin_name.to_string(),
                plugin_source_id: String::new(),
                run_action: crate::plugin::CommandRunAction::MarkdownPrompt {
                    file_path: path.to_string_lossy().into_owned(),
                    plugin_root: dir.to_string_lossy().into_owned(),
                },
                plugin_capabilities: capabilities.clone(),
            });
        }
    }
}

/// Derive a slash-command name from a markdown file path.
///
/// e.g. `<plugin_dir>/commands/build/deploy.md` → `myplugin:build:deploy`
fn command_name_from_file(path: &Path, plugin_name: &str) -> String {
    let stem = path.file_stem().and_then(|s| s.to_str()).unwrap_or("cmd");
    format!("{}:{}", plugin_name, stem)
}

/// Pull the description from a markdown file (respecting YAML frontmatter if present).
fn extract_description_from_markdown_file(path: &Path) -> Option<String> {
    let content = std::fs::read_to_string(path).ok()?;
    let trimmed_content = content.trim();
    if let Some(after_open) = trimmed_content.strip_prefix("---") {
        if let Some(close_pos) = after_open.find("\n---") {
            let frontmatter = &after_open[..close_pos];
            for line in frontmatter.lines() {
                let line = line.trim();
                if let Some(v) = line.strip_prefix("description:") {
                    let desc = v.trim().trim_matches('"').trim_matches('\'').trim();
                    if !desc.is_empty() {
                        return Some(desc.to_string());
                    }
                }
            }
            let rest = after_open[close_pos + 4..].trim_start_matches(['\r', '\n']);
            for line in rest.lines() {
                let trimmed = line.trim_start_matches('#').trim();
                if !trimmed.is_empty() && !trimmed.starts_with("---") {
                    return Some(trimmed.to_string());
                }
            }
        }
    }
    for line in trimmed_content.lines() {
        let trimmed = line.trim_start_matches('#').trim();
        if !trimmed.is_empty() && !trimmed.starts_with("---") {
            return Some(trimmed.to_string());
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_parse_mcp_servers_json_object_map() {
        let json_str = r#"{
            "mcpServers": {
                "agentmemory": {
                    "type": "local",
                    "command": "npx",
                    "args": ["-y", "@agentmemory/mcp"],
                    "env": {
                        "AGENTMEMORY_URL": "${AGENTMEMORY_URL:-http://localhost:3111}"
                    }
                }
            }
        }"#;
        let val: serde_json::Value = serde_json::from_str(json_str).unwrap();
        let servers = parse_mcp_servers_json(&val, Path::new("/tmp/test-plugin")).unwrap();
        assert_eq!(servers.len(), 1);
        let srv = &servers[0];
        assert_eq!(srv.name, "agentmemory");
        assert_eq!(srv.command, Some("npx".to_string()));
        assert_eq!(srv.args, vec!["-y", "@agentmemory/mcp"]);
        assert_eq!(srv.server_type, "stdio");
        assert_eq!(
            srv.env.get("AGENTMEMORY_URL"),
            Some(&"http://localhost:3111".to_string())
        );
        assert_eq!(
            srv.env.get("CLAUDE_PLUGIN_ROOT"),
            Some(&"/tmp/test-plugin".to_string())
        );
    }

    #[test]
    fn test_load_plugin_mcp_servers_inline_manifest() {
        let manifest_json = r#"{
            "name": "context-mode",
            "version": "1.0.0",
            "mcpServers": {
                "context-mode": {
                    "command": "node",
                    "args": ["${CLAUDE_PLUGIN_ROOT}/start.mjs"]
                }
            }
        }"#;
        let mut manifest = PluginManifest::from_json(manifest_json.as_bytes()).unwrap();
        assert_eq!(manifest.mcp_servers.len(), 1);
        assert_eq!(
            manifest.mcp_servers[0].args,
            vec!["${CLAUDE_PLUGIN_ROOT}/start.mjs"]
        );

        load_plugin_mcp_servers(
            Path::new("/home/user/.claurst/plugins/context-mode"),
            &mut manifest,
        );
        assert_eq!(manifest.mcp_servers.len(), 1);
        let srv = &manifest.mcp_servers[0];
        assert_eq!(srv.name, "context-mode");
        assert_eq!(
            srv.args,
            vec!["/home/user/.claurst/plugins/context-mode/start.mjs"]
        );
        assert_eq!(
            srv.env.get("CLAUDE_PLUGIN_ROOT"),
            Some(&"/home/user/.claurst/plugins/context-mode".to_string())
        );
    }
}
