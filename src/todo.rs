//! Liste de tâches de l’agent : outil `todo` (mise à jour par le modèle) et commande `.todo`.
//!
//! Format attendu, une tâche par ligne :
//! `- [ ] à faire`, `- [~] en cours`, `- [x] fait`.

use anyhow::{bail, Result};
use std::sync::Mutex;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Etat {
    AFaire,
    EnCours,
    Fait,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Tache {
    pub etat: Etat,
    pub texte: String,
}

#[derive(Default)]
struct EtatTodo {
    dossier: Option<std::path::PathBuf>,
    taches: Vec<Tache>,
}

static TACHES: Mutex<EtatTodo> = Mutex::new(EtatTodo {
    dossier: None,
    taches: Vec::new(),
});

/// Lit une liste au format attendu. Une ligne mal formée est une erreur renvoyée au modèle.
pub fn analyser(liste: &str) -> Result<Vec<Tache>> {
    let mut taches = vec![];
    for ligne in liste.lines().map(str::trim).filter(|ligne| !ligne.is_empty()) {
        let ligne = ligne.strip_prefix("- ").unwrap_or(ligne);
        let (etat, reste) = if let Some(reste) = ligne.strip_prefix("[ ]") {
            (Etat::AFaire, reste)
        } else if let Some(reste) = ligne.strip_prefix("[~]") {
            (Etat::EnCours, reste)
        } else if let Some(reste) = ligne.strip_prefix("[x]").or_else(|| ligne.strip_prefix("[X]")) {
            (Etat::Fait, reste)
        } else {
            bail!("Ligne de tâche invalide (attendu « - [ ] », « - [~] » ou « - [x] ») : {ligne}");
        };
        let texte = reste.trim();
        if texte.is_empty() {
            bail!("Tâche sans texte : {ligne}");
        }
        taches.push(Tache {
            etat,
            texte: texte.to_string(),
        });
    }
    Ok(taches)
}

/// Remplace la liste courante (associée au dossier courant).
pub fn definir(taches: Vec<Tache>) {
    definir_pour_dossier(taches, std::env::current_dir().ok());
}

/// Remplace la liste courante pour un dossier précis.
pub fn definir_pour_dossier(taches: Vec<Tache>, dossier: Option<std::path::PathBuf>) {
    *TACHES.lock().unwrap_or_else(|e| e.into_inner()) = EtatTodo { dossier, taches };
}

/// Copie de la liste courante (panneau du TUI).
pub fn taches() -> Vec<Tache> {
    TACHES.lock().unwrap_or_else(|e| e.into_inner()).taches.clone()
}

/// Nombre de tâches terminées et total.
pub fn avancement() -> (usize, usize) {
    let garde = TACHES.lock().unwrap_or_else(|e| e.into_inner());
    let fait = garde.taches.iter().filter(|t| t.etat == Etat::Fait).count();
    (fait, garde.taches.len())
}

/// Texte affiché par `.todo`.
pub fn texte() -> String {
    let taches = taches();
    if taches.is_empty() {
        return "Aucune tâche : l’agent n’a pas encore défini de liste.".to_string();
    }
    let fait = taches.iter().filter(|t| t.etat == Etat::Fait).count();
    let mut lignes = vec![format!("Tâches ({fait}/{} terminées) :", taches.len())];
    for tache in &taches {
        let marque = match tache.etat {
            Etat::AFaire => "☐",
            Etat::EnCours => "◐",
            Etat::Fait => "☑",
        };
        lignes.push(format!("  {marque} {}", tache.texte));
    }
    lignes.join("\n")
}

/// Extrait les étapes numérotées de premier niveau (« 1. … », « 2) … ») d’un plan en tâches à faire.
pub fn extraire_etapes_du_plan(plan: &str) -> Vec<Tache> {
    let mut etapes = vec![];
    for ligne in plan.lines() {
        let trim = ligne.trim_start();
        // Ignorer les sous-listes indentées de plus de 2 espaces.
        if ligne.len() - trim.len() > 2 {
            continue;
        }
        let chiffres: String = trim.chars().take_while(|c| c.is_ascii_digit()).collect();
        if chiffres.is_empty() {
            continue;
        }
        let reste = &trim[chiffres.len()..];
        let Some(apres_sep) = reste.strip_prefix(". ").or_else(|| reste.strip_prefix(") ")) else {
            continue;
        };
        let propre = apres_sep
            .trim()
            .replace("**", "")
            .chars()
            .take(160)
            .collect::<String>();
        let propre = propre.trim().to_string();
        if !propre.is_empty() {
            etapes.push(Tache {
                etat: Etat::AFaire,
                texte: propre,
            });
        }
    }
    etapes
}

/// Bloc prêt à injecter dans la consigne système de `build` quand des tâches sont en cours dans `dossier`.
pub fn bloc_consigne_pour_build(dossier: &std::path::Path) -> Option<String> {
    let liste = {
        let garde = TACHES.lock().unwrap_or_else(|e| e.into_inner());
        if garde.dossier.as_deref() != Some(dossier) || garde.taches.is_empty() {
            return None;
        }
        garde.taches.clone()
    };
    let fait = liste.iter().filter(|t| t.etat == Etat::Fait).count();
    let mut bloc = format!(
        "\n\n# Liste de tâches en cours ({fait}/{} terminées)\nMets à jour l’avancement avec l’outil `todo` (`- [~]` au démarrage d’une étape, `- [x]` une fois vérifiée) :\n",
        liste.len()
    );
    for t in &liste {
        let case = match t.etat {
            Etat::AFaire => "- [ ]",
            Etat::EnCours => "- [~]",
            Etat::Fait => "- [x]",
        };
        bloc.push_str(&format!("{case} {}\n", t.texte));
    }
    Some(bloc)
}

#[cfg(test)]
pub(crate) static VERROU_TEST_TODO: Mutex<()> = Mutex::new(());

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn analyse_les_trois_etats_et_rejette_les_lignes_invalides() {
        let taches = analyser("- [ ] écrire le test\n- [~] coder\n- [x] compiler").unwrap();
        assert_eq!(taches.len(), 3);
        assert_eq!(taches[0].etat, Etat::AFaire);
        assert_eq!(taches[1].etat, Etat::EnCours);
        assert_eq!(taches[2].etat, Etat::Fait);
        assert!(analyser("- truc sans case").is_err());
        assert!(analyser("- [ ]   ").is_err());
    }

    #[test]
    fn definir_remplace_la_liste_et_compte_les_terminees() {
        let _garde = VERROU_TEST_TODO.lock().unwrap_or_else(|e| e.into_inner());
        definir(analyser("- [x] un\n- [ ] deux").unwrap());
        assert_eq!(avancement(), (1, 2));
        assert!(texte().contains("☑ un"));
        assert!(texte().contains("☐ deux"));
        definir(vec![]);
        assert_eq!(avancement(), (0, 0));
    }

    #[test]
    fn extrait_les_etapes_numerotees_d_un_plan() {
        let plan = "# Plan\n1. **src/a.rs:10** — Ajouter la structure [Vérification : cargo check]\n   1. détail interne ignoré\n2) Mettre à jour le test dans src/b.rs:20\n";
        let etapes = extraire_etapes_du_plan(plan);
        assert_eq!(etapes.len(), 2);
        assert!(etapes[0].texte.starts_with("src/a.rs:10 — Ajouter la structure"));
        assert!(etapes[1].texte.starts_with("Mettre à jour le test"));
    }
}
