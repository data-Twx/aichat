//! Mémoire persistante par projet : quelques notes durables par dépôt, rangées dans
//! `~/.config/aichat/projets/` (jamais dans le dépôt lui-même).
//! La détection des secrets est indicative et ne garantit pas leur absence.

use anyhow::{bail, Context, Result};
use std::{
    fs,
    path::{Path, PathBuf},
};

/// Plafonds pour garder la mémoire petite et injectable dans la consigne.
const NOTES_MAX: usize = 80;
const CARACTERES_MAX: usize = 6000;
const NOTE_LONGUEUR_MAX: usize = 500;

/// Motifs qui signalent un secret probable : la note est refusée.
const MOTIFS_SECRETS: [&str; 10] = [
    "sk-",
    "ghp_",
    "github_pat_",
    "AKIA",
    "Bearer ",
    "-----BEGIN ",
    "api_key",
    "apikey",
    "password=",
    "secret=",
];

/// Vrai si le texte ressemble à une clé, un jeton ou un mot de passe.
pub fn contient_secret_probable(texte: &str) -> bool {
    let bas = texte.to_ascii_lowercase();
    MOTIFS_SECRETS.iter().any(|m| texte.contains(m) || bas.contains(&m.to_ascii_lowercase()))
        || bas.contains("token=")
}

/// Fichier de mémoire d'un dossier de projet, sous `base` (nom lisible + empreinte du chemin).
pub fn fichier_pour(base: &Path, dossier: &Path) -> PathBuf {
    let nom: String = dossier
        .file_name()
        .map(|n| n.to_string_lossy().chars().filter(|c| c.is_alphanumeric() || *c == '-' || *c == '_').collect())
        .unwrap_or_default();
    let nom = if nom.is_empty() { "projet".to_string() } else { nom };
    // Empreinte FNV-1a 64 bits du chemin absolu : deux projets homonymes ne se mélangent pas.
    let mut empreinte: u64 = 0xcbf29ce484222325;
    for octet in dossier.display().to_string().bytes() {
        empreinte ^= u64::from(octet);
        empreinte = empreinte.wrapping_mul(0x100000001b3);
    }
    base.join(format!("{nom}-{empreinte:016x}.md"))
}

/// Notes actuelles (une par ligne commençant par « - »).
pub fn lire_notes(base: &Path, dossier: &Path) -> Vec<String> {
    let Ok(texte) = fs::read_to_string(fichier_pour(base, dossier)) else {
        return vec![];
    };
    texte
        .lines()
        .filter_map(|l| l.strip_prefix("- ").map(|s| s.trim().to_string()))
        .filter(|s| !s.is_empty())
        .collect()
}

fn ecrire_notes(base: &Path, dossier: &Path, notes: &[String]) -> Result<()> {
    let fichier = fichier_pour(base, dossier);
    if let Some(parent) = fichier.parent() {
        fs::create_dir_all(parent).context("Impossible de créer le dossier de mémoire")?;
    }
    let mut corps = format!("# Mémoire du projet {}\n\n", dossier.display());
    for note in notes {
        corps.push_str(&format!("- {note}\n"));
    }
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
        let mut sortie = fs::OpenOptions::new().write(true).create(true).mode(0o600)
            .open(&fichier).with_context(|| format!("Impossible d’ouvrir {}", fichier.display()))?;
        sortie.set_permissions(fs::Permissions::from_mode(0o600))?;
        sortie.set_len(0)?;
        sortie.write_all(corps.as_bytes())?;
    }
    #[cfg(not(unix))]
    fs::write(&fichier, corps).with_context(|| format!("Impossible d’écrire {}", fichier.display()))?;
    Ok(())
}

fn valider_note(note: &str) -> Result<String> {
    let propre: String = note.split_whitespace().collect::<Vec<_>>().join(" ");
    if propre.is_empty() {
        bail!("note vide");
    }
    if propre.chars().count() > NOTE_LONGUEUR_MAX {
        bail!("note trop longue ({NOTE_LONGUEUR_MAX} caractères au maximum)");
    }
    if contient_secret_probable(&propre) {
        bail!("note refusée : elle ressemble à un secret (clé, jeton ou mot de passe)");
    }
    Ok(propre)
}

fn total_caracteres(notes: &[String]) -> usize {
    notes.iter().map(|n| n.chars().count() + 3).sum()
}

/// Ajoute une note (dédupliquée). Renvoie un message court pour le modèle ou l'utilisateur.
pub fn noter(base: &Path, dossier: &Path, note: &str) -> Result<String> {
    let propre = valider_note(note)?;
    let mut notes = lire_notes(base, dossier);
    if notes.iter().any(|n| *n == propre) {
        return Ok("Note déjà présente.".into());
    }
    notes.push(propre);
    while notes.len() > NOTES_MAX || total_caracteres(&notes) > CARACTERES_MAX {
        notes.remove(0);
    }
    ecrire_notes(base, dossier, &notes)?;
    Ok(format!("Note enregistrée ({} note(s)).", notes.len()))
}

/// Remplace toutes les notes par une fiche synthétique (une note par ligne, séparées par « \n »).
pub fn remplacer(base: &Path, dossier: &Path, fiche: &str) -> Result<String> {
    let mut notes = vec![];
    for ligne in fiche.lines().map(str::trim).filter(|l| !l.is_empty()) {
        let ligne = ligne.trim_start_matches("- ");
        notes.push(valider_note(ligne)?);
    }
    if notes.is_empty() {
        bail!("fiche vide : utilisez effacer pour vider la mémoire");
    }
    while notes.len() > NOTES_MAX || total_caracteres(&notes) > CARACTERES_MAX {
        notes.remove(0);
    }
    ecrire_notes(base, dossier, &notes)?;
    Ok(format!("Mémoire remplacée ({} note(s)).", notes.len()))
}

/// Efface la mémoire de ce projet.
pub fn effacer(base: &Path, dossier: &Path) -> Result<String> {
    let fichier = fichier_pour(base, dossier);
    if fichier.exists() {
        fs::remove_file(&fichier).context("Impossible d’effacer la mémoire du projet")?;
        return Ok("Mémoire du projet effacée.".into());
    }
    Ok("Aucune mémoire pour ce projet.".into())
}

/// Bloc injecté dans la consigne système, ou None si la mémoire est vide.
pub fn bloc_consigne(base: &Path, dossier: &Path) -> Option<String> {
    let notes = lire_notes(base, dossier);
    if notes.is_empty() {
        return None;
    }
    let liste: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
    Some(format!(
        "\n\n# Mémoire persistante du projet\nNotes consignées lors de sessions précédentes (indicatives : vérifiez-les avec les outils avant de vous y fier).\n{}",
        liste.join("\n")
    ))
}

/// Texte de la commande `.memoire` : liste, `noter <texte>` ou `effacer`.
pub fn texte_commande(args: Option<&str>) -> String {
    let dossier = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let store = dossier_stockage();
    let args = args.map(str::trim).unwrap_or("");
    let resultat = if args.is_empty() {
        let notes = lire_notes(&store, &dossier);
        if notes.is_empty() {
            return "Mémoire vide pour ce projet. Ajoutez une note avec .memoire noter <texte>.".into();
        }
        let liste: Vec<String> = notes.iter().map(|n| format!("- {n}")).collect();
        return format!("Mémoire du projet ({} note(s)) :\n{}", notes.len(), liste.join("\n"));
    } else if args == "effacer" {
        effacer(&store, &dossier)
    } else if let Some(texte) = args.strip_prefix("noter ") {
        noter(&store, &dossier, texte)
    } else {
        return "Utilisation : .memoire | .memoire noter <texte> | .memoire effacer".into();
    };
    match resultat {
        Ok(message) => message,
        Err(err) => format!("Erreur : {err:#}"),
    }
}

/// Dossier de stockage réel : `<config>/projets`.
pub fn dossier_stockage() -> PathBuf {
    crate::config::Config::config_dir().join("projets")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(nom: &str) -> (PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("aichat-memoire-{nom}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&base);
        let projet = base.join("mon-projet");
        fs::create_dir_all(&projet).unwrap();
        (base.join("store"), projet)
    }

    #[test]
    fn refuse_les_secrets_probables() {
        assert!(contient_secret_probable("clé sk-abc123"));
        assert!(contient_secret_probable("Authorization: Bearer xyz"));
        assert!(contient_secret_probable("token=abcdef"));
        assert!(!contient_secret_probable("Le module parseur utilise nom_ref"));
    }

    #[test]
    fn noter_dedupe_lire_et_effacer() {
        let (store, projet) = temp("cycle");
        noter(&store, &projet, "Tests : cargo test --locked --offline").unwrap();
        assert_eq!(noter(&store, &projet, "Tests : cargo test --locked --offline").unwrap(), "Note déjà présente.");
        assert_eq!(lire_notes(&store, &projet).len(), 1);
        assert!(bloc_consigne(&store, &projet).unwrap().contains("cargo test"));
        assert!(noter(&store, &projet, "mot de passe password=hunter2").is_err());
        assert_eq!(effacer(&store, &projet).unwrap(), "Mémoire du projet effacée.");
        assert!(bloc_consigne(&store, &projet).is_none());
        let _ = fs::remove_dir_all(store.parent().unwrap());
    }

    #[test]
    fn remplacer_reecrit_la_fiche() {
        let (store, projet) = temp("remplace");
        noter(&store, &projet, "ancienne note").unwrap();
        remplacer(&store, &projet, "- Architecture : TUI ratatui\n- Piège : fs_edit exige le texte exact").unwrap();
        assert_eq!(lire_notes(&store, &projet), vec!["Architecture : TUI ratatui", "Piège : fs_edit exige le texte exact"]);
        let _ = fs::remove_dir_all(store.parent().unwrap());
    }

    #[test]
    fn fichiers_distincts_pour_deux_projets_homonymes() {
        let base = Path::new("/tmp/x");
        let a = fichier_pour(base, Path::new("/a/app"));
        let b = fichier_pour(base, Path::new("/b/app"));
        assert_ne!(a, b);
    }
}
