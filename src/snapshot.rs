//! Points de retour Git avant les écritures de fichiers de l’agent, pour `.undo`.
//!
//! Aucune copie n’est écrite sur le disque : l’état du dépôt est un commit Git
//! créé par `git stash create` (ou `HEAD` si rien n’est modifié). Hors dépôt Git,
//! rien n’est enregistré.

use anyhow::{bail, Result};
use std::{
    path::{Path, PathBuf},
    process::Command,
    sync::{
        atomic::{AtomicU64, Ordering},
        Mutex,
    },
};

/// Nombre maximal de points de retour conservés en mémoire.
const PROFONDEUR_MAX: usize = 20;

/// Identifiant monotone du tour de demande utilisateur en cours (pour `.undo tour`).
static TOUR_SNAPSHOT: AtomicU64 = AtomicU64::new(1);

struct Point {
    /// Répertoire où s’exécute Git (celui du fichier écrit).
    dir: PathBuf,
    /// Commit représentant l’état du dépôt avant l’écriture.
    rev: String,
    /// Fichier créé par l’écriture : il sera supprimé à l’annulation.
    cree: Option<PathBuf>,
    /// Identifiant du tour utilisateur pendant lequel l’écriture a eu lieu.
    tour: u64,
}

static PILE: Mutex<Vec<Point>> = Mutex::new(Vec::new());

/// Marque le début d’un nouveau tour utilisateur pour regrouper ses écritures dans `.undo tour`.
pub fn nouveau_tour() {
    TOUR_SNAPSHOT.fetch_add(1, Ordering::Relaxed);
}

fn git(dir: &Path, args: &[&str]) -> Option<String> {
    let sortie = Command::new("git")
        .current_dir(dir)
        .args(args)
        .output()
        .ok()?;
    if !sortie.status.success() {
        return None;
    }
    Some(String::from_utf8_lossy(&sortie.stdout).trim().to_string())
}

fn dossier_de(chemin: &Path) -> PathBuf {
    match chemin.parent() {
        Some(parent) if !parent.as_os_str().is_empty() => parent.to_path_buf(),
        _ => PathBuf::from("."),
    }
}

/// Enregistre l’état du dépôt juste avant d’écrire `chemin`. Sans dépôt Git, ne fait rien.
pub fn avant_ecriture(chemin: &Path) {
    let dir = dossier_de(chemin);
    if git(&dir, &["rev-parse", "--is-inside-work-tree"]).is_none() {
        return;
    }
    // `git stash create` crée un commit avec les modifications suivies ; il est vide si rien n’a changé.
    let rev = git(
        &dir,
        &[
            "-c",
            "user.name=aichat-code",
            "-c",
            "user.email=aichat-code@localhost",
            "stash",
            "create",
        ],
    )
    .filter(|rev| !rev.is_empty())
    .or_else(|| git(&dir, &["rev-parse", "HEAD"]));
    let Some(rev) = rev else {
        return;
    };
    let cree = (!chemin.exists()).then(|| chemin.to_path_buf());
    let tour = TOUR_SNAPSHOT.load(Ordering::Relaxed);
    let mut pile = PILE.lock().unwrap_or_else(|e| e.into_inner());
    pile.push(Point { dir, rev, cree, tour });
    if pile.len() > PROFONDEUR_MAX {
        pile.remove(0);
    }
}

/// Nombre de points de retour disponibles.
pub fn nombre() -> usize {
    PILE.lock().unwrap_or_else(|e| e.into_inner()).len()
}

/// Commande `.undo` : sans argument annule la dernière écriture ; `.undo tour` annule tout le dernier tour.
pub fn texte_commande(argument: Option<&str>) -> String {
    match argument.map(str::trim).filter(|a| !a.is_empty()) {
        None => annuler_confirme(),
        Some("tour") => annuler_tour_confirme(),
        Some(autre) => format!("Sous-commande inconnue : {autre}. Usage : .undo [tour]"),
    }
}

/// Revient à l’état enregistré avant la dernière écriture. Demande confirmation.
pub fn annuler_confirme() -> String {
    let total = nombre();
    if total == 0 {
        return "Rien à annuler : aucune écriture d’outil enregistrée dans un dépôt Git.".to_string();
    }
    let question = format!(
        "Revenir à l’état d’avant la dernière écriture de l’agent ? Les modifications des fichiers suivis faites depuis seront perdues ({total} retour(s) possible(s))."
    );
    if !crate::function::confirmer(&question) {
        return "Annulation refusée.".to_string();
    }
    match annuler() {
        Ok(texte) => texte,
        Err(err) => format!("Erreur : {err:#}"),
    }
}

fn annuler_tour_confirme() -> String {
    let nb_tour = {
        let pile = PILE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(dernier) = pile.last() else {
            return "Rien à annuler : aucune écriture d’outil enregistrée dans un dépôt Git.".to_string();
        };
        let cible = dernier.tour;
        pile.iter().rev().take_while(|p| p.tour == cible && p.dir == dernier.dir).count()
    };
    let question = format!(
        "Annuler toutes les écritures du dernier tour de l’agent ({nb_tour} écriture(s)) ?"
    );
    if !crate::function::confirmer(&question) {
        return "Annulation refusée.".to_string();
    }
    match annuler_dernier_tour() {
        Ok(texte) => texte,
        Err(err) => format!("Erreur : {err:#}"),
    }
}

fn annuler_dernier_tour() -> Result<String> {
    let points = {
        let mut pile = PILE.lock().unwrap_or_else(|e| e.into_inner());
        let Some(dernier) = pile.last() else {
            return Ok("Rien à annuler.".to_string());
        };
        let cible = dernier.tour;
        let dossier = dernier.dir.clone();
        let mut lot = vec![];
        while pile.last().is_some_and(|p| p.tour == cible && p.dir == dossier) {
            if let Some(p) = pile.pop() {
                lot.push(p);
            }
        }
        lot
    };
    let nb = points.len();
    let plus_ancien = points.last().expect("au moins un point");
    let restauration = Command::new("git")
        .current_dir(&plus_ancien.dir)
        .args(["checkout", &plus_ancien.rev, "--", ":/"])
        .status()?;
    if !restauration.success() {
        bail!("Git n’a pas pu restaurer l’état {}", plus_ancien.rev);
    }
    let mut texte = format!(
        "✓ Tour annulé ({nb} écriture(s), retour à {}).",
        &plus_ancien.rev[..plus_ancien.rev.len().min(8)]
    );
    for point in &points {
        if let Some(cree) = &point.cree {
            if cree.exists() {
                std::fs::remove_file(cree)?;
                texte.push_str(&format!("\n✓ Fichier créé supprimé : {}", cree.display()));
            }
        }
    }
    Ok(texte)
}

fn annuler() -> Result<String> {
    let Some(point) = PILE.lock().unwrap_or_else(|e| e.into_inner()).pop() else {
        return Ok("Rien à annuler.".to_string());
    };
    let restauration = Command::new("git")
        .current_dir(&point.dir)
        .args(["checkout", &point.rev, "--", ":/"])
        .status()?;
    if !restauration.success() {
        bail!("Git n’a pas pu restaurer l’état {}", point.rev);
    }
    let mut texte = format!("✓ Dernière écriture annulée (retour à {}).", &point.rev[..point.rev.len().min(8)]);
    if let Some(cree) = &point.cree {
        if cree.exists() {
            std::fs::remove_file(cree)?;
            texte.push_str(&format!("\n✓ Fichier créé supprimé : {}", cree.display()));
        }
    }
    Ok(texte)
}

/// Résumé Git d’un fichier écrit par l’agent : « +A −D », ou « nouveau fichier ».
/// Renvoie `None` hors dépôt Git ou sans changement.
pub fn resume_fichier(chemin: &Path) -> Option<String> {
    let dir = dossier_de(chemin);
    let chemin_str = chemin.to_str()?;
    if let Some(sortie) = git(&dir, &["diff", "--numstat", "--", chemin_str]) {
        let mut champs = sortie.split_whitespace();
        if let (Some(ajouts), Some(suppressions)) = (champs.next(), champs.next()) {
            return Some(format!("+{ajouts} −{suppressions}"));
        }
    }
    let statut = git(&dir, &["status", "--porcelain", "--", chemin_str])?;
    statut.starts_with("??").then(|| "nouveau fichier".to_string())
}

/// Texte de la commande `.diff` : résumé puis patch (80 lignes au plus).
pub fn diff_depot() -> String {
    let dir = match std::env::current_dir() {
        Ok(dir) => dir,
        Err(_) => return "Dossier courant introuvable.".to_string(),
    };
    let Some(resume) = git(&dir, &["diff", "--stat"]) else {
        return "Pas de dépôt Git dans le dossier courant.".to_string();
    };
    if resume.is_empty() {
        return "Aucune modification suivie depuis le dernier commit.".to_string();
    }
    let patch = git(&dir, &["diff"]).unwrap_or_default();
    let lignes: Vec<&str> = patch.lines().collect();
    let mut texte = vec![resume, "┌ diff".to_string()];
    texte.extend(lignes.iter().take(80).map(|l| format!("│ {l}")));
    texte.push("└".to_string());
    if lignes.len() > 80 {
        texte.push(format!("… {} lignes de patch masquées", lignes.len() - 80));
    }
    texte.join("\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Dossier temporaire unique, hors du dépôt du projet (pas de dépendance supplémentaire).
    fn dossier_temporaire(nom: &str) -> PathBuf {
        let horodatage = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let dir = std::env::temp_dir().join(format!("aichat-code-{nom}-{}-{horodatage}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn git_disponible() -> bool {
        Command::new("git").arg("--version").output().is_ok()
    }

    fn git_test(dir: &Path, args: &[&str]) {
        let statut = Command::new("git")
            .current_dir(dir)
            .args(["-c", "user.name=test", "-c", "user.email=test@localhost"])
            .args(args)
            .status()
            .unwrap();
        assert!(statut.success(), "git {args:?} a échoué");
    }

    #[test]
    fn annulation_restaure_fichier_suivi_et_supprime_fichier_cree() {
        if !git_disponible() {
            return;
        }
        let dir_temp = dossier_temporaire("annulation");
        let dir = dir_temp.as_path();
        git_test(dir, &["init", "-q"]);
        let a = dir.join("a.txt");
        std::fs::write(&a, "v1").unwrap();
        git_test(dir, &["add", "a.txt"]);
        git_test(dir, &["commit", "-q", "-m", "init"]);

        // Écriture 1 : modification de a.txt.
        avant_ecriture(&a);
        std::fs::write(&a, "v2").unwrap();
        // Écriture 2 : création de b.txt.
        let b = dir.join("b.txt");
        avant_ecriture(&b);
        std::fs::write(&b, "nouveau").unwrap();

        // Première annulation : b.txt disparaît, a.txt garde v2.
        annuler().unwrap();
        assert!(!b.exists());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v2");

        // Seconde annulation : a.txt revient à v1.
        annuler().unwrap();
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1");

        // Annulation d’un tour complet (2 écritures regroupées dans le même tour).
        nouveau_tour();
        avant_ecriture(&a);
        std::fs::write(&a, "v3").unwrap();
        let c = dir.join("c.txt");
        avant_ecriture(&c);
        std::fs::write(&c, "cree_tour").unwrap();
        annuler_dernier_tour().unwrap();
        assert!(!c.exists());
        assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1");

        let _ = std::fs::remove_dir_all(&dir_temp);
    }

    #[test]
    fn resume_fichier_compte_les_lignes_modifiees() {
        if !git_disponible() {
            return;
        }
        let dir_temp = dossier_temporaire("resume");
        let dir = dir_temp.as_path();
        git_test(dir, &["init", "-q"]);
        let a = dir.join("a.txt");
        std::fs::write(&a, "un\ndeux\n").unwrap();
        git_test(dir, &["add", "a.txt"]);
        git_test(dir, &["commit", "-q", "-m", "init"]);
        std::fs::write(&a, "un\ntrois\nquatre\n").unwrap();
        assert_eq!(resume_fichier(&a).as_deref(), Some("+2 −1"));
        let nouveau = dir.join("b.txt");
        std::fs::write(&nouveau, "x").unwrap();
        assert_eq!(resume_fichier(&nouveau).as_deref(), Some("nouveau fichier"));
        let _ = std::fs::remove_dir_all(&dir_temp);
    }

    #[test]
    fn hors_depot_git_rien_n_est_enregistre() {
        if !git_disponible() {
            return;
        }
        let dir_temp = dossier_temporaire("hors-depot");
        let fichier = dir_temp.join("x.txt");
        avant_ecriture(&fichier);
        // Hors dépôt : aucun point ajouté pour ce dossier (les autres tests utilisent d’autres dossiers).
        assert!(!PILE
            .lock()
            .unwrap()
            .iter()
            .any(|p| p.dir == dir_temp));
        let _ = std::fs::remove_dir_all(&dir_temp);
    }
}
