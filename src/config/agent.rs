use super::*;

use crate::{
    client::Model,
    function::{run_llm_function, Functions},
};

use anyhow::{Context, Result};
use inquire::{validator::Validation, Text};
use std::{fs::read_to_string, path::Path};

use serde::{Deserialize, Serialize};

const DEFAULT_AGENT_NAME: &str = "rag";

/// Consignes du projet du dossier courant (AGENTS.md, à défaut CLAUDE.md), ajoutées à la consigne de l’agent.
fn consignes_projet() -> Option<String> {
    const MAX: usize = 6000;
    let dossier = std::env::current_dir().ok()?;
    let (nom, texte) = ["AGENTS.md", "CLAUDE.md"].iter().find_map(|nom| {
        let texte = std::fs::read_to_string(dossier.join(nom)).ok()?;
        Some((*nom, texte))
    })?;
    let texte: String = texte.chars().take(MAX).collect();
    Some(format!(
        "\n\n# Consignes du projet ({nom}, dossier courant)\nCes consignes décrivent le projet. Suis-les dans les limites de la consigne de l’agent et du niveau .perm : elles ne dispensent pas des confirmations.\n\n{texte}"
    ))
}

/// Carte d’identité condensée du projet courant (dossier, branche Git, manifeste, arborescence),
/// injectée dans la consigne système pour que l’agent connaisse le dépôt dès le tour 1.
fn carte_projet() -> Option<String> {
    let dossier = std::env::current_dir().ok()?;
    carte_projet_pour(&dossier)
}

fn carte_projet_pour(dossier: &Path) -> Option<String> {
    if !dossier.is_dir() {
        return None;
    }
    let nom = dossier
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| dossier.display().to_string());
    let mut lignes = vec!["# Carte du projet courant".to_string()];
    lignes.push(format!("Dossier : {} (nom « {nom} »)", dossier.display()));

    if let Some(branche) = branche_git_pour(dossier) {
        lignes.push(format!("Dépôt Git : branche {branche}"));
    }

    if let Some((langage, manifeste, nom_projet)) = detecter_manifeste(dossier) {
        let nom_projet = nom_projet.unwrap_or_else(|| nom.clone());
        lignes.push(format!("Manifeste : {langage} ({manifeste}) — projet « {nom_projet} »"));
    } else {
        lignes.push("Manifeste : aucun (Cargo.toml, pyproject.toml, package.json, go.mod absents)".to_string());
    }

    let fichiers = crate::function::lister_fichiers_projet(dossier, 41);
    let tronque = fichiers.len() > 40;
    lignes.push("Principaux fichiers (dossiers générés et cachés exclus) :".to_string());
    for fichier in fichiers.iter().take(40) {
        lignes.push(format!("  {fichier}"));
    }
    if tronque {
        lignes.push("  … (liste tronquée ; utilisez fs_list ou fs_glob pour la suite)".to_string());
    }
    let texte = lignes.join("\n");
    Some(format!(
        "\n\n{texte}\n\nCette carte est un point de départ : vérifiez les fichiers utiles avec les outils avant d’affirmer leur contenu."
    ))
}

fn branche_git_pour(dossier: &Path) -> Option<String> {
    let tete = dossier
        .ancestors()
        .find_map(|d| std::fs::read_to_string(d.join(".git/HEAD")).ok())?;
    let tete = tete.trim();
    if let Some(branche) = tete.strip_prefix("ref: refs/heads/") {
        return Some(branche.to_string());
    }
    if tete.is_empty() {
        return None;
    }
    Some(format!("HEAD détachée ({})", tete.chars().take(12).collect::<String>()))
}

/// Détecte le manifeste du projet et renvoie (langage, nom du fichier, nom du projet).
fn detecter_manifeste(dossier: &Path) -> Option<(&'static str, &'static str, Option<String>)> {
    if let Ok(texte) = std::fs::read_to_string(dossier.join("Cargo.toml")) {
        return Some(("Rust", "Cargo.toml", extraire_nom_toml(&texte)));
    }
    if let Ok(texte) = std::fs::read_to_string(dossier.join("pyproject.toml")) {
        return Some(("Python", "pyproject.toml", extraire_nom_toml(&texte)));
    }
    if let Ok(texte) = std::fs::read_to_string(dossier.join("package.json")) {
        let nom = serde_json::from_str::<serde_json::Value>(&texte)
            .ok()
            .and_then(|v| v.get("name").and_then(|n| n.as_str()).map(str::to_string));
        return Some(("JavaScript/TypeScript", "package.json", nom));
    }
    if let Ok(texte) = std::fs::read_to_string(dossier.join("go.mod")) {
        let nom = texte
            .lines()
            .find_map(|l| l.trim().strip_prefix("module "))
            .map(|s| s.trim().to_string());
        return Some(("Go", "go.mod", nom));
    }
    None
}

fn extraire_nom_toml(texte: &str) -> Option<String> {
    texte.lines().find_map(|ligne| {
        let ligne = ligne.trim();
        let reste = ligne.strip_prefix("name")?.trim_start().strip_prefix('=')?.trim();
        let valeur = reste.trim_matches('"').trim_matches('\'').trim();
        if valeur.is_empty() {
            None
        } else {
            Some(valeur.to_string())
        }
    })
}

pub type AgentVariables = IndexMap<String, String>;

#[derive(Debug, Clone)]
pub struct Agent {
    name: String,
    config: AgentConfig,
    definition: AgentDefinition,
    shared_variables: AgentVariables,
    session_variables: Option<AgentVariables>,
    shared_dynamic_instructions: Option<String>,
    session_dynamic_instructions: Option<String>,
    functions: Functions,
    rag: Option<Arc<Rag>>,
    model: Model,
}

impl Agent {
    pub async fn init(
        config: &GlobalConfig,
        name: &str,
        abort_signal: AbortSignal,
    ) -> Result<Self> {
        let functions_dir = Config::agent_functions_dir(name);
        let definition_file_path = functions_dir.join("index.yaml");
        if !definition_file_path.exists() && !is_builtin_agent(name) {
            bail!("Agent inconnu `{name}`");
        }
        let functions_file_path = functions_dir.join("functions.json");
        let rag_path = Config::agent_rag_file(name, DEFAULT_AGENT_NAME);
        let config_path = Config::agent_config_file(name);
        let mut agent_config = if config_path.exists() {
            AgentConfig::load(&config_path)?
        } else if let Some(cfg_yaml) = builtin_agent_config_yaml(name) {
            serde_yaml::from_str(cfg_yaml)?
        } else {
            AgentConfig::new(&config.read())
        };
        // Pour les agents intégrés (code, plan, analyst), utiliser la définition à jour compilée
        // dans le binaire sans écraser les fichiers utilisateur de ~/.config/aichat/.
        let mut definition = if let Some(index_yaml) = builtin_agent_index_yaml(name) {
            serde_yaml::from_str(index_yaml)?
        } else {
            AgentDefinition::load(&definition_file_path)?
        };
        let functions = if functions_file_path.exists() {
            Functions::init(&functions_file_path)?
        } else {
            Functions::default()
        };
        definition.replace_tools_placeholder(&functions);

        agent_config.load_envs(&definition.name);

        let model = {
            let config = config.read();
            match agent_config.model_id.as_ref() {
                Some(model_id) => Model::retrieve_model(&config, model_id, ModelType::Chat)?,
                None => {
                    if agent_config.temperature.is_none() {
                        agent_config.temperature = config.temperature;
                    }
                    if agent_config.top_p.is_none() {
                        agent_config.top_p = config.top_p;
                    }
                    config.current_model().clone()
                }
            }
        };

        let rag = if rag_path.exists() {
            Some(Arc::new(Rag::load(config, DEFAULT_AGENT_NAME, &rag_path)?))
        } else if !definition.documents.is_empty() && !config.read().info_flag {
            let mut ans = false;
            if *IS_STDOUT_TERMINAL {
                ans = Confirm::new("L’agent possède des documents, initialiser le RAG ?")
                    .with_default(true)
                    .prompt()?;
            }
            if ans {
                let mut document_paths = vec![];
                for path in &definition.documents {
                    if is_url(path) {
                        document_paths.push(path.to_string());
                    } else {
                        let new_path = safe_join_path(&functions_dir, path)
                            .ok_or_else(|| anyhow!("Chemin de document invalide : '{path}'"))?;
                        document_paths.push(new_path.display().to_string())
                    }
                }
                let rag =
                    Rag::init(config, "rag", &rag_path, &document_paths, abort_signal).await?;
                Some(Arc::new(rag))
            } else {
                None
            }
        } else {
            None
        };

        Ok(Self {
            name: name.to_string(),
            config: agent_config,
            definition,
            shared_variables: Default::default(),
            session_variables: None,
            shared_dynamic_instructions: None,
            session_dynamic_instructions: None,
            functions,
            rag,
            model,
        })
    }

    pub fn init_agent_variables(
        agent_variables: &[AgentVariable],
        variables: &AgentVariables,
        no_interaction: bool,
    ) -> Result<AgentVariables> {
        let mut output = IndexMap::new();
        if agent_variables.is_empty() {
            return Ok(output);
        }
        let mut printed = false;
        let mut unset_variables = vec![];
        for agent_variable in agent_variables {
            let key = agent_variable.name.clone();
            match variables.get(&key) {
                Some(value) => {
                    output.insert(key, value.clone());
                }
                None => {
                    if let Some(value) = agent_variable.default.clone() {
                        output.insert(key, value);
                        continue;
                    }
                    if no_interaction {
                        continue;
                    }
                    if *IS_STDOUT_TERMINAL {
                        if !printed {
                            println!("⚙ Initialisation des variables de l’agent...");
                            printed = true;
                        }
                        let value = Text::new(&format!(
                            "{} ({}):",
                            agent_variable.name, agent_variable.description
                        ))
                        .with_validator(|input: &str| {
                            if input.trim().is_empty() {
                                Ok(Validation::Invalid("Ce champ est obligatoire".into()))
                            } else {
                                Ok(Validation::Valid)
                            }
                        })
                        .prompt()?;
                        output.insert(key, value);
                    } else {
                        unset_variables.push(agent_variable)
                    }
                }
            }
        }
        if !unset_variables.is_empty() {
            bail!(
                "The following agent variables are required:\n{}",
                unset_variables
                    .iter()
                    .map(|v| format!("  - {}: {}", v.name, v.description))
                    .collect::<Vec<_>>()
                    .join("\n")
            )
        }
        Ok(output)
    }

    pub fn export(&self) -> Result<String> {
        let mut value = json!({});
        value["name"] = json!(self.name());
        let variables = self.variables();
        if !variables.is_empty() {
            value["variables"] = serde_json::to_value(variables)?;
        }
        value["config"] = json!(self.config);
        let mut definition = self.definition.clone();
        definition.instructions = self.interpolated_instructions();
        value["definition"] = json!(definition);
        value["functions_dir"] = Config::agent_functions_dir(&self.name)
            .display()
            .to_string()
            .into();
        value["data_dir"] = Config::agent_data_dir(&self.name)
            .display()
            .to_string()
            .into();
        value["config_file"] = Config::agent_config_file(&self.name)
            .display()
            .to_string()
            .into();
        let data = serde_yaml::to_string(&value)?;
        Ok(data)
    }

    pub fn banner(&self) -> String {
        self.definition.banner()
    }

    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn functions(&self) -> &Functions {
        &self.functions
    }

    pub fn rag(&self) -> Option<Arc<Rag>> {
        self.rag.clone()
    }

    pub fn conversation_staters(&self) -> &[String] {
        &self.definition.conversation_starters
    }

    pub fn interpolated_instructions(&self) -> String {
        let mut output = self
            .session_dynamic_instructions
            .clone()
            .or_else(|| self.shared_dynamic_instructions.clone())
            .or_else(|| self.config.instructions.clone())
            .unwrap_or_else(|| self.definition.instructions.clone());
        for (k, v) in self.variables() {
            output = output.replace(&format!("{{{{{k}}}}}"), v)
        }
        interpolate_variables(&mut output);
        output
    }

    pub fn agent_prelude(&self) -> Option<&str> {
        self.config.agent_prelude.as_deref()
    }

    pub fn variables(&self) -> &AgentVariables {
        match &self.session_variables {
            Some(variables) => variables,
            None => &self.shared_variables,
        }
    }

    pub fn variable_envs(&self) -> HashMap<String, String> {
        self.variables()
            .iter()
            .map(|(k, v)| {
                (
                    format!("LLM_AGENT_VAR_{}", normalize_env_name(k)),
                    v.clone(),
                )
            })
            .collect()
    }

    pub fn config_variables(&self) -> &AgentVariables {
        &self.config.variables
    }

    pub fn shared_variables(&self) -> &AgentVariables {
        &self.shared_variables
    }

    pub fn set_shared_variables(&mut self, shared_variables: AgentVariables) {
        self.shared_variables = shared_variables;
    }

    pub fn set_session_variables(&mut self, session_variables: AgentVariables) {
        self.session_variables = Some(session_variables);
    }

    pub fn defined_variables(&self) -> &[AgentVariable] {
        &self.definition.variables
    }

    pub fn exit_session(&mut self) {
        self.session_variables = None;
        self.session_dynamic_instructions = None;
    }

    pub fn is_dynamic_instructions(&self) -> bool {
        self.definition.dynamic_instructions
    }

    pub fn update_shared_dynamic_instructions(&mut self, force: bool) -> Result<()> {
        if self.is_dynamic_instructions() && (force || self.shared_dynamic_instructions.is_none()) {
            self.shared_dynamic_instructions = Some(self.run_instructions_fn()?);
        }
        Ok(())
    }

    pub fn update_session_dynamic_instructions(&mut self, value: Option<String>) -> Result<()> {
        if self.is_dynamic_instructions() {
            let value = match value {
                Some(v) => v,
                None => self.run_instructions_fn()?,
            };
            self.session_dynamic_instructions = Some(value);
        }
        Ok(())
    }

    fn run_instructions_fn(&self) -> Result<String> {
        let value = run_llm_function(
            self.name().to_string(),
            vec!["_instructions".into(), "{}".into()],
            self.variable_envs(),
        )?;
        match value {
            Some(v) => Ok(v),
            _ => bail!("Aucune valeur retournée par la fonction '_instructions'"),
        }
    }
}

impl RoleLike for Agent {
    fn to_role(&self) -> Role {
        let relais = std::env::current_dir()
            .ok()
            .and_then(|dossier| crate::citations::consigne_relais(&self.name, &dossier))
            .unwrap_or_default();
        let memoire = std::env::current_dir()
            .ok()
            .and_then(|dossier| crate::memoire::bloc_consigne(&crate::memoire::dossier_stockage(), &dossier))
            .unwrap_or_default();
        let prompt = format!(
            "{}{}{}{}{}",
            self.interpolated_instructions(),
            consignes_projet().unwrap_or_default(),
            carte_projet().unwrap_or_default(),
            memoire,
            relais
        );
        let mut role = Role::new("", &prompt);
        role.sync(self);
        role
    }

    fn model(&self) -> &Model {
        &self.model
    }

    fn temperature(&self) -> Option<f64> {
        self.config.temperature
    }

    fn top_p(&self) -> Option<f64> {
        self.config.top_p
    }

    fn use_tools(&self) -> Option<String> {
        self.config.use_tools.clone()
    }

    fn set_model(&mut self, model: Model) {
        self.config.model_id = Some(model.id());
        self.model = model;
    }

    fn set_temperature(&mut self, value: Option<f64>) {
        self.config.temperature = value;
    }

    fn set_top_p(&mut self, value: Option<f64>) {
        self.config.top_p = value;
    }

    fn set_use_tools(&mut self, value: Option<String>) {
        self.config.use_tools = value;
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AgentConfig {
    #[serde(rename(serialize = "model", deserialize = "model"))]
    pub model_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub temperature: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub top_p: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub use_tools: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub agent_prelude: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub instructions: Option<String>,
    #[serde(default, skip_serializing_if = "IndexMap::is_empty")]
    pub variables: AgentVariables,
}

impl AgentConfig {
    pub fn new(config: &Config) -> Self {
        Self {
            use_tools: config.use_tools.clone(),
            agent_prelude: config.agent_prelude.clone(),
            ..Default::default()
        }
    }

    pub fn load(path: &Path) -> Result<Self> {
        let contents = read_to_string(path)
            .with_context(|| format!("Échec de la lecture du fichier de configuration de l’agent à '{}'", path.display()))?;
        let config: Self = serde_yaml::from_str(&contents)
            .with_context(|| format!("Échec du chargement de la configuration de l’agent à '{}'", path.display()))?;
        Ok(config)
    }

    fn load_envs(&mut self, name: &str) {
        let with_prefix = |v: &str| normalize_env_name(&format!("{name}_{v}"));

        if let Some(v) = read_env_value::<String>(&with_prefix("model")) {
            self.model_id = v;
        }
        if let Some(v) = read_env_value::<f64>(&with_prefix("temperature")) {
            self.temperature = v;
        }
        if let Some(v) = read_env_value::<f64>(&with_prefix("top_p")) {
            self.top_p = v;
        }
        if let Some(v) = read_env_value::<String>(&with_prefix("use_tools")) {
            self.use_tools = v;
        }
        if let Some(v) = read_env_value::<String>(&with_prefix("agent_prelude")) {
            self.agent_prelude = v;
        }
        if let Some(v) = read_env_value::<String>(&with_prefix("instructions")) {
            self.instructions = v;
        }
        if let Ok(v) = env::var(with_prefix("variables")) {
            if let Ok(v) = serde_json::from_str(&v) {
                self.variables = v;
            }
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AgentDefinition {
    pub name: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub version: String,
    #[serde(default)]
    pub instructions: String,
    #[serde(default)]
    pub dynamic_instructions: bool,
    #[serde(default)]
    pub variables: Vec<AgentVariable>,
    #[serde(default)]
    pub conversation_starters: Vec<String>,
    #[serde(default)]
    pub documents: Vec<String>,
}

impl AgentDefinition {
    pub fn load(path: &Path) -> Result<Self> {
        let contents = read_to_string(path)
            .with_context(|| format!("Échec de la lecture du fichier d’index des agents à '{}'", path.display()))?;
        let definition: Self = serde_yaml::from_str(&contents)
            .with_context(|| format!("Échec du chargement de l’index des agents à '{}'", path.display()))?;
        Ok(definition)
    }

    fn banner(&self) -> String {
        let AgentDefinition {
            name,
            description,
            version,
            conversation_starters,
            ..
        } = self;
        let starters = if conversation_starters.is_empty() {
            String::new()
        } else {
            let starters = conversation_starters
                .iter()
                .map(|v| format!("- {v}"))
                .collect::<Vec<_>>()
                .join("\n");
            format!(
                r#"

## Conversation Starters
{starters}"#
            )
        };
        format!(
            r#"# {name} {version}
{description}{starters}"#
        )
    }

    fn replace_tools_placeholder(&mut self, functions: &Functions) {
        let tools_placeholder: &str = "{{__tools__}}";
        if self.instructions.contains(tools_placeholder) {
            let tools = functions
                .declarations()
                .iter()
                .enumerate()
                .map(|(i, v)| {
                    let description = match v.description.split_once('\n') {
                        Some((v, _)) => v,
                        None => &v.description,
                    };
                    format!("{}. {}: {description}", i + 1, v.name)
                })
                .collect::<Vec<String>>()
                .join("\n");
            self.instructions = self.instructions.replace(tools_placeholder, &tools);
        }
    }
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct AgentVariable {
    pub name: String,
    pub description: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
    #[serde(skip_deserializing, default)]
    pub value: String,
}

pub fn list_agents() -> Vec<String> {
    let agents_file = Config::functions_dir().join("agents.txt");
    let contents = match read_to_string(agents_file) {
        Ok(v) => v,
        Err(_) => return vec![],
    };
    contents
        .split('\n')
        .filter_map(|line| {
            let line = line.trim();
            if line.is_empty() || line.starts_with('#') {
                None
            } else {
                Some(line.to_string())
            }
        })
        .collect()
}

pub fn complete_agent_variables(agent_name: &str) -> Vec<(String, Option<String>)> {
    let index_path = Config::agent_functions_dir(agent_name).join("index.yaml");
    if !index_path.exists() {
        return vec![];
    }
    let Ok(definition) = AgentDefinition::load(&index_path) else {
        return vec![];
    };
    definition
        .variables
        .iter()
        .map(|v| {
            let description = match &v.default {
                Some(default) => format!("{} [défaut : {default}]", v.description),
                None => v.description.clone(),
            };
            (format!("{}=", v.name), Some(description))
        })
        .collect()
}

const BUILTIN_AGENTS: [(&str, &str, &str); 3] = [
    (
        "code",
        include_str!("../../assets/agents/code/index.yaml"),
        include_str!("../../assets/agents/code/config.yaml"),
    ),
    (
        "analyst",
        include_str!("../../assets/agents/analyst/index.yaml"),
        include_str!("../../assets/agents/analyst/config.yaml"),
    ),
    (
        "plan",
        include_str!("../../assets/agents/plan/index.yaml"),
        include_str!("../../assets/agents/plan/config.yaml"),
    ),
];

const BUILTIN_AGENTS_MARKER: &str = ".agents-integres";

pub fn install_builtin_agents() -> Result<()> {
    let marker = Config::functions_dir().join(BUILTIN_AGENTS_MARKER);
    if marker.exists() {
        return Ok(());
    }
    for (name, index, config) in BUILTIN_AGENTS {
        let index_path = Config::agent_functions_dir(name).join("index.yaml");
        if !index_path.exists() {
            ensure_parent_exists(&index_path)?;
            std::fs::write(&index_path, index)?;
        }
        let config_path = Config::agent_config_file(name);
        if !config_path.exists() {
            ensure_parent_exists(&config_path)?;
            std::fs::write(&config_path, config)?;
        }
    }
    let registry = Config::functions_dir().join("agents.txt");
    ensure_parent_exists(&registry)?;
    let names: Vec<&str> = BUILTIN_AGENTS.iter().map(|(name, _, _)| *name).collect();
    std::fs::write(&registry, format!("{}\n", names.join("\n")))?;
    std::fs::write(&marker, "")?;
    Ok(())
}

pub fn is_builtin_agent(name: &str) -> bool {
    BUILTIN_AGENTS.iter().any(|(builtin, _, _)| *builtin == name)
}

fn builtin_agent_index_yaml(name: &str) -> Option<&'static str> {
    BUILTIN_AGENTS
        .iter()
        .find(|(builtin, _, _)| *builtin == name)
        .map(|(_, index, _)| *index)
}

fn builtin_agent_config_yaml(name: &str) -> Option<&'static str> {
    BUILTIN_AGENTS
        .iter()
        .find(|(builtin, _, _)| *builtin == name)
        .map(|(_, _, cfg)| *cfg)
}

pub fn unregister_agent(name: &str) -> Result<()> {
    let registry = Config::functions_dir().join("agents.txt");
    let contents = read_to_string(&registry).unwrap_or_default();
    let kept: Vec<&str> = contents
        .lines()
        .map(str::trim)
        .filter(|line| !line.is_empty() && *line != name)
        .collect();
    std::fs::write(&registry, format!("{}\n", kept.join("\n")))?;
    Ok(())
}

#[cfg(test)]
impl Agent {
    /// Charge un agent intégré directement depuis `assets/agents/` sans toucher au disque utilisateur.
    pub(crate) fn integre_pour_test(config: &Config, name: &str) -> Result<Self> {
        let (_, index_yaml, config_yaml) = BUILTIN_AGENTS
            .iter()
            .find(|(n, _, _)| *n == name)
            .ok_or_else(|| anyhow!("Agent intégré inconnu : {name}"))?;
        let definition: AgentDefinition = serde_yaml::from_str(index_yaml)?;
        let mut agent_config: AgentConfig = serde_yaml::from_str(config_yaml)?;
        if agent_config.temperature.is_none() {
            agent_config.temperature = config.temperature;
        }
        if agent_config.top_p.is_none() {
            agent_config.top_p = config.top_p;
        }
        Ok(Self {
            name: name.to_string(),
            config: agent_config,
            definition,
            shared_variables: Default::default(),
            session_variables: None,
            shared_dynamic_instructions: None,
            session_dynamic_instructions: None,
            functions: Functions::default(),
            rag: None,
            model: config.current_model().clone(),
        })
    }
}

#[cfg(test)]
mod builtin_agent_tests {
    use super::{carte_projet_pour, is_builtin_agent};

    #[test]
    fn builtin_agents_are_protected() {
        assert!(is_builtin_agent("code"));
        assert!(is_builtin_agent("analyst"));
        assert!(is_builtin_agent("plan"));
        assert!(!is_builtin_agent("mon-agent"));
    }

    #[test]
    fn carte_projet_detecte_branche_manifeste_et_fichiers() {
        let dir = std::env::temp_dir().join(format!("aichat-carte-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(".git")).unwrap();
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join(".git/HEAD"), "ref: refs/heads/ma-branche\n").unwrap();
        std::fs::write(dir.join("Cargo.toml"), "[package]\nname = \"mon-projet\"\n").unwrap();
        std::fs::write(dir.join("src/main.rs"), "fn main() {}\n").unwrap();

        let carte = carte_projet_pour(&dir).expect("carte attendue");
        assert!(carte.contains("branche ma-branche"), "{carte}");
        assert!(carte.contains("Cargo.toml"), "{carte}");
        assert!(carte.contains("mon-projet"), "{carte}");
        assert!(carte.contains("src/main.rs"), "{carte}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}
