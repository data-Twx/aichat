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

static TACHES: Mutex<Vec<Tache>> = Mutex::new(Vec::new());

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

/// Remplace la liste courante.
pub fn definir(taches: Vec<Tache>) {
    *TACHES.lock().unwrap_or_else(|e| e.into_inner()) = taches;
}

/// Copie de la liste courante (panneau du TUI).
pub fn taches() -> Vec<Tache> {
    TACHES.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Nombre de tâches terminées et total.
pub fn avancement() -> (usize, usize) {
    let taches = TACHES.lock().unwrap_or_else(|e| e.into_inner());
    let fait = taches.iter().filter(|t| t.etat == Etat::Fait).count();
    (fait, taches.len())
}

/// Texte affiché par `.todo`.
pub fn texte() -> String {
    let taches = TACHES.lock().unwrap_or_else(|e| e.into_inner()).clone();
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
        definir(analyser("- [x] un\n- [ ] deux").unwrap());
        assert_eq!(avancement(), (1, 2));
        assert!(texte().contains("☑ un"));
        assert!(texte().contains("☐ deux"));
        definir(vec![]);
        assert_eq!(avancement(), (0, 0));
    }
}
