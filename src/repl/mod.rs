mod completer;
mod tui;
pub use tui::run_tui;

use crate::client::{call_chat_completions, call_chat_completions_streaming};
use crate::config::{
    macro_execute, AgentVariables, AssertState, Config, GlobalConfig, Input, LastMessage, Role,
    RoleLike, StateFlags,
};
use crate::utils::{
    abortable_run_with_spinner, dimmed_text, set_text,
    AbortSignal,
};

use anyhow::{anyhow, bail, Context, Result};
use fancy_regex::Regex;
use std::sync::LazyLock;

const CODEFILE_PROMPT: &str = "Tu es un générateur de fichiers de code. À partir de la description fournie, réponds uniquement avec, pour chaque fichier à créer (un seul si la description est simple, plusieurs si nécessaire, par exemple Cargo.toml et src/main.rs pour un projet Rust) : \
d’abord une ligne « FILE: <chemin relatif du fichier> », puis un seul bloc de code Markdown contenant tout le contenu du fichier. \
Répète ce motif pour chaque fichier. Aucun texte avant ni après, aucun commentaire d’explication hors du code.";

static REPL_COMMANDS: LazyLock<[ReplCommand; 41]> = LazyLock::new(|| {
    [
        ReplCommand::new(".help", "Afficher ce guide d’aide", AssertState::pass()),
        ReplCommand::new(".tools", "Lister les outils du rôle ou agent actif", AssertState::pass()),
        ReplCommand::new(".info", "Afficher les informations système", AssertState::pass()),
        ReplCommand::new(
            ".edit config",
            "Modifier le fichier de configuration",
            AssertState::False(StateFlags::AGENT),
        ),
        ReplCommand::new(".model", "Changer de modèle LLM", AssertState::pass()),
        ReplCommand::new(
            ".prompt",
            "Définir un rôle temporaire avec une consigne",
            AssertState::False(StateFlags::SESSION | StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".role",
            "Créer ou basculer vers un rôle",
            AssertState::False(StateFlags::SESSION | StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".info role",
            "Afficher les informations du rôle",
            AssertState::True(StateFlags::ROLE),
        ),
        ReplCommand::new(
            ".edit role",
            "Modifier le rôle actif",
            AssertState::TrueFalse(StateFlags::ROLE, StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".save role",
            "Enregistrer le rôle actif dans un fichier",
            AssertState::TrueFalse(
                StateFlags::ROLE,
                StateFlags::SESSION_EMPTY | StateFlags::SESSION,
            ),
        ),
        ReplCommand::new(
            ".exit role",
            "Quitter le rôle actif",
            AssertState::TrueFalse(StateFlags::ROLE, StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".session",
            "Démarrer ou basculer vers une session",
            AssertState::False(StateFlags::SESSION_EMPTY | StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".empty session",
            "Vider les messages de la session",
            AssertState::True(StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".compress session",
            "Compresser les messages de la session",
            AssertState::True(StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".info session",
            "Afficher les informations de la session",
            AssertState::True(StateFlags::SESSION_EMPTY | StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".edit session",
            "Modifier la session active",
            AssertState::True(StateFlags::SESSION_EMPTY | StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".save session",
            "Enregistrer la session active dans un fichier",
            AssertState::True(StateFlags::SESSION_EMPTY | StateFlags::SESSION),
        ),
        ReplCommand::new(
            ".exit session",
            "Quitter la session active",
            AssertState::True(StateFlags::SESSION_EMPTY | StateFlags::SESSION),
        ),
        ReplCommand::new(".agent", "Utiliser un agent", AssertState::bare()),
        ReplCommand::new(
            ".starter",
            "Utiliser une amorce de conversation",
            AssertState::True(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".edit agent-config",
            "Modifier le fichier de configuration de l’agent",
            AssertState::True(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".info agent",
            "Afficher les informations de l’agent",
            AssertState::True(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".exit agent",
            "Quitter l’agent",
            AssertState::True(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".rag",
            "Initialiser ou accéder à un RAG",
            AssertState::False(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".rags",
            "Choisir un RAG existant dans une liste",
            AssertState::False(StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".edit rag-docs",
            "Ajouter ou retirer des documents d’un RAG existant",
            AssertState::TrueFalse(StateFlags::RAG, StateFlags::AGENT),
        ),
        ReplCommand::new(
            ".rebuild rag",
            "Reconstruire le RAG après modification des documents",
            AssertState::True(StateFlags::RAG),
        ),
        ReplCommand::new(
            ".sources rag",
            "Afficher les sources citées dans la dernière requête",
            AssertState::True(StateFlags::RAG),
        ),
        ReplCommand::new(
            ".info rag",
            "Afficher les informations du RAG",
            AssertState::True(StateFlags::RAG),
        ),
        ReplCommand::new(
            ".exit rag",
            "Quitter le RAG",
            AssertState::TrueFalse(StateFlags::RAG, StateFlags::AGENT),
        ),
        ReplCommand::new(".macro", "Exécuter une macro", AssertState::pass()),
        ReplCommand::new(
            ".file",
            "Inclure des fichiers, dossiers, URL ou commandes",
            AssertState::pass(),
        ),
        ReplCommand::new(
            ".codefile",
            "Générer un fichier de code à partir d’une description et l’écrire dans le répertoire courant",
            AssertState::pass(),
        ),
        ReplCommand::new(
            ".continue",
            "Poursuivre la réponse précédente",
            AssertState::pass(),
        ),
        ReplCommand::new(
            ".regenerate",
            "Régénérer la dernière réponse",
            AssertState::pass(),
        ),
        ReplCommand::new(".copy", "Copier la dernière réponse", AssertState::pass()),
        ReplCommand::new(".set", "Modifier les réglages d’exécution", AssertState::pass()),
        ReplCommand::new(
            ".delete",
            "Supprimer des rôles, sessions, RAG ou agents",
            AssertState::pass(),
        ),
        ReplCommand::new(
            ".perm",
            "Afficher ou définir le niveau de permission d’aichat (r--, rw-, rwx-)",
            AssertState::pass(),
        ),
        ReplCommand::new(
            ".cd",
            "Changer le dossier de travail : .cd <chemin>",
            AssertState::pass(),
        ),
        ReplCommand::new(".exit", "Quitter AIChat", AssertState::pass()),
    ]
});
static COMMAND_RE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"^\s*(\.\S*)\s*").unwrap());
static MULTILINE_RE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?s)^\s*:::\s*(.*)\s*:::\s*$").unwrap());

#[derive(Debug, Clone)]
pub struct ReplCommand {
    name: &'static str,
    description: &'static str,
    state: AssertState,
}

impl ReplCommand {
    fn new(name: &'static str, desc: &'static str, state: AssertState) -> Self {
        Self {
            name,
            description: desc,
            state,
        }
    }

    fn is_valid(&self, flags: StateFlags) -> bool {
        self.state.assert(flags)
    }
}

pub async fn run_repl_command(
    config: &GlobalConfig,
    abort_signal: AbortSignal,
    mut line: &str,
) -> Result<bool> {
    if let Ok(Some(captures)) = MULTILINE_RE.captures(line) {
        if let Some(text_match) = captures.get(1) {
            line = text_match.as_str();
        }
    }
    match parse_command(line) {
        Some((cmd, args)) => match cmd {
            ".help" => match args {
                Some("role") => dump_role_help(config),
                _ => dump_repl_help(config),
            },
            ".tools" => println!("{}", tools_help(config)),
            ".info" => match args {
                Some("role") => {
                    let info = config.read().role_info()?;
                    print!("{info}");
                }
                Some("session") => {
                    let info = config.read().session_info()?;
                    print!("{info}");
                }
                Some("rag") => {
                    let info = config.read().rag_info()?;
                    print!("{info}");
                }
                Some("agent") => {
                    let info = config.read().agent_info()?;
                    print!("{info}");
                }
                Some(_) => unknown_command()?,
                None => {
                    let output = config.read().sysinfo()?;
                    print!("{output}");
                }
            },
            ".model" => match args {
                Some(name) => {
                    config.write().set_model(name)?;
                }
                None => {
                    if config.read().macro_flag {
                        println!("Utilisation : .model <nom>");
                    } else {
                        config.write().select_model()?;
                    }
                }
            },
            ".perm" => match args {
                None => println!("{}", config.read().perm_info()),
                Some(value) => {
                    config.write().set_perm_level(value.trim())?;
                    println!("{}", config.read().perm_info());
                }
            },
            ".prompt" => match args {
                Some(text) => {
                    config.write().use_prompt(text)?;
                }
                None => println!("Utilisation : .prompt <texte>..."),
            },
            ".role" => match args {
                Some(args) => match args.split_once(['\n', ' ']) {
                    Some((name, text)) => {
                        let role = config.read().retrieve_role(name.trim())?;
                        let input = Input::from_str(config, text, Some(role));
                        ask(config, abort_signal.clone(), input, false, true).await?;
                    }
                    None => {
                        let name = args;
                        if !Config::has_role(name) {
                            config.write().new_role(name)?;
                        }
                        config.write().use_role(name)?;
                    }
                },
                None => {
                    if config.read().macro_flag {
                        println!(
                            r#"Utilisation :
    .role <nom>                     # Si le rôle existe, bascule vers lui ; sinon, en crée un nouveau
    .role <nom> [texte]...          # Bascule temporairement vers le rôle, envoie le texte, puis revient"#
                        )
                    } else {
                        config.write().select_role()?;
                    }
                }
            },
            ".session" => {
                config.write().use_session(args)?;
                Config::maybe_autoname_session(config.clone());
            }
            ".rag" => match args {
                Some(name) => {
                    Config::use_rag(config, Some(name), abort_signal.clone()).await?;
                }
                None => {
                    if config.read().macro_flag {
                        Config::use_rag(config, None, abort_signal.clone()).await?;
                    } else {
                        Config::select_rag(config, abort_signal.clone(), true).await?;
                    }
                }
            },
            ".rags" => match args {
                Some(name) => {
                    Config::use_rag(config, Some(name), abort_signal.clone()).await?;
                }
                None => {
                    if config.read().macro_flag {
                        println!("Usage: .rags [<nom>]");
                    } else {
                        Config::select_rag(config, abort_signal.clone(), false).await?;
                    }
                }
            },
            ".agent" => match split_first_arg(args) {
                Some(("new", spec)) => {
                    if config.read().macro_flag {
                        println!("Utilisation : .agent new (création interactive indisponible dans une macro)");
                    } else {
                        let chosen = config.read().create_agent(spec)?;
                        if let Some(name) = chosen {
                            Config::use_agent(config, &name, None, abort_signal.clone()).await?;
                        }
                    }
                }
                Some((agent_name, args)) => {
                    let (new_args, _) = split_args_text(args.unwrap_or_default(), cfg!(windows));
                    let (session_name, variable_pairs) = match new_args.first() {
                        Some(name) if name.contains('=') => (None, new_args.as_slice()),
                        Some(name) => (Some(name.as_str()), &new_args[1..]),
                        None => (None, &[] as &[String]),
                    };
                    let variables: AgentVariables = variable_pairs
                        .iter()
                        .filter_map(|v| v.split_once('='))
                        .map(|(key, value)| (key.to_string(), value.to_string()))
                        .collect();
                    if variables.len() != variable_pairs.len() {
                        bail!("Certaines valeurs de variables ne sont pas des paires clé=valeur");
                    }
                    if !variables.is_empty() {
                        config.write().agent_variables = Some(variables);
                    }
                    let ret =
                        Config::use_agent(config, agent_name, session_name, abort_signal.clone())
                            .await;
                    config.write().agent_variables = None;
                    ret?;
                }
                None => {
                    if config.read().macro_flag {
                        println!(r#"Utilisation : .agent <nom-agent> [nom-session] [clé=valeur]..."#)
                    } else {
                        let chosen = config.read().prompt_agent_choice()?;
                        if let Some(name) = chosen {
                            Config::use_agent(config, &name, None, abort_signal.clone()).await?;
                        }
                    }
                }
            },
            ".starter" => match args {
                Some(id) => {
                    let mut text = None;
                    if let Some(agent) = config.read().agent.as_ref() {
                        for (i, value) in agent.conversation_staters().iter().enumerate() {
                            if (i + 1).to_string() == id {
                                text = Some(value.clone());
                            }
                        }
                    }
                    match text {
                        Some(text) => {
                            println!("{}", dimmed_text(&format!(">> {text}")));
                            let input = Input::from_str(config, &text, None);
                            ask(config, abort_signal.clone(), input, true, true).await?;
                        }
                        None => {
                            bail!("Valeur d’amorce invalide");
                        }
                    }
                }
                None => {
                    let banner = config.read().agent_banner()?;
                    config.read().print_markdown(&banner)?;
                }
            },
            ".save" => match split_first_arg(args) {
                Some(("role", name)) => {
                    config.write().save_role(name)?;
                }
                Some(("session", name)) => {
                    config.write().save_session(name)?;
                }
                _ => {
                    println!(r#"Utilisation : .save <role|session> [nom]"#)
                }
            },
            ".edit" => {
                if config.read().macro_flag {
                    bail!("Impossible d’effectuer cette opération depuis une macro")
                }
                match args {
                    Some("config") => {
                        config.read().edit_config()?;
                    }
                    Some("role") => {
                        config.write().edit_role()?;
                    }
                    Some("session") => {
                        config.write().edit_session()?;
                    }
                    Some("rag-docs") => {
                        Config::edit_rag_docs(config, abort_signal.clone()).await?;
                    }
                    Some("agent-config") => {
                        config.write().edit_agent_config()?;
                    }
                    _ => {
                        println!(r#"Utilisation : .edit <config|role|session|rag-docs|agent-config>"#)
                    }
                }
            }
            ".compress" => match args {
                Some("session") => {
                    abortable_run_with_spinner(
                        Config::compress_session(config),
                        "Compression",
                        abort_signal.clone(),
                    )
                    .await?;
                    println!("✓ Session compressée avec succès.");
                }
                _ => {
                    println!(r#"Utilisation : .compress session"#)
                }
            },
            ".empty" => match args {
                Some("session") => {
                    config.write().empty_session()?;
                }
                _ => {
                    println!(r#"Utilisation : .empty session"#)
                }
            },
            ".rebuild" => match args {
                Some("rag") => {
                    Config::rebuild_rag(config, abort_signal.clone()).await?;
                }
                _ => {
                    println!(r#"Utilisation : .rebuild rag"#)
                }
            },
            ".sources" => match args {
                Some("rag") => {
                    let output = Config::rag_sources(config)?;
                    println!("{output}");
                }
                _ => {
                    println!(r#"Utilisation : .sources rag"#)
                }
            },
            ".macro" => match split_first_arg(args) {
                Some((name, extra)) => {
                    if !Config::has_macro(name) && extra.is_none() {
                        config.write().new_macro(name)?;
                    } else {
                        macro_execute(config, name, extra, abort_signal.clone()).await?;
                    }
                }
                None => println!("Utilisation : .macro <nom> <texte>..."),
            },
            ".file" => match args {
                Some(args) => {
                    let (files, text) = split_args_text(args, cfg!(windows));
                    let input = Input::from_files_with_spinner(
                        config,
                        text,
                        files,
                        None,
                        abort_signal.clone(),
                    )
                    .await?;
                    ask(config, abort_signal.clone(), input, true, true).await?;
                }
                None => println!(
                    r#"Utilisation : .file <fichier|dossier|url|cmd|chargeur:ressource|%%>... [-- <texte>...]

.file /tmp/file.txt
.file src/ Cargo.toml -- analyze
.file https://example.com/file.txt -- résumer
.file https://example.com/image.png -- reconnaître le texte
.file `git diff` -- Générer un message de commit git
.file jina:https://example.com
.file %% -- traduire la dernière réponse en anglais"#
                ),
            },
            ".codefile" => match args {
                Some(description) if !description.trim().is_empty() => {
                    println!("{}", codefile_generate(config, description, abort_signal.clone()).await?);
                }
                _ => println!("Utilisation : .codefile <description du code à générer>"),
            },
            ".continue" => {
                let LastMessage {
                    mut input, output, ..
                } = match config
                    .read()
                    .last_message
                    .as_ref()
                    .filter(|v| v.continuous && !v.output.is_empty())
                    .cloned()
                {
                    Some(v) => v,
                    None => bail!("Impossible de poursuivre la réponse"),
                };
                input.set_continue_output(&output);
                ask(config, abort_signal.clone(), input, true, true).await?;
            }
            ".regenerate" => {
                let LastMessage { mut input, .. } = match config
                    .read()
                    .last_message
                    .as_ref()
                    .filter(|v| v.continuous)
                    .cloned()
                {
                    Some(v) => v,
                    None => bail!("Impossible de régénérer la réponse"),
                };
                input.set_regenerate();
                ask(config, abort_signal.clone(), input, true, true).await?;
            }
            ".set" => match args {
                Some(args) => {
                    Config::update(config, args)?;
                }
                _ => {
                    println!("Utilisation : .set <clé> <valeur>...")
                }
            },
            ".delete" => match args {
                Some(args) => {
                    Config::delete(config, args)?;
                }
                _ => {
                    println!("Utilisation : .delete <role|session|rag|macro|agent-data>")
                }
            },
            ".copy" => {
                let output = match config
                    .read()
                    .last_message
                    .as_ref()
                    .filter(|v| !v.output.is_empty())
                    .map(|v| v.output.clone())
                {
                    Some(v) => v,
                    None => bail!("Aucune réponse de chat à copier"),
                };
                set_text(&output).context("Échec de la copie de la dernière réponse")?;
            }
            ".exit" => match args {
                Some("role") => {
                    config.write().exit_role()?;
                }
                Some("session") => {
                    if config.read().agent.is_some() {
                        config.write().exit_agent_session()?;
                    } else {
                        config.write().exit_session()?;
                    }
                }
                Some("rag") => {
                    config.write().exit_rag()?;
                }
                Some("agent") => {
                    config.write().exit_agent()?;
                }
                Some(_) => unknown_command()?,
                None => {
                    return Ok(true);
                }
            },
            ".clear" => match args {
                Some("messages") => {
                    bail!("Utilisez plutôt '.empty session'");
                }
                _ => unknown_command()?,
            },
            _ => unknown_command()?,
        },
        None => {
            let input = Input::from_str(config, line, None);
            ask(config, abort_signal.clone(), input, true, true).await?;
        }
    }

    if !config.read().macro_flag {
        println!();
    }

    Ok(false)
}

async fn ask(
    config: &GlobalConfig,
    abort_signal: AbortSignal,
    mut input: Input,
    with_embeddings: bool,
    print: bool,
) -> Result<Vec<String>> {
    if input.is_empty() {
        return Ok(vec![]);
    }
    if with_embeddings {
        input.use_embeddings(abort_signal.clone()).await?;
    }
    while config.read().is_compressing_session() {
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }

    let mut files = vec![];
    for _ in 0..16 {
        let client = input.create_client()?;
        config.write().before_chat_completion(&input)?;
        let (output, tool_results) = if print && input.stream() {
            call_chat_completions_streaming(&input, client.as_ref(), abort_signal.clone()).await?
        } else {
            call_chat_completions(&input, print, false, client.as_ref(), abort_signal.clone()).await?
        };
        config
            .write()
            .after_chat_completion(&input, &output, &tool_results)?;
        if tool_results.is_empty() {
            Config::maybe_autoname_session(config.clone());
            Config::maybe_compress_session(config.clone());
            return Ok(files);
        }
        for result in &tool_results {
            if matches!(result.call.name.as_str(), "fs_write" | "fs_edit") {
                if let Some(path) = result.output.get("path").and_then(|path| path.as_str()) {
                    files.push(format!("✓ Fichier modifié : {path}"));
                }
            }
        }
        input = input.merge_tool_results(output, tool_results);
    }
    bail!("Limite de 16 tours d’appels d’outils atteinte pour cette demande.")
}

fn tools_help(config: &GlobalConfig) -> String {
    let cfg = config.read();
    let Some(tools) = cfg.select_functions(&cfg.extract_role()) else {
        return "Aucun outil configuré pour le rôle ou l’agent actif.".into();
    };
    let mut list = format!("Outils configurés (.perm {}) :", cfg.perm_level());
    for tool in tools {
        list.push_str(&format!("\n- {} : {}", tool.name, tool.description));
    }
    list
}

fn parse_codefile_responses(text: &str) -> Vec<(String, String)> {
    let mut entries: Vec<(String, String)> = vec![];
    let mut current_path: Option<String> = None;
    let mut in_code = false;
    let mut code_lines: Vec<&str> = vec![];

    let flush = |entries: &mut Vec<(String, String)>,
                 current_path: &mut Option<String>,
                 code_lines: &mut Vec<&str>| {
        if let (Some(path), lines) = (current_path.take(), std::mem::take(code_lines)) {
            let code = lines.join("\n").trim().to_string();
            if !path.is_empty() && !code.is_empty() {
                entries.push((path, format!("{code}\n")));
            }
        }
    };

    for line in text.lines() {
        let trimmed = line.trim();
        if !in_code {
            if let Some(path) = trimmed.strip_prefix("FILE:") {
                flush(&mut entries, &mut current_path, &mut code_lines);
                let path = path
                    .trim()
                    .trim_matches(|c| c == '`' || c == '"' || c == '\'')
                    .trim()
                    .to_string();
                if !path.is_empty() {
                    current_path = Some(path);
                }
            } else if trimmed.starts_with("```") && current_path.is_some() {
                in_code = true;
            }
        } else if trimmed.starts_with("```") {
            in_code = false;
            flush(&mut entries, &mut current_path, &mut code_lines);
        } else {
            code_lines.push(line);
        }
    }
    flush(&mut entries, &mut current_path, &mut code_lines);
    entries
}

async fn codefile_generate(config: &GlobalConfig, description: &str, abort_signal: AbortSignal) -> Result<String> {
    let mut role = Role::new("%codefile%", CODEFILE_PROMPT);
    role.set_model(config.read().current_model().clone());
    let input = Input::from_str(config, description, Some(role));
    let client = input.create_client()?;
    let response = abortable_run_with_spinner(client.chat_completions(input), "Génération des fichiers", abort_signal).await?;
    let text = crate::utils::strip_think_tag(&response.text);
    let reasoning = response.text[..response.text.len() - text.len()].trim();
    let mut report = vec![];
    if !reasoning.is_empty() {
        report.push(reasoning.to_string());
    }
    let entries = parse_codefile_responses(&text);
    if entries.is_empty() {
        bail!(
            "Réponse inexploitable : aucun « FILE: <chemin> » suivi d’un bloc de code dans la réponse du modèle"
        );
    }
    // Contrôle .perm sur tous les fichiers avant toute écriture.
    for (path, _) in &entries {
        config.read().perm_guard_write(std::path::Path::new(path))?;
    }
    for (path, code) in &entries {
        let path_buf = std::path::PathBuf::from(path);
        if let Some(parent) = path_buf.parent() {
            if !parent.as_os_str().is_empty() {
                std::fs::create_dir_all(parent)?;
            }
        }
        std::fs::write(&path_buf, code)
            .map_err(|err| anyhow!("Impossible d’écrire le fichier '{path}' : {err}"))?;
        report.push(format!("✓ Fichier écrit : {path} ({} octets)", code.len()));
    }
    if entries.len() > 1 {
        report.push(format!("✓ {} fichiers écrits.", entries.len()));
    }
    Ok(report.join("\n"))
}

fn unknown_command() -> Result<()> {
    bail!(r#"Commande inconnue. Tapez ".help" pour plus d’aide."#);
}

fn active_role(config: &GlobalConfig) -> Option<(String, String)> {
    let cfg = config.read();
    if let Some(role) = &cfg.role {
        return Some((role.name().to_string(), role.export()));
    }
    if let Some(session) = &cfg.session {
        if let Some(name) = session.role_name() {
            let role = session.to_role();
            return Some((name.to_string(), role.export()));
        }
    }
    None
}

fn available_command_names(config: &GlobalConfig) -> Vec<&'static str> {
    let state = config.read().state();
    REPL_COMMANDS
        .iter()
        .filter(|cmd| cmd.is_valid(state))
        .map(|cmd| cmd.name)
        .collect()
}

fn dump_role_help_text(config: &GlobalConfig) -> String {
    let Some((name, prompt)) = active_role(config) else {
        return "Aucun rôle actif.\nPour en choisir un : .role (liste sélectionnable), .role <nom>, ou .prompt <consigne temporaire>.".to_string();
    };
    let model = config.read().current_model().id().to_string();
    let specific = match name.as_str() {
        "%code%" => "Réponses en code uniquement, sans explications ni commentaires. Pour écrire le code dans des fichiers : .codefile \"<description>\" (crée aussi les dossiers parents), ou passez au rôle %functions% pour laisser le modèle utiliser fs_write.",
        "%shell%" => "Réponses limitées à une seule commande shell, sans description. Pour exécuter une commande générée en langage naturel, utilisez plutôt aichat -e \"<tâche>\" dans un terminal.",
        "%explain-shell%" => "Explique brièvement une commande shell ; utilisé par le mode -e (choix « décrire »).",
        "%functions%" => "Outillage intégré actif : le modèle peut utiliser fs_read, fs_write, fs_edit et fs_list pour lire et écrire des fichiers dans le périmètre autorisé par .perm. Demandez-lui par exemple : « crée un fichier calc.py qui… ».",
        "%create-title%" => "Rôle interne : génère le titre court des sessions nommées automatiquement.",
        "%create-prompt%" => "Aide à créer et optimiser des prompts (cadre CO-STAR) : décrivez l’objectif, le rôle produit le prompt.",
        _ => "Ce rôle personnalise les réponses du modèle selon la consigne ci-dessous.",
    };
    let prompt_excerpt: String = prompt.chars().take(600).collect();
    format!(
        "Rôle actif : {name}\nModèle : {model}\n\nCe que ce rôle permet :\n{specific}\n\nConsigne du rôle :\n{prompt_excerpt}\n\nActions utiles maintenant :\n- Décrivez votre tâche en langage naturel.\n- .codefile \"<description>\" : génère un ou plusieurs fichiers dans le répertoire courant.\n- .file <fichiers...> : joint des fichiers existants au prochain prompt (ne crée rien ; pour une commande comme mkdir, utilisez les backticks : .file `mkdir -p dossier`).\n- {}\n\nCommandes disponibles dans cet état : {}",
        config.read().perm_info(),
        available_command_names(config).join(", "),
    )
}

fn dump_role_help(config: &GlobalConfig) {
    println!("{}", dump_role_help_text(config));
}

fn dump_repl_help_text(config: &GlobalConfig) -> String {
    let mut context: Vec<String> = vec![];
    if let Some((name, _)) = active_role(config) {
        context.push(format!("rôle {name} (.help role pour les explications)"));
    }
    let cfg = config.read();
    if let Some(agent) = &cfg.agent {
        context.push(format!("agent {}", agent.name()));
    }
    if cfg.session.is_some() {
        context.push("session ouverte".to_string());
    }
    if let Some(rag) = &cfg.rag {
        context.push(format!("RAG {}", rag.name()));
    }
    context.push(format!("niveau .perm {}", cfg.perm_level()));
    drop(cfg);
    let available = available_command_names(config);
    let head = REPL_COMMANDS
        .iter()
        .map(|cmd| format!("{:<24} {}", cmd.name, cmd.description))
        .collect::<Vec<String>>()
        .join("\n");
    format!(
        "État actuel : {}\nCommandes disponibles maintenant : {}\n\n{head}\n\nTapez ::: pour démarrer l’édition multi-lignes, tapez ::: pour la terminer.\nAppuyez sur Ctrl+C pour annuler la réponse, Ctrl+D pour quitter le REPL.\nTapez .help role pour une aide adaptée au rôle actif.",
        context.join(", "),
        available.join(", "),
    )
}

fn dump_repl_help(config: &GlobalConfig) {
    println!("{}", dump_repl_help_text(config));
}

fn parse_command(line: &str) -> Option<(&str, Option<&str>)> {
    match COMMAND_RE.captures(line) {
        Ok(Some(captures)) => {
            let cmd = captures.get(1)?.as_str();
            let args = line[captures[0].len()..].trim();
            let args = if args.is_empty() { None } else { Some(args) };
            Some((cmd, args))
        }
        _ => None,
    }
}

fn split_first_arg(args: Option<&str>) -> Option<(&str, Option<&str>)> {
    args.map(|v| match v.split_once(' ') {
        Some((subcmd, args)) => (subcmd, Some(args.trim())),
        None => (v, None),
    })
}

pub fn split_args_text(line: &str, is_win: bool) -> (Vec<String>, &str) {
    let mut words = Vec::new();
    let mut word = String::new();
    let mut unbalance: Option<char> = None;
    let mut prev_char: Option<char> = None;
    let mut text_starts_at = None;
    let unquote_word = |word: &str| {
        if ((word.starts_with('"') && word.ends_with('"'))
            || (word.starts_with('\'') && word.ends_with('\'')))
            && word.len() >= 2
        {
            word[1..word.len() - 1].to_string()
        } else {
            word.to_string()
        }
    };
    let chars: Vec<char> = line.chars().collect();

    for (i, char) in chars.iter().cloned().enumerate() {
        match unbalance {
            Some(ub_char) if ub_char == char => {
                word.push(char);
                unbalance = None;
            }
            Some(_) => {
                word.push(char);
            }
            None => match char {
                ' ' | '\t' | '\r' | '\n' => {
                    if char == '\r' && chars.get(i + 1) == Some(&'\n') {
                        continue;
                    }
                    if let Some('\\') = prev_char.filter(|_| !is_win) {
                        word.push(char);
                    } else if !word.is_empty() {
                        if word == "--" {
                            word.clear();
                            text_starts_at = Some(i + 1);
                            break;
                        }
                        words.push(unquote_word(&word));
                        word.clear();
                    }
                }
                '\'' | '"' | '`' => {
                    word.push(char);
                    unbalance = Some(char);
                }
                '\\' => {
                    if is_win || prev_char.map(|c| c == '\\').unwrap_or_default() {
                        word.push(char);
                    }
                }
                _ => {
                    word.push(char);
                }
            },
        }
        prev_char = Some(char);
    }

    if !word.is_empty() && word != "--" {
        words.push(unquote_word(&word));
    }
    let text = match text_starts_at {
        Some(start) => &line[start..],
        None => "",
    };

    (words, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_process_command_line() {
        assert_eq!(parse_command(" ."), Some((".", None)));
        assert_eq!(parse_command(" .role"), Some((".role", None)));
        assert_eq!(parse_command(" .role  "), Some((".role", None)));
        assert_eq!(
            parse_command(" .set dry_run true"),
            Some((".set", Some("dry_run true")))
        );
        assert_eq!(
            parse_command(" .set dry_run true  "),
            Some((".set", Some("dry_run true")))
        );
        assert_eq!(
            parse_command(".prompt \nabc\n"),
            Some((".prompt", Some("abc")))
        );
    }

     #[test]
    fn test_parse_codefile_responses() {
        let text = "FILE: src/main.rs\n```rust\nfn main() {}\n```";
        assert_eq!(
            parse_codefile_responses(text),
            vec![("src/main.rs".to_string(), "fn main() {}\n".to_string())]
        );
        let multi = "FILE: Cargo.toml\n```toml\n[package]\nname = \"calc\"\n```\nFILE: src/main.rs\n```rust\nfn main() {}\n```";
        assert_eq!(
            parse_codefile_responses(multi),
            vec![
                (
                    "Cargo.toml".to_string(),
                    "[package]\nname = \"calc\"\n".to_string()
                ),
                ("src/main.rs".to_string(), "fn main() {}\n".to_string()),
            ]
        );
        assert!(parse_codefile_responses("pas de fichier ici").is_empty());
        assert!(parse_codefile_responses("FILE: a.rs\nsans bloc de code").is_empty());
    }

    #[test]
    fn test_split_args_text() {
        assert_eq!(split_args_text("", false), (vec![], ""));
        assert_eq!(
            split_args_text("file.txt", false),
            (vec!["file.txt".into()], "")
        );
        assert_eq!(
            split_args_text("file.txt --", false),
            (vec!["file.txt".into()], "")
        );
        assert_eq!(
            split_args_text("file.txt -- hello", false),
            (vec!["file.txt".into()], "hello")
        );
        assert_eq!(
            split_args_text("file.txt -- \thello", false),
            (vec!["file.txt".into()], "\thello")
        );
        assert_eq!(
            split_args_text("file.txt --\nhello", false),
            (vec!["file.txt".into()], "hello")
        );
        assert_eq!(
            split_args_text("file.txt --\r\nhello", false),
            (vec!["file.txt".into()], "hello")
        );
        assert_eq!(
            split_args_text("file.txt --\rhello", false),
            (vec!["file.txt".into()], "hello")
        );
        assert_eq!(
            split_args_text(r#"file1.txt 'file2.txt' "file3.txt""#, false),
            (
                vec!["file1.txt".into(), "file2.txt".into(), "file3.txt".into()],
                ""
            )
        );
        assert_eq!(
            split_args_text(r#"./file1.txt 'file1 - Copy.txt' file\ 2.txt"#, false),
            (
                vec![
                    "./file1.txt".into(),
                    "file1 - Copy.txt".into(),
                    "file 2.txt".into()
                ],
                ""
            )
        );
        assert_eq!(
            split_args_text(r#".\file.txt C:\dir\file.txt"#, true),
            (vec![".\\file.txt".into(), "C:\\dir\\file.txt".into()], "")
        );
    }
}
