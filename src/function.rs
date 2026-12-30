use crate::{
    config::{Agent, Config, GlobalConfig},
    utils::*,
};

use anyhow::{anyhow, bail, Context, Result};
use indexmap::IndexMap;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use std::{
    collections::{HashMap, HashSet},
    fs,
    path::{Path, PathBuf},
};

#[cfg(windows)]
const PATH_SEP: &str = ";";
#[cfg(not(windows))]
const PATH_SEP: &str = ":";

pub fn eval_tool_calls(config: &GlobalConfig, mut calls: Vec<ToolCall>) -> Result<Vec<ToolResult>> {
    let mut output = vec![];
    if calls.is_empty() {
        return Ok(output);
    }
    calls = ToolCall::dedup(calls);
    if calls.is_empty() {
        bail!("La requête a été interrompue car une boucle infinie d’appels de fonctions a été détectée.")
    }
    let mut is_all_null = true;
    for call in calls {
        let mut result = call.eval(config)?;
        if result.is_null() {
            result = json!("DONE");
        } else {
            is_all_null = false;
        }
        output.push(ToolResult::new(call, result));
    }
    if is_all_null {
        output = vec![];
    }
    Ok(output)
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ToolResult {
    pub call: ToolCall,
    pub output: Value,
}

impl ToolResult {
    pub fn new(call: ToolCall, output: Value) -> Self {
        Self { call, output }
    }
}

#[derive(Debug, Clone, Default)]
pub struct Functions {
    declarations: Vec<FunctionDeclaration>,
}

impl Functions {
    pub fn init(declarations_path: &Path) -> Result<Self> {
        let declarations: Vec<FunctionDeclaration> = if declarations_path.exists() {
            let ctx = || {
                format!(
                    "Échec du chargement des fonctions à {}",
                    declarations_path.display()
                )
            };
            let content = fs::read_to_string(declarations_path).with_context(ctx)?;
            serde_json::from_str(&content).with_context(ctx)?
        } else {
            vec![]
        };

        Ok(Self { declarations })
    }

    pub fn find(&self, name: &str) -> Option<&FunctionDeclaration> {
        self.declarations.iter().find(|v| v.name == name)
    }

    pub fn contains(&self, name: &str) -> bool {
        self.declarations.iter().any(|v| v.name == name)
    }

    pub fn declarations(&self) -> &[FunctionDeclaration] {
        &self.declarations
    }

    pub fn is_empty(&self) -> bool {
        self.declarations.is_empty()
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FunctionDeclaration {
    pub name: String,
    pub description: String,
    pub parameters: JsonSchema,
    #[serde(skip_serializing, default)]
    pub agent: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct JsonSchema {
    #[serde(rename = "type", skip_serializing_if = "Option::is_none")]
    pub type_value: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub properties: Option<IndexMap<String, JsonSchema>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub items: Option<Box<JsonSchema>>,
    #[serde(rename = "anyOf", skip_serializing_if = "Option::is_none")]
    pub any_of: Option<Vec<JsonSchema>>,
    #[serde(rename = "enum", skip_serializing_if = "Option::is_none")]
    pub enum_value: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub required: Option<Vec<String>>,
}

impl JsonSchema {
    pub fn is_empty_properties(&self) -> bool {
        match &self.properties {
            Some(v) => v.is_empty(),
            None => true,
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct ToolCall {
    pub name: String,
    pub arguments: Value,
    pub id: Option<String>,
}

type CallConfig = (String, String, Vec<String>, HashMap<String, String>);

impl ToolCall {
    pub fn dedup(calls: Vec<Self>) -> Vec<Self> {
        let mut new_calls = vec![];
        let mut seen_ids = HashSet::new();

        for call in calls.into_iter().rev() {
            if let Some(id) = &call.id {
                if !seen_ids.contains(id) {
                    seen_ids.insert(id.clone());
                    new_calls.push(call);
                }
            } else {
                new_calls.push(call);
            }
        }

        new_calls.reverse();
        new_calls
    }

    pub fn new(name: String, arguments: Value, id: Option<String>) -> Self {
        Self {
            name,
            arguments,
            id,
        }
    }

    fn builtin_arguments(&self, config: &GlobalConfig) -> Option<Value> {
        if !is_builtin_tool(&self.name) {
            return None;
        }
        {
            let cfg = config.read();
            // Un outil externe installé par l’utilisateur garde la priorité.
            if cfg.functions.contains(&self.name) {
                return None;
            }
            if let Some(agent) = &cfg.agent {
                if agent.functions().contains(&self.name) {
                    return None;
                }
            }
        }
        if self.arguments.is_object() {
            Some(self.arguments.clone())
        } else if let Some(arguments) = self.arguments.as_str() {
            serde_json::from_str(arguments).ok()
        } else {
            None
        }
    }

    pub fn eval(&self, config: &GlobalConfig) -> Result<Value> {
        if let Some(args) = self.builtin_arguments(config) {
            check_tool_perm(config, &self.name, &args)?;
            return eval_builtin_tool(config, &self.name, &args);
        }

        let (call_name, cmd_name, mut cmd_args, envs) = match &config.read().agent {
            Some(agent) => self.extract_call_config_from_agent(config, agent)?,
            None => self.extract_call_config_from_config(config)?,
        };

        let json_data = if self.arguments.is_object() {
            self.arguments.clone()
        } else if let Some(arguments) = self.arguments.as_str() {
            let arguments: Value = serde_json::from_str(arguments).map_err(|_| {
                anyhow!("L’appel '{call_name}' a des arguments invalides : {arguments}")
            })?;
            arguments
        } else {
            bail!(
                "L’appel '{call_name}' a des arguments invalides : {}",
                self.arguments
            );
        };

        check_tool_perm(config, &self.name, &json_data)?;

        cmd_args.push(json_data.to_string());

        let output = match run_llm_function(cmd_name, cmd_args, envs)? {
            Some(contents) => serde_json::from_str(&contents)
                .ok()
                .unwrap_or_else(|| json!({"output": contents})),
            None => Value::Null,
        };

        Ok(output)
    }

    fn extract_call_config_from_agent(
        &self,
        config: &GlobalConfig,
        agent: &Agent,
    ) -> Result<CallConfig> {
        let function_name = self.name.clone();
        match agent.functions().find(&function_name) {
            Some(function) => {
                let agent_name = agent.name().to_string();
                if function.agent {
                    Ok((
                        format!("{agent_name}-{function_name}"),
                        agent_name,
                        vec![function_name],
                        agent.variable_envs(),
                    ))
                } else {
                    Ok((
                        function_name.clone(),
                        function_name,
                        vec![],
                        Default::default(),
                    ))
                }
            }
            None => self.extract_call_config_from_config(config),
        }
    }

    fn extract_call_config_from_config(&self, config: &GlobalConfig) -> Result<CallConfig> {
        let function_name = self.name.clone();
        match config.read().functions.contains(&function_name) {
            true => Ok((
                function_name.clone(),
                function_name,
                vec![],
                Default::default(),
            )),
            false => bail!("Appel inattendu : {function_name} {}", self.arguments),
        }
    }
}

pub fn run_llm_function(
    cmd_name: String,
    cmd_args: Vec<String>,
    mut envs: HashMap<String, String>,
) -> Result<Option<String>> {
    let prompt = format!("Call {cmd_name} {}", cmd_args.join(" "));

    let mut bin_dirs: Vec<PathBuf> = vec![];
    if cmd_args.len() > 1 {
        let dir = Config::agent_functions_dir(&cmd_name).join("bin");
        if dir.exists() {
            bin_dirs.push(dir);
        }
    }
    bin_dirs.push(Config::functions_bin_dir());
    let current_path = std::env::var("PATH").context("Variable d’environnement PATH absente")?;
    let prepend_path = bin_dirs
        .iter()
        .map(|v| format!("{}{PATH_SEP}", v.display()))
        .collect::<Vec<_>>()
        .join("");
    envs.insert("PATH".into(), format!("{prepend_path}{current_path}"));

    let temp_file = temp_file("-eval-", "");
    envs.insert("LLM_OUTPUT".into(), temp_file.display().to_string());

    #[cfg(windows)]
    let cmd_name = polyfill_cmd_name(&cmd_name, &bin_dirs);
    if *IS_STDOUT_TERMINAL {
        println!("{}", dimmed_text(&prompt));
    }
    let exit_code = run_command(&cmd_name, &cmd_args, Some(envs))
        .map_err(|err| anyhow!("Impossible d’exécuter {cmd_name}, {err}"))?;
    if exit_code != 0 {
        bail!("L’appel d’outil s’est terminé avec {exit_code}");
    }
    let mut output = None;
    if temp_file.exists() {
        let contents =
            fs::read_to_string(temp_file).context("Échec de la récupération de la sortie de l’appel d’outil")?;
        if !contents.is_empty() {
            output = Some(contents);
        }
    };
    Ok(output)
}

pub fn is_builtin_tool(name: &str) -> bool {
    matches!(name, "fs_read" | "fs_write" | "fs_edit" | "fs_list")
}

fn schema(properties: Vec<(&str, &str, &str)>, required: &[&str]) -> JsonSchema {
    JsonSchema {
        type_value: Some("object".to_string()),
        description: None,
        properties: Some(
            properties
                .into_iter()
                .map(|(name, ty, description)| {
                    (
                        name.to_string(),
                        JsonSchema {
                            type_value: Some(ty.to_string()),
                            description: Some(description.to_string()),
                            properties: None,
                            items: None,
                            any_of: None,
                            enum_value: None,
                            default: None,
                            required: None,
                        },
                    )
                })
                .collect(),
        ),
        items: None,
        any_of: None,
        enum_value: None,
        default: None,
        required: Some(required.iter().map(|v| v.to_string()).collect()),
    }
}

pub fn builtin_declarations() -> Vec<FunctionDeclaration> {
    vec![
        FunctionDeclaration {
            name: "fs_read".to_string(),
            description: "Lire le contenu d’un fichier texte".to_string(),
            parameters: schema(vec![("path", "string", "Chemin du fichier à lire")], &["path"]),
            agent: false,
        },
        FunctionDeclaration {
            name: "fs_write".to_string(),
            description: "Écrire (créer ou remplacer) un fichier avec le contenu fourni".to_string(),
            parameters: schema(
                vec![
                    ("path", "string", "Chemin du fichier à écrire"),
                    ("content", "string", "Contenu complet du fichier"),
                ],
                &["path", "content"],
            ),
            agent: false,
        },
        FunctionDeclaration {
            name: "fs_edit".to_string(),
            description: "Remplacer un texte existant par un nouveau texte dans un fichier".to_string(),
            parameters: schema(
                vec![
                    ("path", "string", "Chemin du fichier à modifier"),
                    ("old", "string", "Texte existant à remplacer"),
                    ("new", "string", "Texte de remplacement"),
                ],
                &["path", "old", "new"],
            ),
            agent: false,
        },
        FunctionDeclaration {
            name: "fs_list".to_string(),
            description: "Lister les entrées d’un répertoire".to_string(),
            parameters: schema(
                vec![("path", "string", "Répertoire à lister (défaut : répertoire courant)")],
                &[],
            ),
            agent: false,
        },
    ]
}

fn arg_str<'a>(args: &'a Value, key: &str, tool: &str) -> Result<&'a str> {
    args.get(key)
        .and_then(|v| v.as_str())
        .ok_or_else(|| anyhow!("Argument manquant : '{key}' pour {tool}"))
}

fn eval_builtin_tool(config: &GlobalConfig, name: &str, args: &Value) -> Result<Value> {
    match name {
        "fs_read" => {
            let path = arg_str(args, "path", name)?;
            config.read().perm_guard_read(Path::new(path))?;
            let content = fs::read_to_string(path)
                .with_context(|| format!("Impossible de lire le fichier '{path}'"))?;
            let content: String = content.chars().take(100_000).collect();
            Ok(json!({"path": path, "content": content}))
        }
        "fs_write" => {
            let path = arg_str(args, "path", name)?;
            let content = arg_str(args, "content", name)?;
            config.read().perm_guard_write(Path::new(path))?;
            if let Some(parent) = Path::new(path).parent() {
                if !parent.as_os_str().is_empty() {
                    fs::create_dir_all(parent)?;
                }
            }
            fs::write(path, content)
                .with_context(|| format!("Impossible d’écrire le fichier '{path}'"))?;
            Ok(json!({"path": path, "written": content.len()}))
        }
        "fs_edit" => {
            let path = arg_str(args, "path", name)?;
            let old = args
                .get("old")
                .or_else(|| args.get("old_text"))
                .or_else(|| args.get("search"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Argument manquant : 'old' pour fs_edit"))?;
            let new = args
                .get("new")
                .or_else(|| args.get("new_text"))
                .or_else(|| args.get("replace"))
                .and_then(|v| v.as_str())
                .ok_or_else(|| anyhow!("Argument manquant : 'new' pour fs_edit"))?;
            config.read().perm_guard_write(Path::new(path))?;
            let content = fs::read_to_string(path)
                .with_context(|| format!("Impossible de lire le fichier '{path}'"))?;
            let count = content.matches(old).count();
            if count == 0 {
                bail!("Texte à remplacer introuvable dans '{path}'");
            }
            let updated = content.replace(old, new);
            fs::write(path, &updated)
                .with_context(|| format!("Impossible d’écrire le fichier '{path}'"))?;
            Ok(json!({"path": path, "replacements": count}))
        }
        "fs_list" => {
            let path = args.get("path").and_then(|v| v.as_str()).unwrap_or(".");
            config.read().perm_guard_read(Path::new(path))?;
            let mut entries: Vec<String> = vec![];
            for entry in fs::read_dir(path)
                .with_context(|| format!("Impossible de lister le répertoire '{path}'"))?
                .flatten()
            {
                let name = entry.file_name().to_string_lossy().to_string();
                let suffix = if entry.path().is_dir() { "/" } else { "" };
                entries.push(format!("{name}{suffix}"));
            }
            entries.sort();
            Ok(json!({"path": path, "entries": entries}))
        }
        _ => bail!("Outil intégré inconnu : {name}"),
    }
}

fn tool_is_write(name: &str) -> bool {
    let name = name.to_ascii_lowercase();
    [
        "write", "create", "mkdir", "edit", "move", "copy", "delete", "remove", "touch",
        "append", "save", "rename", "_rm", "_mv", "_cp",
    ]
    .iter()
    .any(|kw| name.contains(kw))
}

fn collect_tool_paths(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, val) in map {
                let key_lower = key.to_ascii_lowercase();
                let is_path_key = key_lower.contains("path")
                    || matches!(
                        key_lower.as_str(),
                        "file" | "filename" | "dir" | "directory" | "destination" | "dest"
                            | "target"
                    );
                if is_path_key {
                    match val {
                        Value::String(s) => out.push(s.clone()),
                        Value::Array(items) => {
                            for item in items {
                                if let Some(s) = item.as_str() {
                                    out.push(s.to_string());
                                }
                            }
                        }
                        _ => {}
                    }
                } else {
                    collect_tool_paths(val, out);
                }
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_tool_paths(item, out);
            }
        }
        _ => {}
    }
}

fn check_tool_perm(config: &GlobalConfig, tool_name: &str, args: &Value) -> Result<()> {
    let cfg = config.read();
    if cfg.perm_level() == "rwx-" {
        return Ok(());
    }
    let mut paths = vec![];
    collect_tool_paths(args, &mut paths);
    let write = tool_is_write(tool_name);
    for path in &paths {
        if path.is_empty() {
            continue;
        }
        if write {
            cfg.perm_guard_write(Path::new(path))?;
        } else {
            cfg.perm_guard_read(Path::new(path))?;
        }
    }
    Ok(())
}

#[cfg(windows)]
fn polyfill_cmd_name<T: AsRef<Path>>(cmd_name: &str, bin_dir: &[T]) -> String {
    let cmd_name = cmd_name.to_string();
    if let Ok(exts) = std::env::var("PATHEXT") {
        for name in exts.split(';').map(|ext| format!("{cmd_name}{ext}")) {
            for dir in bin_dir {
                let path = dir.as_ref().join(&name);
                if path.exists() {
                    return name.to_string();
                }
            }
        }
    }
    cmd_name
}

#[cfg(test)]
mod tests {
    use super::*;
    use parking_lot::RwLock;
    use std::sync::Arc;

    fn test_config(level: &str) -> GlobalConfig {
        let mut cfg = Config::default();
        cfg.perm_level = level.to_string();
        Arc::new(RwLock::new(cfg))
    }

    #[test]
    fn builtin_fs_tools_roundtrip() {
        let cfg = test_config("rwx-");
        let dir = std::env::temp_dir().join(format!("aichat-fs-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("code.rs");
        let path = file.to_string_lossy().to_string();

        let call = ToolCall::new("fs_write".into(), json!({"path": path, "content": "fn a() {}"}), None);
        let out = call.eval(&cfg).unwrap();
        assert_eq!(out["written"], 9);

        let call = ToolCall::new("fs_read".into(), json!({"path": path}), None);
        let out = call.eval(&cfg).unwrap();
        assert_eq!(out["content"], "fn a() {}");

        let call = ToolCall::new(
            "fs_edit".into(),
            json!({"path": path, "old": "a()", "new": "b()"}),
            None,
        );
        let out = call.eval(&cfg).unwrap();
        assert_eq!(out["replacements"], 1);

        let call = ToolCall::new(
            "fs_list".into(),
            json!({"path": dir.to_string_lossy().to_string()}),
            None,
        );
        let out = call.eval(&cfg).unwrap();
        assert_eq!(out["entries"], json!(["code.rs"]));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn perm_rw_blocks_write_outside_cwd() {
        let cfg = test_config("rw-");
        // Écriture hors répertoire courant : refusée.
        let args = json!({"path": "/etc/ecriture-interdite.rs", "content": "fn main() {}"});
        assert!(check_tool_perm(&cfg, "fs_write", &args).is_err());
        // Écriture dans le répertoire courant : autorisée.
        let args = json!({"path": "src/code_genere.rs", "content": "fn main() {}"});
        assert!(check_tool_perm(&cfg, "fs_write", &args).is_ok());
        // En lecture seule, même le répertoire courant refuse l’écriture.
        let cfg = test_config("r--");
        assert!(check_tool_perm(&cfg, "fs_write", &args).is_err());
        // Lecture hors répertoire courant en rw- : refusée.
        let args = json!({"path": "/etc/fichier.txt"});
        assert!(check_tool_perm(&cfg, "fs_cat", &args).is_err());
        // Accès complet : tout est autorisé.
        let cfg = test_config("rwx-");
        let args = json!({"path": "/etc/ecriture-interdite.rs", "content": "x"});
        assert!(check_tool_perm(&cfg, "fs_write", &args).is_ok());
    }
}
