//! Écran d’accueil affiché au lancement interactif, avant le TUI de conversation.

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

/// Un choix proposé sur l’accueil.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choix {
    Agent(&'static str),
    ChangerRepertoire,
    ReprendreSession,
    SansAgent,
}

/// Ordre d’affichage et de raccourcis (touches 1 à 6).
pub const CHOIX: [Choix; 6] = [
    Choix::Agent("code"),
    Choix::Agent("analyst"),
    Choix::Agent("plan"),
    Choix::ChangerRepertoire,
    Choix::ReprendreSession,
    Choix::SansAgent,
];

const TITRE: [&str; 3] = [
    "+--------------------------+",
    "|  A I C H A T - C O D E   |",
    "+--------------------------+",
];

pub fn libelle(choix: Choix) -> String {
    match choix {
        Choix::Agent(nom) => format!("Agent {nom}"),
        Choix::ChangerRepertoire => "Changer de répertoire".to_string(),
        Choix::ReprendreSession => "Reprendre une session".to_string(),
        Choix::SansAgent => "Démarrer une conversation sans agent".to_string(),
    }
}

/// Nom automatique d’une session créée depuis l’accueil : `<agent>-<AAAAMMJJ-HHMMSS>`.
pub fn nom_session_auto(agent: &str, horodatage: &str) -> String {
    format!("{agent}-{horodatage}")
}

/// Sélection courante dans la liste de l’accueil, déplacement circulaire.
#[derive(Debug, Default)]
pub struct Navigation {
    index: usize,
}

impl Navigation {
    pub fn index(&self) -> usize {
        self.index
    }

    pub fn suivant(&mut self) {
        self.index = (self.index + 1) % CHOIX.len();
    }

    pub fn precedent(&mut self) {
        self.index = (self.index + CHOIX.len() - 1) % CHOIX.len();
    }

    pub fn choisi(&self) -> Choix {
        CHOIX[self.index]
    }

    /// Une touche 1 à 6 sélectionne le choix correspondant et le renvoie.
    pub fn raccourci(&mut self, touche: char) -> Option<Choix> {
        let position = touche.to_digit(10)? as usize;
        if (1..=CHOIX.len()).contains(&position) {
            self.index = position - 1;
            Some(CHOIX[position - 1])
        } else {
            None
        }
    }
}

fn horodatage() -> String {
    chrono::Local::now().format("%Y%m%d-%H%M%S").to_string()
}

/// Affiche l’accueil. Renvoie `true` pour passer au TUI de conversation,
/// `false` si l’utilisateur quitte l’application.
pub async fn run_accueil(config: &GlobalConfig, abort_signal: AbortSignal) -> Result<bool> {
    let mut out = stdout();
    enter_screen(&mut out)?;
    let result = boucle_accueil(&mut out, config, abort_signal).await;
    let _ = leave_screen(&mut out);
    result
}

async fn boucle_accueil(
    out: &mut std::io::Stdout,
    config: &GlobalConfig,
    abort_signal: AbortSignal,
) -> Result<bool> {
    let mut navigation = Navigation::default();
    let mut message = String::new();
    loop {
        let cwd = std::env::current_dir()
            .map(|chemin| chemin.display().to_string())
            .unwrap_or_default();
        draw(out, &navigation, &cwd, &message)?;
        message.clear();

        let Event::Key(key) = event::read()? else {
            continue;
        };
        if key.kind == KeyEventKind::Release {
            continue;
        }
        let choix = match key.code {
            KeyCode::Esc => return Ok(false),
            KeyCode::Char('d') if key.modifiers.contains(KeyModifiers::CONTROL) => {
                return Ok(false)
            }
            KeyCode::Up => {
                navigation.precedent();
                None
            }
            KeyCode::Down => {
                navigation.suivant();
                None
            }
            KeyCode::Enter => Some(navigation.choisi()),
            KeyCode::Char(touche @ '1'..='6') => navigation.raccourci(touche),
            _ => None,
        };
        let Some(choix) = choix else {
            continue;
        };

        match choix {
            Choix::Agent(nom) => {
                let session = nom_session_auto(nom, &horodatage());
                match Config::use_agent(config, nom, Some(&session), abort_signal.clone()).await {
                    Ok(()) => {
                        config.write().set_save_session_this_time()?;
                        return Ok(true);
                    }
                    Err(err) => message = format!("Erreur : {err}"),
                }
            }
            Choix::ChangerRepertoire => {
                let saisie = avec_terminal_normal(|| {
                    Text::new("Chemin du dossier de travail :").prompt_skippable()
                })?;
                match saisie {
                    Ok(Some(chemin)) if !chemin.trim().is_empty() => {
                        match change_directory(&chemin, false) {
                            Ok(nouveau) => {
                                message = format!("Dossier de travail : {}", nouveau.display())
                            }
                            Err(err) => message = format!("Erreur : {err}"),
                        }
                    }
                    Ok(_) => message = "Aucun changement de dossier.".to_string(),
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
                        return Ok(true);
                    }
                    Ok(None) => {}
                    Err(err) => message = format!("Erreur : {err}"),
                }
            }
            Choix::SansAgent => return Ok(true),
        }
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
    navigation: &Navigation,
    cwd: &str,
    message: &str,
) -> Result<()> {
    let (width, _) = terminal::size()?;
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
        Print("\r\n"),
        Print(format!("Dossier : {cwd}\r\n\r\n"))
    )?;
    for (index, choix) in CHOIX.iter().enumerate() {
        let ligne = format!(
            "{}{}. {}",
            if index == navigation.index() { "› " } else { "  " },
            index + 1,
            libelle(*choix)
        );
        if index == navigation.index() {
            queue!(out, SetAttribute(Attribute::Reverse), Print(ligne), SetAttribute(Attribute::Reset))?;
        } else {
            queue!(out, Print(ligne))?;
        }
        queue!(out, Print("\r\n"))?;
    }
    queue!(
        out,
        Print("\r\n"),
        Print("↑/↓ choisir · Entrée valider · 1-6 raccourcis · Échap quitter\r\n")
    )?;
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
    fn navigation_wraps_around_the_choices() {
        let mut nav = Navigation::default();
        nav.precedent();
        assert_eq!(nav.index(), CHOIX.len() - 1);
        nav.suivant();
        assert_eq!(nav.index(), 0);
        assert_eq!(nav.choisi(), Choix::Agent("code"));
    }

    #[test]
    fn digit_shortcuts_select_and_validate_range() {
        let mut nav = Navigation::default();
        assert_eq!(nav.raccourci('4'), Some(Choix::ChangerRepertoire));
        assert_eq!(nav.index(), 3);
        assert_eq!(nav.raccourci('6'), Some(Choix::SansAgent));
        assert_eq!(nav.raccourci('0'), None);
        assert_eq!(nav.raccourci('9'), None);
        assert_eq!(nav.index(), 5);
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
}
