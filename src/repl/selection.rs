//! Sélection de texte à la souris dans la zone « Conversation » du TUI.
//!
//! Le rendu enregistre à chaque image la zone du chat et les lignes affichées.
//! Une position est `(ligne absolue, colonne)` : elle reste valable quand on
//! fait défiler le chat.

use ratatui::{
    layout::Rect,
    style::Modifier,
    text::{Line, Span},
};
use super::presentation::{regrouper, LigneStylee};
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
        // La marge et le bord des cadres appartiennent au rendu : ils ne sont pas copiés.
        let partie = if depart == 0 { partie.strip_prefix(' ').unwrap_or(&partie) } else { &partie };
        let partie = if depart <= 1 {
            ["│ ", "▌ ", "▏ "].iter().find_map(|bord| partie.strip_prefix(bord)).unwrap_or(partie)
        } else {
            partie
        };
        morceaux.push(partie.to_string());
    }
    morceaux.join("\n")
}

/// Ligne rendue avec la partie sélectionnée en vidéo inversée.
pub fn rendre_ligne(absolue: usize, ligne: &LigneStylee) -> Line<'static> {
    let choisis = bornes().and_then(|((debut_l, debut_c), (fin_l, fin_c))| {
        (debut_l..=fin_l).contains(&absolue).then(|| {
            let depart = if absolue == debut_l { debut_c } else { 0 };
            let arrivee = if absolue == fin_l { fin_c + 1 } else { usize::MAX };
            depart..arrivee
        })
    });
    let morceaux = match choisis {
        None => ligne.clone(),
        Some(choisis) => regrouper(
            ligne
                .iter()
                .flat_map(|(texte, style)| texte.chars().map(move |c| (c, *style)))
                .enumerate()
                .map(|(i, (c, style))| {
                    let style = if choisis.contains(&i) { style.add_modifier(Modifier::REVERSED) } else { style };
                    (c, style)
                })
                .collect(),
        ),
    };
    Line::from(morceaux.into_iter().map(|(texte, style)| Span::styled(texte, style)).collect::<Vec<_>>())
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
    fn le_bord_des_cadres_n_est_pas_copie() {
        let lignes = vec![" │ fn main() {".to_string(), " │     a();".to_string(), " │ }".to_string()];
        assert_eq!(texte(&lignes, (0, 1), (2, 3)), "fn main() {\n    a();\n}");
    }

    #[test]
    fn rendu_inverse_seulement_la_partie_choisie() {
        {
            let mut etat = etat();
            etat.ancre = Some((0, 1));
            etat.curseur = Some((0, 3));
        }
        let ligne = rendre_ligne(0, &vec![(" abcdef".to_string(), Default::default())]);
        assert_eq!(ligne.spans.len(), 3);
        assert_eq!(ligne.spans[0].content, " ");
        assert_eq!(ligne.spans[1].content, "abc");
        assert_eq!(ligne.spans[2].content, "def");
        effacer();
    }
}
