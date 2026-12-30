use anyhow::{Context, Result};
use clap::Parser;
use is_terminal::IsTerminal;
use std::io::{stdin, Read};

#[derive(Parser, Debug)]
#[command(
    author,
    version,
    about,
    long_about = None,
    disable_help_flag = true,
    disable_version_flag = true,
    help_template = "{about-with-newline}\nUtilisation : {usage}\n\nArguments :\n{positionals}\n\nOptions :\n{options}\n"
)]
pub struct Cli {
    /// Afficher l’aide
    #[clap(short = 'h', long, action = clap::ArgAction::Help)]
    help: Option<bool>,
    /// Afficher la version
    #[clap(short = 'V', long, action = clap::ArgAction::Version)]
    version: Option<bool>,
    /// Sélectionner un modèle LLM
    #[clap(short, long)]
    pub model: Option<String>,
    /// Utiliser la consigne système
    #[clap(long)]
    pub prompt: Option<String>,
    /// Sélectionner un rôle
    #[clap(short, long)]
    pub role: Option<String>,
    /// Démarrer ou rejoindre une session
    #[clap(short = 's', long)]
    pub session: Option<Option<String>>,
    /// Garantir que la session est vide
    #[clap(long)]
    pub empty_session: bool,
    /// Garantir que la nouvelle conversation est enregistrée dans la session
    #[clap(long)]
    pub save_session: bool,
    /// Démarrer un agent
    #[clap(short = 'a', long)]
    pub agent: Option<String>,
    /// Définir les variables de l’agent
    #[clap(long, value_names = ["NAME", "VALUE"], num_args = 2)]
    pub agent_variable: Vec<String>,
    /// Démarrer un RAG
    #[clap(long)]
    pub rag: Option<String>,
    /// Reconstruire le RAG pour synchroniser les changements de documents
    #[clap(long)]
    pub rebuild_rag: bool,
    /// Exécuter une macro
    #[clap(long = "macro", value_name = "MACRO")]
    pub macro_name: Option<String>,
    /// Servir l’API LLM et l’application web
    #[clap(long, value_name = "ADDRESS")]
    pub serve: Option<Option<String>>,
    /// Exécuter des commandes en langage naturel
    #[clap(short = 'e', long)]
    pub execute: bool,
    /// N’afficher que le code
    #[clap(short = 'c', long)]
    pub code: bool,
    /// Inclure des fichiers, dossiers ou URL
    #[clap(short = 'f', long, value_name = "FILE")]
    pub file: Vec<String>,
    /// Désactiver le mode flux
    #[clap(short = 'S', long)]
    pub no_stream: bool,
    /// Afficher le message sans l’envoyer
    #[clap(long)]
    pub dry_run: bool,
    /// Afficher les informations
    #[clap(long)]
    pub info: bool,
    /// Synchroniser les mises à jour des modèles
    #[clap(long)]
    pub sync_models: bool,
    /// Lister tous les modèles de chat disponibles
    #[clap(long)]
    pub list_models: bool,
    /// Lister tous les rôles
    #[clap(long)]
    pub list_roles: bool,
    /// Lister toutes les sessions
    #[clap(long)]
    pub list_sessions: bool,
    /// Lister tous les agents
    #[clap(long)]
    pub list_agents: bool,
    /// Lister tous les RAG
    #[clap(long)]
    pub list_rags: bool,
    /// Lister toutes les macros
    #[clap(long)]
    pub list_macros: bool,
    /// Se connecter à ChatGPT (OAuth) et enregistrer les jetons
    #[clap(long = "chatgpt-login")]
    pub chatgpt_login: bool,
    /// Texte d’entrée
    #[clap(trailing_var_arg = true)]
    text: Vec<String>,
}

impl Cli {
    pub fn text(&self) -> Result<Option<String>> {
        let mut stdin_text = String::new();
        if !stdin().is_terminal() {
            let _ = stdin()
                .read_to_string(&mut stdin_text)
                .context("Tube stdin invalide")?;
        };
        match self.text.is_empty() {
            true => {
                if stdin_text.is_empty() {
                    Ok(None)
                } else {
                    Ok(Some(stdin_text))
                }
            }
            false => {
                if self.macro_name.is_some() {
                    let text = self
                        .text
                        .iter()
                        .map(|v| shell_words::quote(v))
                        .collect::<Vec<_>>()
                        .join(" ");
                    if stdin_text.is_empty() {
                        Ok(Some(text))
                    } else {
                        Ok(Some(format!("{text} -- {stdin_text}")))
                    }
                } else {
                    let text = self.text.join(" ");
                    if stdin_text.is_empty() {
                        Ok(Some(text))
                    } else {
                        Ok(Some(format!("{text}\n{stdin_text}")))
                    }
                }
            }
        }
    }
}
