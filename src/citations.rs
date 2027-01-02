//! Vérification des références `fichier:ligne` d’une réponse d’analyse.
//!
//! Chaque référence citée par l’analyste est relue dans le dossier courant : le fichier doit
//! exister et la ligne doit tomber dans ses bornes. Les échecs sont affichés dans le TUI.

use fancy_regex::Regex;
use std::collections::BTreeMap;
use std::path::{Component, Path};
use std::sync::{LazyLock, Mutex};

/// Taille maximale de la synthèse d’analyse transmise à l’agent suivant.
const SYNTHESE_MAX_CARACTERES: usize = 4_000;

#[derive(Clone, Debug)]
struct RapportAnalyste {
    synthese: String,
    verifiees: Vec<String>,
    invalides: Vec<String>,
}

static DERNIERS_RAPPORTS: Mutex<BTreeMap<std::path::PathBuf, RapportAnalyste>> =
    Mutex::new(BTreeMap::new());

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

/// Mémorise la dernière synthèse de l’analyste et le verdict de chacune de ses citations pour `dossier`.
pub fn memoriser(reponse: &str, dossier: &Path) {
    let propre = crate::utils::strip_think_tag(reponse);
    let propre = propre.trim();
    if propre.is_empty() {
        return;
    }
    let mut verifiees = vec![];
    let mut invalides = vec![];
    for (citation, verdict) in verifier(propre, dossier) {
        match verdict {
            Verdict::Ok => verifiees.push(citation),
            Verdict::Absent => invalides.push(format!("✗ {citation} — fichier introuvable")),
            Verdict::HorsLimite(total) => {
                invalides.push(format!("✗ {citation} — ligne absente (fichier de {total} lignes)"))
            }
        }
    }
    let total = propre.chars().count();
    let mut synthese: String = propre.chars().take(SYNTHESE_MAX_CARACTERES).collect();
    if total > SYNTHESE_MAX_CARACTERES {
        synthese.push_str("\n[… synthèse tronquée]");
    }
    *DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .entry(dossier.to_path_buf())
        .or_insert_with(|| RapportAnalyste {
            synthese: String::new(),
            verifiees: vec![],
            invalides: vec![],
        }) = RapportAnalyste {
        synthese,
        verifiees,
        invalides,
    };
}

/// Indique si un rapport d’analyste est prêt à être transmis dans `dossier`.
pub fn a_rapport_pour(dossier: &Path) -> bool {
    DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(dossier)
}

/// Bloc injecté dans la consigne de l’agent `code` (`build`) ou `plan` pour transmettre le rapport vérifié.
pub fn consigne_relais(nom_agent: &str, dossier: &Path) -> Option<String> {
    if !matches!(nom_agent, "code" | "plan") {
        return None;
    }
    let garde = DERNIERS_RAPPORTS.lock().unwrap_or_else(|e| e.into_inner());
    let rapport = garde.get(dossier)?;
    let mut bloc = String::from(
        "\n\n# Rapport vérifié de l’analyste\nSynthèse transmise par l’agent `analyst` pour ce dossier, avec la vérification automatique des références `fichier:ligne` :\n",
    );
    if rapport.verifiees.is_empty() && rapport.invalides.is_empty() {
        bloc.push_str("- Aucune référence `fichier:ligne` citée.\n");
    } else {
        if !rapport.verifiees.is_empty() {
            bloc.push_str(&format!(
                "- Références vérifiées (✓) : {}\n",
                rapport.verifiees.join(", ")
            ));
        }
        for invalide in &rapport.invalides {
            bloc.push_str(&format!(
                "- Référence invalide : {invalide} (ne pas s’y fier sans relire avec fs_read ou fs_grep)\n"
            ));
        }
    }
    bloc.push_str("\nSynthèse de l’analyste :\n");
    bloc.push_str(&rapport.synthese);
    Some(bloc)
}

#[cfg(test)]
pub(crate) fn effacer_rapport_test(dossier: &Path) {
    DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(dossier);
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

    #[test]
    fn rapport_analyste_est_transmis_a_build_avec_verdicts() {
        let dir = std::env::temp_dir().join(format!("aichat-relais-{}", std::process::id()));
        effacer_rapport_test(&dir);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/lib.rs"), "fn un() {}\nfn deux() {}\n").unwrap();

        memoriser(
            "<think>réflexion interne</think>Le point d’entrée est dans src/lib.rs:2, pas dans src/lib.rs:99.",
            &dir,
        );
        assert!(a_rapport_pour(&dir));
        assert!(!a_rapport_pour(&dir.join("autre")));
        assert!(consigne_relais("analyst", &dir).is_none());

        let bloc = consigne_relais("code", &dir).expect("bloc attendu pour build/code");
        assert!(!bloc.contains("réflexion interne"), "{bloc}");
        assert!(bloc.contains("Références vérifiées (✓) : src/lib.rs:2"), "{bloc}");
        assert!(bloc.contains("✗ src/lib.rs:99 — ligne absente"), "{bloc}");
        assert!(bloc.contains("Le point d’entrée est dans src/lib.rs:2"), "{bloc}");
        assert!(consigne_relais("plan", &dir).is_some());
        assert!(consigne_relais("code", &dir.join("autre")).is_none());

        effacer_rapport_test(&dir);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
