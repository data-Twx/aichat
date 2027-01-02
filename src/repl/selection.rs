//! Sélection de texte à la souris dans la zone « Conversation » du TUI.
//!
//! Le rendu enregistre à chaque image la zone du chat et les lignes affichées.
//! Une position est `(ligne absolue, colonne)` : elle reste valable quand on
//! fait défiler le chat.

use ratatui::{
    layout::Rect,
    style::{Modifier, Style},
    text::{Line, Span},
};
use std::sync::Mutex;

#[derive(Default)]
struct Etat {
    zone: Option<Rect>,
    /// Index absolu de la première ligne visible.
    debut: usize,
    /// Toutes les lignes du chat, telles qu’affichées (après découpe).
    lignes: Vec<String>,
    ancre: Option<(usize, usize)>,
    curseur: Option<(usize, usize)>,
}

static ETAT: Mutex<Etat> = Mutex::new(Etat {
    zone: None,
    debut: 0,
    lignes: Vec::new(),
    ancre: None,
    curseur: None,
});

fn etat() -> std::sync::MutexGuard<'static, Etat> {
    ETAT.lock().unwrap_or_else(|e| e.into_inner())
}

/// Appelé à chaque rendu du chat.
pub fn enregistrer_vue(zone: Rect, debut: usize, lignes: Vec<String>) {
    let mut etat = etat();
    etat.zone = Some(zone);
    etat.debut = debut;
    etat.lignes = lignes;
}

/// Position de la souris dans le chat, bornée à la zone visible.
fn position(colonne: u16, ligne: u16) -> Option<(usize, usize)> {
    let etat = etat();
    let zone = etat.zone?;
    if zone.width == 0 || zone.height == 0 || etat.lignes.is_empty() {
        return None;
    }
    let bas = zone.y + zone.height - 1;
    let droite = zone.x + zone.width - 1;
    let ligne = ligne.clamp(zone.y, bas);
    let colonne = colonne.clamp(zone.x, droite);
    let absolue = (etat.debut + (ligne - zone.y) as usize).min(etat.lignes.len() - 1);
    Some((absolue, (colonne - zone.x) as usize))
}

/// Début de sélection (clic gauche enfoncé) ; hors du chat, la sélection est effacée.
pub fn debut(colonne: u16, ligne: u16) {
    let dans_zone = matches!(
        etat().zone,
        Some(zone)
            if colonne >= zone.x
                && colonne < zone.x + zone.width
                && ligne >= zone.y
                && ligne < zone.y + zone.height
    );
    if !dans_zone {
        effacer();
        return;
    }
    if let Some(pos) = position(colonne, ligne) {
        let mut etat = etat();
        etat.ancre = Some(pos);
        etat.curseur = Some(pos);
    }
}

/// Étend la sélection pendant le glissement.
pub fn glisser(colonne: u16, ligne: u16) {
    let ancre_presente = etat().ancre.is_some();
    if !ancre_presente {
        return;
    }
    if let Some(pos) = position(colonne, ligne) {
        etat().curseur = Some(pos);
    }
}

/// Fin du clic : renvoie le texte sélectionné, s’il y en a un.
pub fn terminer() -> Option<String> {
    let mut etat = etat();
    let (ancre, curseur) = (etat.ancre.take(), etat.curseur.take());
    match (ancre, curseur) {
        (Some(a), Some(c)) if a != c => Some(texte(&etat.lignes, a, c)),
        _ => None,
    }
}

pub fn effacer() {
    let mut etat = etat();
    etat.ancre = None;
    etat.curseur = None;
}

/// Bornes ordonnées (début, fin) de la sélection courante.
fn bornes() -> Option<((usize, usize), (usize, usize))> {
    let etat = etat();
    let (a, c) = (etat.ancre?, etat.curseur?);
    Some(if a <= c { (a, c) } else { (c, a) })
}

/// Texte compris entre deux positions, lignes jointes par un saut de ligne.
fn texte(lignes: &[String], a: (usize, usize), b: (usize, usize)) -> String {
    let (debut, fin) = if a <= b { (a, b) } else { (b, a) };
    let mut morceaux = vec![];
    for ligne in debut.0..=fin.0 {
        let Some(texte) = lignes.get(ligne) else {
            break;
        };
        let caracteres: Vec<char> = texte.chars().collect();
        let depart = if ligne == debut.0 { debut.1 } else { 0 };
        let arrivee = if ligne == fin.0 {
            (fin.1 + 1).min(caracteres.len())
        } else {
            caracteres.len()
        };
        let partie: String = caracteres.get(depart..arrivee.max(depart)).unwrap_or(&[]).iter().collect();
        // La première espace du rendu est une marge, elle n’est pas copiée.
        morceaux.push(partie.strip_prefix(' ').unwrap_or(&partie).to_string());
    }
    morceaux.join("\n")
}

/// Ligne rendue avec la partie sélectionnée en vidéo inversée.
pub fn rendre_ligne(absolue: usize, texte: &str, style: Style) -> Line<'static> {
    let Some(((debut_l, debut_c), (fin_l, fin_c))) = bornes() else {
        return Line::from(Span::styled(texte.to_string(), style));
    };
    if absolue < debut_l || absolue > fin_l {
        return Line::from(Span::styled(texte.to_string(), style));
    }
    let caracteres: Vec<char> = texte.chars().collect();
    let depart = if absolue == debut_l { debut_c } else { 0 };
    let arrivee = if absolue == fin_l {
        (fin_c + 1).min(caracteres.len())
    } else {
        caracteres.len()
    };
    if depart >= arrivee {
        return Line::from(Span::styled(texte.to_string(), style));
    }
    let avant: String = caracteres[..depart].iter().collect();
    let milieu: String = caracteres[depart..arrivee].iter().collect();
    let apres: String = caracteres[arrivee..].iter().collect();
    let inverse = style.add_modifier(Modifier::REVERSED);
    Line::from(vec![
        Span::styled(avant, style),
        Span::styled(milieu, inverse),
        Span::styled(apres, style),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn texte_selectionne_sur_plusieurs_lignes_sans_la_marge() {
        let lignes = vec![" premiere ligne".to_string(), " deuxieme".to_string(), " troisieme".to_string()];
        // De « premiere » (ligne 0, colonne 1) à « deuxi » (ligne 1, colonne 5, incluse).
        assert_eq!(texte(&lignes, (0, 1), (1, 5)), "premiere ligne\ndeuxi");
        // Sens inverse : même résultat.
        assert_eq!(texte(&lignes, (1, 5), (0, 1)), "premiere ligne\ndeuxi");
    }

    #[test]
    fn rendu_inverse_seulement_la_partie_choisie() {
        {
            let mut etat = etat();
            etat.ancre = Some((0, 1));
            etat.curseur = Some((0, 3));
        }
        let ligne = rendre_ligne(0, " abcdef", Style::default());
        assert_eq!(ligne.spans.len(), 3);
        assert_eq!(ligne.spans[0].content, " ");
        assert_eq!(ligne.spans[1].content, "abc");
        assert_eq!(ligne.spans[2].content, "def");
        effacer();
    }
}
