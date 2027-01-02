//! Présentation de la conversation : transforme l’historique (lignes brutes) en lignes stylées.
//!
//! L’historique garde ses préfixes techniques (`vous>`, `aichat>`, `[n/40 · dossier] ⚙`, `┌ │ └`) ;
//! ils sont traduits ici en repères visuels, sans modifier les données.

use super::tui::accent;
use ratatui::style::{Color, Modifier, Style};
use unicode_width::UnicodeWidthChar;

/// Une ligne à l’écran : suite de morceaux de texte avec leur style.
pub type LigneStylee = Vec<(String, Style)>;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Genre {
    Autre,
    Vous,
    Reponse,
    Outil,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Cadre {
    Aucun,
    Code,
    Diff,
}

pub fn couleur(c: Color) -> Style {
    Style::default().fg(accent(c))
}

fn discret() -> Style {
    couleur(Color::DarkGray)
}

/// Texte d’une ligne stylée, sans les styles.
pub fn texte_brut(ligne: &LigneStylee) -> String {
    ligne.iter().map(|(texte, _)| texte.as_str()).collect()
}

/// Lignes de statut déjà montrées au-dessus de la saisie : inutiles dans la conversation.
fn est_statut(ligne: &str) -> bool {
    ligne.starts_with("⏳")
}

/// Conversation complète, découpée à `largeur` colonnes, marge gauche comprise.
pub fn rendre(historique: &[String], largeur: usize) -> Vec<LigneStylee> {
    let largeur = largeur.saturating_sub(2).max(8);
    let mut sortie: Vec<LigneStylee> = vec![];
    let mut genre = Genre::Autre;
    let mut cadre = Cadre::Aucun;
    for brute in historique {
        if est_statut(brute) {
            continue;
        }
        let (nouveau, ligne) = if let Some(reste) = brute.strip_prefix("vous> ") {
            (Some(Genre::Vous), reste)
        } else if let Some(reste) = brute.strip_prefix("aichat> ") {
            (Some(Genre::Reponse), reste)
        } else if let Some(i) = brute.find("] ⚙ ").filter(|_| brute.starts_with('[')) {
            (Some(Genre::Outil), &brute[i + 2..])
        } else {
            (None, brute.as_str())
        };
        if let Some(nouveau) = nouveau {
            cadre = Cadre::Aucun;
            if nouveau != genre || nouveau == Genre::Reponse {
                aerer(&mut sortie);
            }
            genre = nouveau;
        }
        match nouveau {
            Some(Genre::Vous) => {
                let barre = vec![("▌ ".to_string(), couleur(Color::Cyan))];
                let corps = vec![(ligne.to_string(), Style::default().add_modifier(Modifier::BOLD))];
                couper(&mut sortie, &corps, &barre, &barre, largeur, true);
            }
            Some(Genre::Outil) => outil(&mut sortie, ligne, largeur),
            _ => {
                if nouveau.is_none() && genre == Genre::Vous {
                    // Réponse directe à une commande : séparée de la demande.
                    aerer(&mut sortie);
                    genre = Genre::Autre;
                }
                libre(&mut sortie, ligne, largeur, &mut cadre);
            }
        }
    }
    sortie
}

/// Ajoute une ligne vide, sauf au début ou s’il y en a déjà une.
fn aerer(sortie: &mut Vec<LigneStylee>) {
    if sortie.last().is_some_and(|ligne| !texte_brut(ligne).trim().is_empty()) {
        sortie.push(vec![]);
    }
}

fn outil(sortie: &mut Vec<LigneStylee>, ligne: &str, largeur: usize) {
    let ligne = ligne.trim_start_matches("⚙ ");
    let (appel, resultat, erreur) = if let Some((appel, err)) = ligne.split_once(" — ✗ ") {
        (appel, format!("✗ {err}"), true)
    } else if let Some((appel, res)) = ligne.rsplit_once(" → ") {
        (appel, res.to_string(), res.starts_with("code ") && res != "code 0")
    } else {
        (ligne, String::new(), false)
    };
    let (nom, cible) = appel.split_once(' ').unwrap_or((appel, ""));
    let (signe, teinte) = if erreur { ("✗ ", Color::Red) } else { ("⚙ ", Color::Green) };
    let mut corps = vec![(nom.to_string(), couleur(teinte))];
    if !cible.is_empty() {
        corps.push((format!(" {cible}"), Style::default()));
    }
    if !resultat.is_empty() {
        let style = if erreur { couleur(Color::Red) } else { discret() };
        corps.push((format!("  {}", resultat.trim_start_matches("✗ ")), style));
    }
    couper(
        sortie,
        &corps,
        &[(signe.to_string(), couleur(teinte))],
        &[("  ".to_string(), Style::default())],
        largeur,
        true,
    );
}

/// Ligne sans auteur : suite de réponse (Markdown léger), cadre de code, raisonnement, message.
fn libre(sortie: &mut Vec<LigneStylee>, ligne: &str, largeur: usize, cadre: &mut Cadre) {
    if let Some(titre) = ligne.strip_prefix('┌') {
        *cadre = if titre.contains("diff") { Cadre::Diff } else { Cadre::Code };
        return couper(sortie, &[(format!("╭{titre}"), discret())], &[], &[], largeur, true);
    }
    if let Some(fin) = ligne.strip_prefix('└') {
        *cadre = Cadre::Aucun;
        return couper(sortie, &[(format!("╰{fin}"), discret())], &[], &[], largeur, true);
    }
    if *cadre != Cadre::Aucun {
        if let Some(code) = ligne.strip_prefix('│') {
            let code = code.strip_prefix(' ').unwrap_or(code);
            let style = match (*cadre, code.chars().next()) {
                (Cadre::Diff, Some('+')) => couleur(Color::Green),
                (Cadre::Diff, Some('-')) => couleur(Color::Red),
                (Cadre::Diff, Some('@')) => couleur(Color::Cyan),
                (Cadre::Diff, _) => Style::default(),
                _ => couleur(Color::Yellow),
            };
            let bord = [("│ ".to_string(), discret())];
            return couper(sortie, &[(code.to_string(), style)], &bord, &bord, largeur, false);
        }
    }
    if ligne.starts_with("🧠") {
        aerer(sortie);
        let style = couleur(Color::Magenta).add_modifier(Modifier::ITALIC);
        return couper(sortie, &[("Raisonnement".to_string(), style)], &[], &[], largeur, true);
    }
    if let Some(pensee) = ligne.strip_prefix("▏ ") {
        let bord = [("▏ ".to_string(), discret())];
        return couper(sortie, &[(pensee.to_string(), discret())], &bord, &bord, largeur, true);
    }
    for (prefixe, teinte) in [("Erreur", Color::Red), ("✓", Color::Green), ("⏸", Color::Yellow)] {
        if ligne.starts_with(prefixe) {
            return couper(sortie, &[(ligne.to_string(), couleur(teinte))], &[], &[], largeur, true);
        }
    }
    markdown(sortie, ligne, largeur);
}

/// Markdown léger : titres, puces, listes numérotées, **gras** et `code`.
fn markdown(sortie: &mut Vec<LigneStylee>, ligne: &str, largeur: usize) {
    let contenu = ligne.trim_start();
    let retrait = " ".repeat(ligne.len() - contenu.len());
    let dieses = contenu.chars().take_while(|c| *c == '#').count();
    if (1..=6).contains(&dieses) && contenu[dieses..].starts_with(' ') {
        aerer(sortie);
        let style = couleur(Color::Cyan).add_modifier(Modifier::BOLD);
        let titre = contenu[dieses..].trim().replace("**", "").replace('`', "");
        return couper(sortie, &[(titre, style)], &[], &[], largeur, true);
    }
    if let Some(reste) = contenu.strip_prefix("- ").or_else(|| contenu.strip_prefix("* ")) {
        let puce = [(format!("{retrait}• "), couleur(Color::Cyan))];
        let suite = [(format!("{retrait}  "), Style::default())];
        return couper(sortie, &en_ligne(reste), &puce, &suite, largeur, true);
    }
    let chiffres = contenu.chars().take_while(char::is_ascii_digit).count();
    if (1..=3).contains(&chiffres) && contenu[chiffres..].starts_with(". ") {
        let numero = [(format!("{retrait}{}. ", &contenu[..chiffres]), couleur(Color::Cyan))];
        let suite = [(format!("{retrait}{}", " ".repeat(chiffres + 2)), Style::default())];
        return couper(sortie, &en_ligne(&contenu[chiffres + 2..]), &numero, &suite, largeur, true);
    }
    let marge = [(retrait, Style::default())];
    couper(sortie, &en_ligne(contenu), &marge, &marge, largeur, true);
}

/// Repère `code` et **gras** ; une marque non refermée reste telle quelle.
fn en_ligne(texte: &str) -> LigneStylee {
    let mut morceaux = vec![];
    let mut normal = String::new();
    let mut reste = texte;
    while let Some(c) = reste.chars().next() {
        let trouve = [
            ("`", couleur(Color::Yellow)),
            ("**", Style::default().add_modifier(Modifier::BOLD)),
        ]
        .into_iter()
        .find_map(|(marque, style)| {
            let apres = reste.strip_prefix(marque)?;
            let fin = apres.find(marque).filter(|fin| *fin > 0)?;
            Some((&apres[..fin], &apres[fin + marque.len()..], style))
        });
        if let Some((contenu, suite, style)) = trouve {
            if !normal.is_empty() {
                morceaux.push((std::mem::take(&mut normal), Style::default()));
            }
            morceaux.push((contenu.to_string(), style));
            reste = suite;
        } else {
            normal.push(c);
            reste = &reste[c.len_utf8()..];
        }
    }
    if !normal.is_empty() {
        morceaux.push((normal, Style::default()));
    }
    morceaux
}

fn largeur_de(caracteres: &[(char, Style)]) -> usize {
    caracteres.iter().map(|(c, _)| c.width().unwrap_or(0)).sum()
}

/// Découpe un texte stylé entre les mots (`mots`) ou à la colonne exacte (code), avec préfixes.
fn couper(
    sortie: &mut Vec<LigneStylee>,
    corps: &[(String, Style)],
    premier: &[(String, Style)],
    suite: &[(String, Style)],
    largeur: usize,
    mots: bool,
) {
    let en_caracteres = |morceaux: &[(String, Style)]| -> Vec<(char, Style)> {
        morceaux
            .iter()
            .flat_map(|(texte, style)| texte.chars().map(move |c| (c, *style)))
            .filter(|(c, _)| !c.is_control())
            .collect()
    };
    let mut reste = en_caracteres(corps);
    let mut prefixe = en_caracteres(premier);
    let suivant = en_caracteres(suite);
    loop {
        // Au moins deux colonnes, même si le retrait dépasse la largeur : la boucle avance toujours.
        let place = largeur.saturating_sub(largeur_de(&prefixe)).max(2);
        let mut colonnes = 0;
        let mut fin = reste.len();
        for (i, (c, _)) in reste.iter().enumerate() {
            colonnes += c.width().unwrap_or(0);
            if colonnes > place {
                fin = i;
                break;
            }
        }
        if mots && fin < reste.len() && reste[fin].0 != ' ' {
            if let Some(espace) = reste[..fin].iter().rposition(|(c, _)| *c == ' ') {
                if reste[..espace].iter().any(|(c, _)| *c != ' ') {
                    fin = espace + 1;
                }
            }
        }
        let apres = reste.split_off(fin);
        let mut ligne = vec![(' ', Style::default())];
        ligne.append(&mut prefixe);
        ligne.append(&mut reste);
        sortie.push(regrouper(ligne));
        reste = apres;
        if mots {
            let blancs = reste.iter().take_while(|(c, _)| *c == ' ').count();
            reste.drain(..blancs);
        }
        if reste.is_empty() {
            break;
        }
        prefixe = suivant.clone();
    }
}

/// Réunit les caractères voisins de même style.
pub fn regrouper(caracteres: Vec<(char, Style)>) -> LigneStylee {
    let mut ligne: LigneStylee = vec![];
    for (c, style) in caracteres {
        match ligne.last_mut() {
            Some((texte, dernier)) if *dernier == style => texte.push(c),
            _ => ligne.push((c.to_string(), style)),
        }
    }
    ligne
}

#[cfg(test)]
mod tests {
    use super::*;

    fn textes(historique: &[&str], largeur: usize) -> Vec<String> {
        let historique: Vec<String> = historique.iter().map(|l| l.to_string()).collect();
        rendre(&historique, largeur).iter().map(texte_brut).collect()
    }

    #[test]
    fn les_mots_ne_sont_pas_coupes() {
        assert_eq!(textes(&["aichat> un deux trois"], 12), vec![" un deux ", " trois"]);
        // Un mot plus long que la ligne est coupé, sans perte.
        assert_eq!(textes(&["abcdefghijkl"], 10), vec![" abcdefgh", " ijkl"]);
    }

    #[test]
    fn outils_compacts_et_statuts_masques() {
        let lignes = textes(
            &["vous> corrige", "⏳ Réflexion… (tour 1/40)", "[1/40 · /tmp/p] ⚙ fs_read a.rs → 3 caractères"],
            60,
        );
        assert_eq!(lignes, vec![" ▌ corrige", "", " ⚙ fs_read a.rs  3 caractères"]);
    }

    #[test]
    fn erreur_et_code_non_nul_en_rouge() {
        for ligne in ["[1/40 · /p] ⚙ fs_read x — ✗ absent", "[1/40 · /p] ⚙ cmd_run false → code 1"] {
            let rendu = rendre(&[ligne.to_string()], 60);
            assert!(texte_brut(&rendu[0]).starts_with(" ✗ "));
            assert_eq!(rendu[0].last().unwrap().1, couleur(Color::Red));
        }
    }

    #[test]
    fn markdown_leger() {
        let lignes = textes(&["aichat> ## Titre", "- un `code` et **gras**", "2. suite", "a ** b ` c"], 60);
        assert_eq!(lignes, vec![" Titre", " • un code et gras", " 2. suite", " a ** b ` c"]);
    }

    #[test]
    fn le_diff_colore_ajouts_et_retraits() {
        let historique: Vec<String> =
            ["┌ diff a.rs", "│ -vieux", "│ +neuf", "└"].iter().map(|l| l.to_string()).collect();
        let rendu = rendre(&historique, 60);
        assert_eq!(rendu[1].last().unwrap().1, couleur(Color::Red));
        assert_eq!(rendu[2].last().unwrap().1, couleur(Color::Green));
    }

    #[test]
    fn largeur_toujours_respectee() {
        let longue = "mot ".repeat(30);
        for largeur in [10, 17, 40] {
            for ligne in textes(&["vous> ab界界界界界界界界", &longue, "┌ code", "│ xxxxxxxxxxxxxxxxxxxxxxxx"], largeur) {
                assert!(unicode_width::UnicodeWidthStr::width(ligne.as_str()) <= largeur, "{ligne:?}");
            }
        }
    }
}
