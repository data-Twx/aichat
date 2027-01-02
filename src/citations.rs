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
static DERNIERS_PLANS: Mutex<BTreeMap<std::path::PathBuf, RapportAnalyste>> =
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
    if let Some(entree) = construire_rapport_verifie(reponse, dossier) {
        DERNIERS_RAPPORTS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(dossier.to_path_buf(), entree);
    }
}

/// Mémorise le dernier plan produit par l’agent `plan` (avec vérification de ses références `fichier:ligne`)
/// et alimente la liste `.todo` si aucune tâche non terminée n’est déjà active.
pub fn memoriser_plan(reponse: &str, dossier: &Path) {
    let Some(entree) = construire_rapport_verifie(reponse, dossier) else {
        return;
    };
    let taches_actives = crate::todo::taches();
    let aucune_en_attente =
        taches_actives.is_empty() || taches_actives.iter().all(|t| t.etat == crate::todo::Etat::Fait);
    if aucune_en_attente {
        let etapes = crate::todo::extraire_etapes_du_plan(&entree.synthese);
        if etapes.len() >= 2 {
            crate::todo::definir_pour_dossier(etapes, Some(dossier.to_path_buf()));
        }
    }
    DERNIERS_PLANS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(dossier.to_path_buf(), entree);
}

fn construire_rapport_verifie(reponse: &str, dossier: &Path) -> Option<RapportAnalyste> {
    let propre = crate::utils::strip_think_tag(reponse);
    let propre = propre.trim();
    if propre.is_empty() {
        return None;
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
    Some(RapportAnalyste {
        synthese,
        verifiees,
        invalides,
    })
}

/// Indique si un rapport d’analyste est prêt à être transmis dans `dossier`.
pub fn a_rapport_pour(dossier: &Path) -> bool {
    DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(dossier)
}

/// Indique si un plan d’action est prêt à être transmis dans `dossier`.
pub fn a_plan_pour(dossier: &Path) -> bool {
    DERNIERS_PLANS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .contains_key(dossier)
}

/// Commande `.plan` : affiche le plan actif, convertit ses étapes en `.todo` (`valider`), ou l’efface (`effacer`).
pub fn texte_commande_plan(argument: Option<&str>, dossier: &Path) -> String {
    match argument.map(str::trim).filter(|a| !a.is_empty()) {
        None => {
            let garde = DERNIERS_PLANS.lock().unwrap_or_else(|e| e.into_inner());
            let Some(plan) = garde.get(dossier) else {
                return "Aucun plan actif pour ce dossier. Passez sur l’agent `plan` (Tab) pour en produire un.".to_string();
            };
            let mut lignes = vec!["Plan d’action actif :".to_string()];
            if !plan.verifiees.is_empty() {
                lignes.push(format!("  ✓ Références vérifiées : {}", plan.verifiees.join(", ")));
            }
            for inv in &plan.invalides {
                lignes.push(format!("  {inv}"));
            }
            lignes.push(String::new());
            lignes.push(plan.synthese.clone());
            lignes.push(String::new());
            lignes.push(crate::todo::texte());
            lignes.join("\n")
        }
        Some("valider") => {
            let synthese = DERNIERS_PLANS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(dossier)
                .map(|p| p.synthese.clone());
            let Some(synthese) = synthese else {
                return "Aucun plan actif à convertir en tâches.".to_string();
            };
            let etapes = crate::todo::extraire_etapes_du_plan(&synthese);
            if etapes.is_empty() {
                return "Aucune étape numérotée (« 1. … ») trouvée dans le plan actif.".to_string();
            }
            let n = etapes.len();
            crate::todo::definir_pour_dossier(etapes, Some(dossier.to_path_buf()));
            format!("✓ {n} étape(s) du plan chargée(s) dans .todo.\n{}", crate::todo::texte())
        }
        Some("effacer") => {
            DERNIERS_PLANS
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .remove(dossier);
            "✓ Plan actif effacé pour ce dossier.".to_string()
        }
        Some(autre) => format!("Sous-commande inconnue : {autre}. Usage : .plan [valider|effacer]"),
    }
}

/// Bloc injecté dans la consigne de l’agent `code` (`build`) ou `plan` pour transmettre rapports et plan actif.
pub fn consigne_relais(nom_agent: &str, dossier: &Path) -> Option<String> {
    if !matches!(nom_agent, "code" | "plan") {
        return None;
    }
    let mut sortie = String::new();
    if let Some(rapport) = DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get(dossier)
        .cloned()
    {
        sortie.push_str(
            "\n\n# Rapport vérifié de l’analyste\nSynthèse transmise par l’agent `analyst` pour ce dossier, avec la vérification automatique des références `fichier:ligne` :\n",
        );
        ecrire_verdicts(&mut sortie, &rapport);
        sortie.push_str("\nSynthèse de l’analyste :\n");
        sortie.push_str(&rapport.synthese);
    }
    if nom_agent == "code" {
        if let Some(plan) = DERNIERS_PLANS
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(dossier)
            .cloned()
        {
            sortie.push_str(
                "\n\n# Plan d’action actif\nPlan transmis par l’agent `plan` pour ce dossier. Exécute les étapes dans l’ordre et vérifie le critère de chacune avant de passer à la suivante :\n",
            );
            ecrire_verdicts(&mut sortie, &plan);
            sortie.push_str("\nÉtapes du plan :\n");
            sortie.push_str(&plan.synthese);
        }
        if let Some(bloc_todo) = crate::todo::bloc_consigne_pour_build(dossier) {
            sortie.push_str(&bloc_todo);
        }
    }
    (!sortie.is_empty()).then_some(sortie)
}

fn ecrire_verdicts(sortie: &mut String, rapport: &RapportAnalyste) {
    if rapport.verifiees.is_empty() && rapport.invalides.is_empty() {
        sortie.push_str("- Aucune référence `fichier:ligne` citée.\n");
    } else {
        if !rapport.verifiees.is_empty() {
            sortie.push_str(&format!(
                "- Références vérifiées (✓) : {}\n",
                rapport.verifiees.join(", ")
            ));
        }
        for invalide in &rapport.invalides {
            sortie.push_str(&format!(
                "- Référence invalide : {invalide} (ne pas s’y fier sans relire avec fs_read ou fs_grep)\n"
            ));
        }
    }
}

#[cfg(test)]
pub(crate) fn effacer_rapport_test(dossier: &Path) {
    DERNIERS_RAPPORTS
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .remove(dossier);
    DERNIERS_PLANS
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

    #[test]
    fn plan_alimente_todo_et_se_transmet_a_build() {
        let _garde = crate::todo::VERROU_TEST_TODO.lock().unwrap_or_else(|e| e.into_inner());
        let dir = std::env::temp_dir().join(format!("aichat-plan-{}", std::process::id()));
        effacer_rapport_test(&dir);
        crate::todo::definir(vec![]);
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("src")).unwrap();
        std::fs::write(dir.join("src/a.rs"), "fn a() {}\n").unwrap();

        memoriser_plan(
            "1. Modifier src/a.rs:1 [Vérification : cargo check]\n2. Ajouter un test dans src/a.rs:99\n",
            &dir,
        );
        assert!(a_plan_pour(&dir));
        assert_eq!(crate::todo::avancement(), (0, 2));
        let relais = consigne_relais("code", &dir).unwrap();
        assert!(relais.contains("# Plan d’action actif"), "{relais}");
        assert!(relais.contains("Références vérifiées (✓) : src/a.rs:1"), "{relais}");
        assert!(relais.contains("✗ src/a.rs:99"), "{relais}");
        assert!(relais.contains("# Liste de tâches en cours"), "{relais}");

        assert!(texte_commande_plan(None, &dir).contains("Plan d’action actif"));
        assert!(texte_commande_plan(Some("effacer"), &dir).contains("effacé"));
        assert!(!a_plan_pour(&dir));
        crate::todo::definir(vec![]);
        let _ = std::fs::remove_dir_all(&dir);
    }
}
