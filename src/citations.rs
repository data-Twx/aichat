//! Vérification des références `fichier:ligne` d’une réponse d’analyse.
//!
//! Chaque référence citée par l’analyste est relue dans le dossier courant : le fichier doit
//! exister et la ligne doit tomber dans ses bornes. Les échecs sont affichés dans le TUI.

use fancy_regex::Regex;
use std::path::{Component, Path};
use std::sync::LazyLock;

static CITATION: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"([A-Za-z0-9_][A-Za-z0-9_./\-]*\.[A-Za-z0-9]{1,8}):(\d+)").unwrap());

#[derive(Debug, PartialEq, Eq)]
pub enum Verdict {
    Ok,
    Absent,
    HorsLimite(usize),
}

/// Références distinctes trouvées dans `texte`, avec leur verdict.
pub fn verifier(texte: &str, dossier: &Path) -> Vec<(String, Verdict)> {
    let mut vues: Vec<String> = vec![];
    let mut resultats = vec![];
    for capture in CITATION.captures_iter(texte).flatten() {
        let (Some(reference), Some(ligne)) = (capture.get(1), capture.get(2)) else {
            continue;
        };
        // Une adresse comme http://exemple.com:8080 n’est pas une référence de code.
        if texte[..reference.start()].ends_with("//") {
            continue;
        }
        let citation = format!("{}:{}", reference.as_str(), ligne.as_str());
        if vues.contains(&citation) {
            continue;
        }
        let Ok(numero) = ligne.as_str().parse::<usize>() else {
            continue;
        };
        let verdict = verdict(dossier, reference.as_str(), numero);
        vues.push(citation.clone());
        resultats.push((citation, verdict));
    }
    resultats
}

fn verdict(dossier: &Path, chemin: &str, numero: usize) -> Verdict {
    let chemin = Path::new(chemin);
    if chemin.is_absolute() || chemin.components().any(|c| matches!(c, Component::ParentDir)) {
        return Verdict::Absent;
    }
    let Ok(contenu) = std::fs::read_to_string(dossier.join(chemin)) else {
        return Verdict::Absent;
    };
    let total = contenu.lines().count();
    if (1..=total).contains(&numero) {
        Verdict::Ok
    } else {
        Verdict::HorsLimite(total)
    }
}

/// Lignes à afficher sous la réponse : un bilan, puis les références qui ne tiennent pas.
pub fn rapport(texte: &str, dossier: &Path) -> Vec<String> {
    let resultats = verifier(texte, dossier);
    if resultats.is_empty() {
        return vec![];
    }
    let echecs: Vec<String> = resultats
        .iter()
        .filter_map(|(citation, verdict)| match verdict {
            Verdict::Ok => None,
            Verdict::Absent => Some(format!("✗ {citation} — fichier introuvable")),
            Verdict::HorsLimite(total) => Some(format!("✗ {citation} — ligne absente (fichier de {total} lignes)")),
        })
        .collect();
    let mut lignes = vec![];
    if echecs.is_empty() {
        lignes.push(format!("✓ {} référence(s) vérifiée(s)", resultats.len()));
    } else {
        lignes.push(format!("{} référence(s) sur {} à vérifier :", echecs.len(), resultats.len()));
        lignes.extend(echecs);
    }
    lignes
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn references_verifiees_une_a_une() {
        let dir = std::env::temp_dir().join(format!("aichat-citations-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "une\ndeux\n").unwrap();
        let texte = "voir src/a.rs:2 et src/a.rs:9, puis src/absent.rs:1 ; lien http://exemple.com:8080";
        let resultats = verifier(texte, &dir);
        assert_eq!(
            resultats,
            vec![
                ("src/a.rs:2".to_string(), Verdict::Ok),
                ("src/a.rs:9".to_string(), Verdict::HorsLimite(2)),
                ("src/absent.rs:1".to_string(), Verdict::Absent),
            ]
        );
        assert_eq!(rapport(texte, &dir).len(), 3);
        assert_eq!(rapport("src/a.rs:1", &dir), vec!["✓ 1 référence(s) vérifiée(s)"]);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn sortie_sans_reference_ne_produit_rien() {
        assert!(rapport("rien à vérifier ici", Path::new(".")).is_empty());
    }
}
