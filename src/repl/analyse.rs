//! Analyse locale d’un dossier de projet, lancée au démarrage d’une session.
//!
//! Aucun appel de modèle : seuls les noms de fichiers, les fichiers de
//! manifeste connus et le début du README sont lus.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;

/// Dossiers ignorés pendant le parcours (générés, dépendances, VCS).
const DOSSIERS_IGNORES: [&str; 9] = [
    ".git",
    "target",
    "node_modules",
    ".venv",
    "venv",
    "__pycache__",
    "dist",
    "build",
    ".ua",
];

/// Fichiers de manifeste et technologie associée.
const MANIFESTES: [(&str, &str); 12] = [
    ("Cargo.toml", "Rust (Cargo)"),
    ("package.json", "Node.js"),
    ("pyproject.toml", "Python"),
    ("requirements.txt", "Python"),
    ("setup.py", "Python"),
    ("go.mod", "Go"),
    ("pom.xml", "Java (Maven)"),
    ("build.gradle", "Java/Kotlin (Gradle)"),
    ("Gemfile", "Ruby"),
    ("composer.json", "PHP"),
    ("CMakeLists.txt", "C/C++ (CMake)"),
    ("Dockerfile", "Docker"),
];

/// Profondeur maximale et nombre maximal de fichiers parcourus.
const PROFONDEUR_MAX: usize = 4;
const FICHIERS_MAX: usize = 5000;

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Analyse {
    pub nom: String,
    pub technologies: Vec<&'static str>,
    pub titre_readme: Option<String>,
    pub instructions: Vec<String>,
    pub fichiers: usize,
    pub extensions: Vec<(String, usize)>,
    pub contenu: Vec<String>,
}

/// Analyse le dossier donné. Les erreurs de lecture sont ignorées.
pub fn analyser(dossier: &Path) -> Analyse {
    let mut analyse = Analyse {
        nom: dossier
            .file_name()
            .map(|nom| nom.to_string_lossy().into_owned())
            .unwrap_or_else(|| dossier.display().to_string()),
        ..Default::default()
    };

    let mut extensions: BTreeMap<String, usize> = BTreeMap::new();
    let mut compteur = 0usize;
    parcourir(
        dossier,
        0,
        &mut |chemin| {
            if let Some(extension) = chemin.extension() {
                *extensions
                    .entry(extension.to_string_lossy().to_lowercase())
                    .or_default() += 1;
            }
        },
        &mut compteur,
    );
    analyse.fichiers = compteur;

    let mut classement: Vec<(String, usize)> = extensions.into_iter().collect();
    classement.sort_by(|a, b| b.1.cmp(&a.1).then(a.0.cmp(&b.0)));
    classement.truncate(5);
    analyse.extensions = classement;

    for (fichier, technologie) in MANIFESTES {
        if dossier.join(fichier).is_file() && !analyse.technologies.contains(&technologie) {
            analyse.technologies.push(technologie);
        }
    }

    analyse.titre_readme = ["README.md", "README"]
        .iter()
        .find_map(|nom| lire_debut(&dossier.join(nom)))
        .and_then(|texte| {
            texte
                .lines()
                .find(|ligne| ligne.starts_with('#'))
                .map(|ligne| ligne.trim_start_matches('#').trim().to_string())
        })
        .filter(|titre| !titre.is_empty());

    analyse.instructions = ["AGENTS.md", "CLAUDE.md"]
        .iter()
        .filter(|nom| dossier.join(nom).is_file())
        .map(|nom| nom.to_string())
        .collect();

    analyse.contenu = entrees_niveau_racine(dossier);
    analyse
}

/// Lignes d’affichage de l’analyse pour l’historique du TUI.
pub fn lignes(analyse: &Analyse) -> Vec<String> {
    let mut lignes = vec![format!("Analyse du dossier « {} »", analyse.nom)];
    let technologies = if analyse.technologies.is_empty() {
        "non détecté".to_string()
    } else {
        analyse.technologies.join(", ")
    };
    lignes.push(format!("  Technologies : {technologies}"));
    lignes.push(format!(
        "  README : {}",
        analyse.titre_readme.as_deref().unwrap_or("absent")
    ));
    let instructions = if analyse.instructions.is_empty() {
        "aucune".to_string()
    } else {
        analyse.instructions.join(", ")
    };
    lignes.push(format!("  Instructions : {instructions}"));
    lignes.push(format!("  Fichiers : {}", analyse.fichiers));
    if !analyse.extensions.is_empty() {
        let extensions: Vec<String> = analyse
            .extensions
            .iter()
            .map(|(extension, nombre)| format!("{extension} ({nombre})"))
            .collect();
        lignes.push(format!("  Extensions : {}", extensions.join(", ")));
    }
    if !analyse.contenu.is_empty() {
        lignes.push(format!("  Contenu : {}", analyse.contenu.join(", ")));
    }
    lignes
}

fn parcourir(dossier: &Path, profondeur: usize, visite: &mut dyn FnMut(&Path), compteur: &mut usize) {
    if profondeur > PROFONDEUR_MAX {
        return;
    }
    let Ok(lecture) = fs::read_dir(dossier) else {
        return;
    };
    for entree in lecture.filter_map(Result::ok) {
        if *compteur >= FICHIERS_MAX {
            return;
        }
        let nom = entree.file_name().to_string_lossy().into_owned();
        if nom.starts_with('.') || DOSSIERS_IGNORES.contains(&nom.as_str()) {
            continue;
        }
        let chemin = entree.path();
        if chemin.is_dir() {
            parcourir(&chemin, profondeur + 1, &mut *visite, compteur);
        } else if chemin.is_file() {
            *compteur += 1;
            visite(&chemin);
        }
    }
}

fn entrees_niveau_racine(dossier: &Path) -> Vec<String> {
    let Ok(lecture) = fs::read_dir(dossier) else {
        return vec![];
    };
    let mut entrees: Vec<String> = lecture
        .filter_map(Result::ok)
        .filter_map(|entree| {
            let nom = entree.file_name().to_string_lossy().into_owned();
            if nom.starts_with('.') || DOSSIERS_IGNORES.contains(&nom.as_str()) {
                None
            } else if entree.path().is_dir() {
                Some(format!("{nom}/"))
            } else {
                Some(nom)
            }
        })
        .collect();
    entrees.sort_unstable();
    entrees.truncate(15);
    entrees
}

/// Lit au plus 4 Ko d’un fichier texte (le début suffit pour le titre).
fn lire_debut(chemin: &Path) -> Option<String> {
    let octets = fs::read(chemin).ok()?;
    let debut = &octets[..octets.len().min(4096)];
    Some(String::from_utf8_lossy(debut).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dossier_temporaire(nom: &str) -> std::path::PathBuf {
        let dossier = std::env::temp_dir().join(format!("analyse-{nom}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dossier);
        fs::create_dir_all(dossier.join("src")).unwrap();
        fs::create_dir_all(dossier.join("target/debug")).unwrap();
        fs::write(dossier.join("Cargo.toml"), "[package]\n").unwrap();
        fs::write(dossier.join("README.md"), "Intro\n# Projet démo\nSuite\n").unwrap();
        fs::write(dossier.join("AGENTS.md"), "consignes").unwrap();
        fs::write(dossier.join("src/main.rs"), "fn main() {}").unwrap();
        fs::write(dossier.join("src/lib.rs"), "").unwrap();
        fs::write(dossier.join("target/debug/ignore.rs"), "").unwrap();
        dossier
    }

    #[test]
    fn detects_technologies_readme_title_and_instructions() {
        let dossier = dossier_temporaire("detect");
        let analyse = analyser(&dossier);
        assert_eq!(analyse.technologies, vec!["Rust (Cargo)"]);
        assert_eq!(analyse.titre_readme.as_deref(), Some("Projet démo"));
        assert_eq!(analyse.instructions, vec!["AGENTS.md"]);
        fs::remove_dir_all(&dossier).unwrap();
    }

    #[test]
    fn ignores_generated_directories_when_counting() {
        let dossier = dossier_temporaire("count");
        let analyse = analyser(&dossier);
        assert_eq!(analyse.fichiers, 5);
        assert!(analyse.extensions.contains(&("rs".to_string(), 2)));
        assert!(analyse.extensions.contains(&("md".to_string(), 2)));
        assert!(!analyse.contenu.iter().any(|entree| entree.starts_with("target")));
        assert!(analyse.contenu.contains(&"src/".to_string()));
        fs::remove_dir_all(&dossier).unwrap();
    }

    #[test]
    fn empty_folder_reports_missing_elements() {
        let dossier = std::env::temp_dir().join(format!("analyse-vide-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dossier);
        fs::create_dir_all(&dossier).unwrap();
        let texte = lignes(&analyser(&dossier));
        assert!(texte.iter().any(|ligne| ligne.contains("Technologies : non détecté")));
        assert!(texte.iter().any(|ligne| ligne.contains("README : absent")));
        assert!(texte.iter().any(|ligne| ligne.contains("Instructions : aucune")));
        fs::remove_dir_all(&dossier).unwrap();
    }
}
