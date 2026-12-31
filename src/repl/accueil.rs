//! Écran d’accueil affiché au lancement interactif, avant le TUI de conversation.
//!
//! Deux étapes : d’abord choisir le répertoire de travail, ensuite initialiser
//! l’agent (ou démarrer sans agent, ou reprendre une session) dans ce répertoire.

use super::analyse;
use super::tui::{change_directory, enter_screen, leave_screen};
use crate::config::{Config, GlobalConfig};
use crate::utils::AbortSignal;

use anyhow::Result;
use crossterm::{
    cursor::MoveTo,
    event::{self, Event, KeyCode, KeyEventKind, KeyModifiers},
    queue,
    style::{Attribute, Color, Print, ResetColor, SetAttribute, SetForegroundColor},
    terminal::{self, Clear, ClearType},
};
use inquire::{Select, Text};
use std::io::{stdout, Write};
use std::path::{Path, PathBuf};

/// Un choix de l’étape « agent ».
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choix {
    Agent(&'static str),
    ReprendreSession,
    SansAgent,
}

/// Ordre d’affichage et de raccourcis (touches 1 à 5).
pub const CHOIX: [Choix; 5] = [
    Choix::Agent("code"),
    Choix::Agent("analyst"),
    Choix::Agent("plan"),
    Choix::ReprendreSession,
    Choix::SansAgent,
];

/// Une ligne de l’étape « répertoire ».
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Entree {
    Valider,
    Parent,
    Dossier(String),
    Saisir,
}

const TITRE: [&str; 3] = [
    "+--------------------------+",
    "|  A I C H A T - C O D E   |",
    "+--------------------------+",
];

pub fn libelle(choix: Choix) -> String {
    match choix {
        Choix::Agent(nom) => format!("Agent {nom}"),
        Choix::ReprendreSession => "Reprendre une session".to_string(),
        Choix::SansAgent => "Démarrer une conversation sans agent".to_string(),
    }
}

pub fn libelle_entree(entree: &Entree) -> String {
    match entree {
        Entree::Valider => "✓ Utiliser ce dossier".to_string(),
        Entree::Parent => "../ Dossier parent".to_string(),
        Entree::Dossier(nom) => format!("{nom}/"),
        Entree::Saisir => "Saisir un chemin…".to_string(),
    }
}

/// Entrées de l’étape « répertoire » pour un dossier donné : valider, parent,
/// sous-dossiers visibles (triés), saisie libre.
pub fn entrees_repertoire(dossier: &Path) -> Vec<Entree> {
    let mut dossiers: Vec<String> = std::fs::read_dir(dossier)
        .map(|lecture| {
            lecture
                .filter_map(Result::ok)
                .filter(|entree| entree.path().is_dir())
                .map(|entree| entree.file_name().to_string_lossy().into_owned())
                .filter(|nom| !nom.starts_with('.'))
                .collect()
        })
        .unwrap_or_default();
    dossiers.sort_unstable();
    let mut entrees = vec![Entree::Valider];
    if dossier.parent().is_some() {
        entrees.push(Entree::Parent);
    }
    entrees.extend(dossiers.into_iter().map(Entree::Dossier));
    entrees.push(Entree::Saisir);
    entrees
}

/// Nom automatique d’une session créée depuis l’accueil : `<agent>-<AAAAMMJJ-HHMMSS>`.
pub fn nom_session_auto(agent: &str, horodatage: &str) -> String {
    format!("{agent}-{horodatage}")
}

/// Sélection dans une liste de longueur fixe, déplacement circulaire.
#[derive(Debug, Default)]
pub struct Navigation {
    index: usize,
    len: usize,
}

impl Navigation {
    pub fn new(len: usize) -> Self {
        Self { index: 0, len }
    }

    pub fn index(&self) -> usize {
        self.index
    }

    pub fn suivant(&mut self) {
        if self.len > 0 {
            self.index = (self.index + 1) % self.len;
        }
    }

    pub fn precedent(&mut self) {
        if self.len > 0 {
            self.index = (self.index + self.len - 1) % self.len;
        }
    }

    /// Une touche 1 à `len` sélectionne la ligne correspondante et renvoie son index.
    pub fn raccourci(&mut self, touche: char) -> Option<usize> {
        let position = touche.to_digit(10)? as usize;
        if (1..=self.len).contains(&position) {
            self.index = position - 1;
            Some(self.index)
        } else {
            None
        }
    }
}

fn horodatage() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Affiche l’accueil. Renvoie `Some(lignes)` pour passer au TUI de conversation,
/// où `lignes` est l’analyse à afficher en tête d’historique (vide si aucune),
/// et `None` si l’utilisateur quitte l’application.
pub async fn run_accueil(
    config: &GlobalConfig,
    abort_signal: AbortSignal,
) -> Result<Option<Vec<String>>> {
    let mut out = stdout();
    enter_screen(&mut out)?;
    let result = boucle_accueil(&mut out, config, abort_signal).await;
    let _ = leave_screen(&mut out);
    result
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Etape {
    Repertoire,
    Agent,
}

async fn boucle_accueil(
    out: &mut std::io::Stdout,
    config: &GlobalConfig,
    abort_signal: AbortSignal,
) -> Result<Option<Vec<String>>> {
    let mut etape = Etape::Repertoire;
    let mut nav_repertoire = Navigation::new(0);
    let mut nav_agent = Navigation::new(CHOIX.len());
    let mut message = String::new();
    loop {
        let dossier = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
        let entrees = entrees_repertoire(&dossier);
        nav_repertoire.len = entrees.len();
        if nav_repertoire.index() >= entrees.len() {
            nav_repertoire = Navigation::new(entrees.len());
        }

        let (titre, lignes, selection, aide) = match etape {
            Etape::Repertoire => (
                "Étape 1/2 · Répertoire de travail",
                entrees.iter().map(libelle_entree).collect::<Vec<_>>(),
                nav_repertoire.index(),
                "↑/↓ choisir · Entrée ouvrir · Échap quitter",
            ),
            Etape::Agent => (
                "Étape 2/2 · Agent",
                CHOIX
                    .iter()
                    .enumerate()
                    .map(|(index, choix)| format!("{}. {}", index + 1, libelle(*choix)))
                    .collect(),
                nav_agent.index(),
                "↑/↓ choisir · Entrée valider · 1-5 raccourcis · Échap retour au dossier",
            ),
        };
        draw(out, titre, &dossier.display().to_string(), &lignes, selection, aide, &message)?;
        message.clear();

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        if key.code == KeyCode::Char('d') && key.modifiers.contains(KeyModifiers::CONTROL) {
            return Ok(None);
        }

        match etape {
            Etape::Repertoire => match key.code {
                KeyCode::Esc => return Ok(None),
                KeyCode::Up => nav_repertoire.precedent(),
                KeyCode::Down => nav_repertoire.suivant(),
                KeyCode::Enter => match entrees[nav_repertoire.index()].clone() {
                    Entree::Valider => etape = Etape::Agent,
                    Entree::Parent => {
                        if let Some(parent) = dossier.parent() {
                            changer_dossier(parent, &mut message);
                        }
                        nav_repertoire = Navigation::new(0);
                    }
                    Entree::Dossier(nom) => {
                        changer_dossier(&dossier.join(nom), &mut message);
                        nav_repertoire = Navigation::new(0);
                    }
                    Entree::Saisir => {
                        let saisie = avec_terminal_normal(|| {
                            Text::new("Chemin du dossier de travail :").prompt_skippable()
                        })?;
                        match saisie {
                            Ok(Some(chemin)) if !chemin.trim().is_empty() => {
                                match change_directory(&chemin, false) {
                                    Ok(_) => {}
                                    Err(err) => message = format!("Erreur : {err}"),
                                }
                            }
                            Ok(_) => {}
                            Err(err) => message = format!("Erreur : {err}"),
                        }
                        nav_repertoire = Navigation::new(0);
                    }
                },
                _ => {}
            },
            Etape::Agent => {
                let choisi = match key.code {
                    KeyCode::Esc => {
                        etape = Etape::Repertoire;
                        None
                    }
                    KeyCode::Up => {
                        nav_agent.precedent();
                        None
                    }
                    KeyCode::Down => {
                        nav_agent.suivant();
                        None
                    }
                    KeyCode::Enter => Some(CHOIX[nav_agent.index()]),
                    KeyCode::Char(touche @ '1'..='5') => {
                        nav_agent.raccourci(touche).map(|index| CHOIX[index])
                    }
                    _ => None,
                };
                let Some(choix) = choisi else {
                    continue;
                };
                match choix {
                    Choix::Agent(nom) => {
                        let session = nom_session_auto(nom, &horodatage());
                        let intro = analyse::lignes(&analyse::analyser(&dossier));
                        match Config::use_agent(config, nom, Some(&session), abort_signal.clone())
                            .await
                        {
                            Ok(()) => {
                                config.write().set_save_session_this_time()?;
                                return Ok(Some(intro));
                            }
                            Err(err) => message = format!("Erreur : {err}"),
                        }
                    }
                    Choix::ReprendreSession => {
                        let sessions = config.read().list_sessions();
                        if sessions.is_empty() {
                            message = "Aucune session enregistrée.".to_string();
                            continue;
                        }
                        let choisie = avec_terminal_normal(|| {
                            Select::new("Session à reprendre :", sessions).prompt_skippable()
                        })?;
                        match choisie {
                            Ok(Some(nom)) => {
                                config.write().use_session(Some(&nom))?;
                                return Ok(Some(vec![]));
                            }
                            Ok(None) => {}
                            Err(err) => message = format!("Erreur : {err}"),
                        }
                    }
                    Choix::SansAgent => {
                        return Ok(Some(analyse::lignes(&analyse::analyser(&dossier))));
                    }
                }
            }
        }
    }
}

fn changer_dossier(chemin: &Path, message: &mut String) {
    if let Err(err) = std::env::set_current_dir(chemin) {
        *message = format!("Erreur : impossible d’ouvrir '{}' ({err})", chemin.display());
    }
}

/// Rend le terminal à son mode normal pour un prompt `inquire`, puis rétablit le mode brut.
fn avec_terminal_normal<T>(prompt: impl FnOnce() -> T) -> Result<T> {
    terminal::disable_raw_mode()?;
    let resultat = prompt();
    terminal::enable_raw_mode()?;
    Ok(resultat)
}

fn draw(
    out: &mut std::io::Stdout,
    titre: &str,
    dossier: &str,
    lignes: &[String],
    selection: usize,
    aide: &str,
    message: &str,
) -> Result<()> {
    let (width, height) = terminal::size()?;
    queue!(out, Clear(ClearType::All), MoveTo(0, 0))?;
    if width as usize >= 30 {
        for ligne in TITRE {
            queue!(out, SetForegroundColor(Color::Cyan), Print(ligne), Print("\r\n"))?;
        }
    } else {
        queue!(out, SetForegroundColor(Color::Cyan), Print("AICHAT-CODE\r\n"))?;
    }
    queue!(
        out,
        ResetColor,
        SetAttribute(Attribute::Bold),
        Print(format!("{titre}\r\n")),
        SetAttribute(Attribute::Reset),
        Print(format!("Dossier : {dossier}\r\n\r\n"))
    )?;

    let visibles = (height as usize).saturating_sub(10).max(3);
    let debut = (selection + 1).saturating_sub(visibles);
    for (index, ligne) in lignes.iter().enumerate().skip(debut).take(visibles) {
        let texte = format!("{}{}", if index == selection { "› " } else { "  " }, ligne);
        if index == selection {
            queue!(out, SetAttribute(Attribute::Reverse), Print(texte), SetAttribute(Attribute::Reset))?;
        } else {
            queue!(out, Print(texte))?;
        }
        queue!(out, Print("\r\n"))?;
    }
    queue!(out, Print("\r\n"), Print(format!("{aide}\r\n")))?;
    if !message.is_empty() {
        queue!(
            out,
            SetForegroundColor(Color::Yellow),
            Print(format!("{message}\r\n")),
            ResetColor
        )?;
    }
    out.flush()?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn navigation_wraps_around_the_list() {
        let mut nav = Navigation::new(CHOIX.len());
        nav.precedent();
        assert_eq!(nav.index(), CHOIX.len() - 1);
        nav.suivant();
        assert_eq!(nav.index(), 0);
    }

    #[test]
    fn digit_shortcuts_select_and_validate_range() {
        let mut nav = Navigation::new(CHOIX.len());
        assert_eq!(nav.raccourci('4'), Some(3));
        assert_eq!(nav.raccourci('5'), Some(4));
        assert_eq!(nav.raccourci('0'), None);
        assert_eq!(nav.raccourci('6'), None);
        assert_eq!(nav.index(), 4);
    }

    #[test]
    fn automatic_session_name_combines_agent_and_timestamp() {
        assert_eq!(
            nom_session_auto("code", "20261231-120000"),
            "code-20261231-120000"
        );
    }

    #[test]
    fn agents_offered_match_builtin_agents() {
        assert_eq!(
            CHOIX[..3],
            [Choix::Agent("code"), Choix::Agent("analyst"), Choix::Agent("plan")]
        );
    }

    #[test]
    fn directory_step_lists_validation_first_and_free_path_last() {
        let dossier = std::env::temp_dir().join(format!("accueil-test-{}", std::process::id()));
        std::fs::create_dir_all(dossier.join("beta")).unwrap();
        std::fs::create_dir_all(dossier.join("alpha")).unwrap();
        std::fs::create_dir_all(dossier.join(".cache")).unwrap();
        let entrees = entrees_repertoire(&dossier);
        assert_eq!(entrees.first(), Some(&Entree::Valider));
        assert_eq!(entrees.last(), Some(&Entree::Saisir));
        assert!(entrees.contains(&Entree::Dossier("alpha".into())));
        assert!(entrees.contains(&Entree::Dossier("beta".into())));
        assert!(!entrees.contains(&Entree::Dossier(".cache".into())));
        let alpha = entrees.iter().position(|e| *e == Entree::Dossier("alpha".into()));
        let beta = entrees.iter().position(|e| *e == Entree::Dossier("beta".into()));
        assert!(alpha < beta);
        std::fs::remove_dir_all(&dossier).unwrap();
    }
}
