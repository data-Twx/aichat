//! Fenêtre de confirmation dessinée au centre du TUI, par-dessus la conversation.
//!
//! Elle est appelée depuis l’exécution d’un outil, donc sans accès au terminal ratatui du TUI :
//! elle écrit ses propres cellules, puis demande un redessin complet.

use super::presentation::couleur;
use crossterm::event::{self, Event, KeyCode, KeyEventKind, KeyModifiers};
use ratatui::{
    backend::{Backend, CrosstermBackend},
    buffer::Buffer,
    layout::Rect,
    style::{Color, Modifier, Style},
    text::{Line, Span},
    widgets::{Block, BorderType, Borders, Paragraph, Widget},
};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

/// Vrai quand le TUI occupe l’écran : les confirmations passent alors par cette fenêtre.
pub static TUI_ACTIF: AtomicBool = AtomicBool::new(false);
/// Vrai quand une fenêtre a recouvert l’écran depuis le dernier dessin du TUI.
pub static A_REDESSINER: AtomicBool = AtomicBool::new(false);

/// Vrai pendant qu’une fenêtre de confirmation lit le clavier : le reste de l’interface s’efface.
pub static OUVERT: AtomicBool = AtomicBool::new(false);

/// Durée pendant laquelle les touches sont ignorées : une frappe en cours ne doit rien valider.
const GARDE: Duration = Duration::from_millis(400);

/// Découpe exacte, sans rien masquer : l’utilisateur doit pouvoir lire toute la commande.
fn decouper(message: &str, largeur: usize) -> Vec<String> {
    message.lines().flat_map(|ligne| super::tui::wrap_line(ligne, largeur)).collect()
}

/// Affiche le message et les choix `(libellé, touche)`. `None` si l’utilisateur annule.
pub fn choisir(titre: &str, message: &str, choix: &[(&str, char)]) -> Option<usize> {
    let brut = crossterm::terminal::is_raw_mode_enabled().unwrap_or(false);
    if !brut {
        crossterm::terminal::enable_raw_mode().ok()?;
    }
    OUVERT.store(true, Ordering::Relaxed);
    let reponse = boucle(titre, message, choix).ok().flatten();
    OUVERT.store(false, Ordering::Relaxed);
    if !brut {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    A_REDESSINER.store(true, Ordering::Relaxed);
    reponse
}

fn boucle(titre: &str, message: &str, choix: &[(&str, char)]) -> std::io::Result<Option<usize>> {
    let ouverture = Instant::now();
    let mut selection = 0;
    let mut defilement = 0;
    loop {
        let (cols, rows) = crossterm::terminal::size()?;
        let ecran = Rect::new(0, 0, cols, rows);
        let tampon = dessiner(ecran, titre, message, choix, selection, &mut defilement);
        let mut sortie = CrosstermBackend::new(std::io::stdout());
        let zone = tampon.area;
        let cellules = tampon.content.iter().enumerate().map(|(i, cellule)| {
            let i = i as u16;
            (zone.x + i % zone.width.max(1), zone.y + i / zone.width.max(1), cellule)
        });
        sortie.draw(cellules)?;
        sortie.hide_cursor()?;
        Backend::flush(&mut sortie)?;

        let Event::Key(touche) = event::read()? else { continue };
        if touche.kind == KeyEventKind::Release || ouverture.elapsed() < GARDE {
            continue;
        }
        match touche.code {
            KeyCode::Char('c' | 'd') if touche.modifiers.contains(KeyModifiers::CONTROL) => return Ok(None),
            KeyCode::Esc => return Ok(None),
            KeyCode::Enter => return Ok(Some(selection)),
            KeyCode::Up | KeyCode::Left | KeyCode::BackTab => selection = (selection + choix.len() - 1) % choix.len(),
            KeyCode::Down | KeyCode::Right | KeyCode::Tab => selection = (selection + 1) % choix.len(),
            KeyCode::PageUp => defilement = defilement.saturating_sub(5),
            KeyCode::PageDown => defilement += 5,
            KeyCode::Char(c) => {
                if let Some(i) = choix.iter().position(|(_, touche)| touche.eq_ignore_ascii_case(&c)) {
                    return Ok(Some(i));
                }
            }
            _ => {}
        }
    }
}

fn dessiner(
    ecran: Rect,
    titre: &str,
    message: &str,
    choix: &[(&str, char)],
    selection: usize,
    defilement: &mut usize,
) -> Buffer {
    let largeur = ecran.width.saturating_sub(4).clamp(1, 84);
    let lignes = decouper(message, (largeur as usize).saturating_sub(4).max(1));
    // Bordures, lignes vides autour du message, choix et aide.
    let fixe = choix.len() as u16 + 5;
    let visibles = (lignes.len() as u16).min(ecran.height.saturating_sub(fixe + 2)).max(1);
    let hauteur = (visibles + fixe).min(ecran.height);
    let zone = Rect::new(
        (ecran.width - largeur) / 2,
        (ecran.height - hauteur) / 2,
        largeur,
        hauteur,
    );
    *defilement = (*defilement).min(lignes.len().saturating_sub(visibles as usize));
    let caches = lignes.len() - visibles as usize - *defilement;

    let mut contenu = vec![Line::default()];
    contenu.extend(
        lignes.iter().skip(*defilement).take(visibles as usize).map(|l| Line::from(format!(" {l}"))),
    );
    contenu.push(Line::default());
    for (i, (libelle, touche)) in choix.iter().enumerate() {
        let texte = format!(" {} {libelle} ", touche.to_uppercase());
        let style = if i == selection {
            Style::default().add_modifier(Modifier::REVERSED | Modifier::BOLD)
        } else {
            Style::default()
        };
        contenu.push(Line::from(vec![Span::raw(" "), Span::styled(texte, style)]));
    }
    let aide = if caches > 0 || *defilement > 0 {
        format!(" PgUp/PgDn lire la suite ({caches} lignes) · Entrée valider · Échap refuser")
    } else {
        " ↑↓ choisir · Entrée valider · Échap refuser".to_string()
    };
    contenu.push(Line::from(Span::styled(aide, couleur(Color::DarkGray))));

    let style = couleur(Color::Yellow);
    let bloc = Block::default()
        .borders(Borders::ALL)
        .border_type(BorderType::Rounded)
        .border_style(style)
        .title(Span::styled(format!(" {titre} "), style.add_modifier(Modifier::BOLD)));
    let mut tampon = Buffer::empty(zone);
    Paragraph::new(contenu).block(bloc).render(zone, &mut tampon);
    tampon
}

#[cfg(test)]
mod tests {
    use super::*;

    fn texte(tampon: &Buffer) -> String {
        tampon.content.iter().map(|c| c.symbol()).collect()
    }

    #[test]
    fn la_fenetre_montre_la_commande_et_les_choix() {
        let choix = [("Oui", 'o'), ("Non", 'n')];
        let tampon = dessiner(Rect::new(0, 0, 80, 24), "Commande", "cargo test", &choix, 0, &mut 0);
        let texte = texte(&tampon);
        assert!(texte.contains("cargo test") && texte.contains("O Oui") && texte.contains("N Non"));
    }

    #[test]
    fn un_message_trop_long_signale_la_suite_et_defile() {
        let message: String = (0..60).map(|i| format!("ligne{i}\n")).collect();
        let choix = [("Oui", 'o'), ("Non", 'n')];
        let ecran = Rect::new(0, 0, 60, 20);
        assert!(texte(&dessiner(ecran, "T", &message, &choix, 0, &mut 0)).contains("lire la suite"));
        let mut defilement = 999;
        assert!(texte(&dessiner(ecran, "T", &message, &choix, 0, &mut defilement)).contains("ligne59"));
    }

    #[test]
    fn un_ecran_minuscule_ne_panique_pas() {
        for (l, h) in [(1, 1), (5, 3), (12, 6)] {
            dessiner(Rect::new(0, 0, l, h), "T", "message long ici", &[("Oui", 'o')], 0, &mut 0);
        }
    }
}
