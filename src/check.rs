//! Vérification automatique après chaque écriture de fichier de l’agent (commande `.check`).
//!
//! La commande est définie par l’utilisateur pour la session (`.check cargo check --locked --offline`),
//! elle n’est jamais active par défaut. Son résultat est renvoyé au modèle avec la réponse de l’outil d’écriture.

use std::path::Path;
use std::sync::Mutex;

/// Nombre maximal de lignes de sortie renvoyées au modèle.
const SORTIE_MAX: usize = 40;
/// Nombre maximal de lignes d’erreurs principales mises en avant en cas d’échec.
const ERREURS_CLES_MAX: usize = 8;

static COMMANDE: Mutex<Option<String>> = Mutex::new(None);

/// Commande de vérification active, s’il y en a une.
pub fn commande() -> Option<String> {
    COMMANDE.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

/// Définit (ou, avec `None`, désactive) la vérification après écriture.
pub fn definir(commande: Option<String>) {
    *COMMANDE.lock().unwrap_or_else(|e| e.into_inner()) = commande;
}

/// Lance la vérification si elle est active. Renvoie le code de retour et la fin de la sortie.
pub fn lancer() -> Option<String> {
    let commande = commande()?;
    let resultat = match crate::function::executer_commande(&commande) {
        Ok(resultat) => resultat,
        Err(err) => return Some(format!("Vérification impossible ({commande}) : {err:#}")),
    };
    let code = resultat["code"].as_i64().unwrap_or(-1);
    let brut = resultat["sortie"].as_str().unwrap_or("");
    let sortie: Vec<&str> = brut.lines().collect();
    let debut = sortie.len().saturating_sub(SORTIE_MAX);
    let mut texte = format!("Vérification `{commande}` après écriture : code {code}");
    if code != 0 {
        let erreurs = extraire_erreurs_cles(&sortie);
        if !erreurs.is_empty() {
            texte.push_str("\nErreurs principales :");
            for err in erreurs {
                texte.push_str("\n  ");
                texte.push_str(err);
            }
        }
    }
    for ligne in &sortie[debut..] {
        texte.push('\n');
        texte.push_str(ligne);
    }
    Some(texte)
}

/// Extrait les lignes de diagnostic du compilateur ou lanceur de tests (`error`, `-->`, `FAILED`).
fn extraire_erreurs_cles<'a>(lignes: &[&'a str]) -> Vec<&'a str> {
    let mut retenues = vec![];
    for ligne in lignes {
        let t = ligne.trim();
        let est_cle = t.starts_with("error")
            || t.starts_with("Error:")
            || t.starts_with("--> ")
            || t.starts_with("FAILED ")
            || t.ends_with("... FAILED")
            || t.contains("panicked at");
        if est_cle && !retenues.contains(&t) {
            retenues.push(t);
            if retenues.len() >= ERREURS_CLES_MAX {
                break;
            }
        }
    }
    retenues
}

/// Détecte la commande de vérification la plus adaptée au projet de `dossier`.
pub fn detecter_commande_auto(dossier: &Path) -> Option<String> {
    if dossier.join("Cargo.toml").exists() {
        return Some(if dossier.join("Cargo.lock").exists() {
            "cargo check --locked --offline".to_string()
        } else {
            "cargo check".to_string()
        });
    }
    if dossier.join("pyproject.toml").exists() || dossier.join("pytest.ini").exists() {
        return Some("pytest -q".to_string());
    }
    if dossier.join("go.mod").exists() {
        return Some("go test ./...".to_string());
    }
    if dossier.join("tsconfig.json").exists() {
        return Some("npx tsc --noEmit".to_string());
    }
    if dossier.join("package.json").exists() {
        return Some("npm test".to_string());
    }
    if dossier.join("Makefile").exists() {
        return Some("make check".to_string());
    }
    None
}

/// Texte de la commande `.check` (sans argument : état actuel ; `auto` : détection ; `off` : arrêt).
pub fn texte_commande(argument: Option<&str>) -> String {
    match argument.map(str::trim).filter(|a| !a.is_empty()) {
        None => match commande() {
            Some(commande) => format!("Vérification après écriture : {commande}"),
            None => "Vérification après écriture désactivée. Exemples : .check auto  ou  .check cargo check --locked --offline".to_string(),
        },
        Some("off") => {
            definir(None);
            "Vérification après écriture désactivée.".to_string()
        }
        Some("auto") => {
            let dossier = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("."));
            match detecter_commande_auto(&dossier) {
                Some(cmd) => {
                    definir(Some(cmd.clone()));
                    format!("✓ Vérification après écriture détectée et activée : {cmd}")
                }
                None => "Aucun projet standard détecté (Cargo.toml, pyproject.toml, go.mod, package.json…). Indiquez la commande : .check <commande>".to_string(),
            }
        }
        Some(commande) => {
            definir(Some(commande.to_string()));
            format!("Vérification après écriture : {commande}")
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn verification_active_renvoie_code_et_sortie() {
        definir(None);
        assert!(lancer().is_none());
        definir(Some("printf 'error[E0425]: symbole inconnu\\n  --> src/a.rs:12:5\\nok_verif\\n'; exit 2".to_string()));
        let texte = lancer().unwrap();
        assert!(texte.contains("code 2"));
        assert!(texte.contains("Erreurs principales :"), "{texte}");
        assert!(texte.contains("error[E0425]: symbole inconnu"), "{texte}");
        assert!(texte.contains("--> src/a.rs:12:5"), "{texte}");
        assert!(texte.contains("ok_verif"));
        assert_eq!(texte_commande(Some("off")), "Vérification après écriture désactivée.");
        assert!(commande().is_none());
        assert_eq!(
            detecter_commande_auto(Path::new(".")).as_deref(),
            Some("cargo check --locked --offline")
        );
    }
}
