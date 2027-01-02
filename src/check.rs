//! Vérification automatique après chaque écriture de fichier de l’agent (commande `.check`).
//!
//! La commande est définie par l’utilisateur pour la session (`.check cargo check --locked --offline`),
//! elle n’est jamais active par défaut. Son résultat est renvoyé au modèle avec la réponse de l’outil d’écriture.

use std::sync::Mutex;

/// Nombre maximal de lignes de sortie renvoyées au modèle.
const SORTIE_MAX: usize = 40;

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
    let sortie: Vec<&str> = resultat["sortie"].as_str().unwrap_or("").lines().collect();
    let debut = sortie.len().saturating_sub(SORTIE_MAX);
    let mut texte = format!("Vérification `{commande}` après écriture : code {code}");
    for ligne in &sortie[debut..] {
        texte.push('\n');
        texte.push_str(ligne);
    }
    Some(texte)
}

/// Texte de la commande `.check` (sans argument : état actuel).
pub fn texte_commande(argument: Option<&str>) -> String {
    match argument.map(str::trim).filter(|a| !a.is_empty()) {
        None => match commande() {
            Some(commande) => format!("Vérification après écriture : {commande}"),
            None => "Vérification après écriture désactivée. Exemple : .check cargo check --locked --offline".to_string(),
        },
        Some("off") => {
            definir(None);
            "Vérification après écriture désactivée.".to_string()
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
        definir(Some("echo ok_verif; exit 2".to_string()));
        let texte = lancer().unwrap();
        assert!(texte.contains("code 2"));
        assert!(texte.contains("ok_verif"));
        assert_eq!(texte_commande(Some("off")), "Vérification après écriture désactivée.");
        assert!(commande().is_none());
    }
}
