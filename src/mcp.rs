//! Client MCP (Model Context Protocol) en stdio pour aichat-code.
//!
//! Les serveurs sont décrits dans `mcp.json` (dossier de configuration) au format
//! `{"mcpServers": {"nom": {"command": "...", "args": [...], "env": {...}}}}`.
//! Chaque outil d’un serveur est exposé au modèle sous le nom `mcp__<serveur>__<outil>`.
//! Chaque appel d’outil MCP demande la confirmation de l’utilisateur.

use crate::config::{Config, GlobalConfig};
use crate::function::{FunctionDeclaration, JsonSchema};

use anyhow::{anyhow, bail, Context, Result};
use serde::Deserialize;
use serde_json::{json, Map, Value};
use std::{
    collections::{BTreeMap, HashMap},
    fs,
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    process::{Child, ChildStdin, Command, Stdio},
    sync::{mpsc, LazyLock, Mutex},
    time::Duration,
};

const PREFIXE: &str = "mcp__";
/// Délai maximal d’une réponse de serveur MCP.
const DELAI: Duration = Duration::from_secs(30);
/// Taille maximale de la sortie renvoyée au modèle.
const SORTIE_MAX: usize = 20_000;
const VERSION_PROTOCOLE: &str = "2024-11-05";

#[derive(Debug, Clone, Deserialize, serde::Serialize)]
pub struct Specification {
    pub command: String,
    #[serde(default)]
    pub args: Vec<String>,
    #[serde(default)]
    pub env: BTreeMap<String, String>,
}

#[derive(Deserialize, Default)]
struct Fichier {
    #[serde(rename = "mcpServers", default)]
    serveurs: BTreeMap<String, Specification>,
}

/// Un outil d’un serveur, tel qu’exposé au modèle.
#[derive(Clone)]
struct Entree {
    exposé: String,
    serveur: String,
    outil: String,
    description: String,
    schema: Value,
}

struct Serveur {
    enfant: Child,
    entree: ChildStdin,
    lignes: mpsc::Receiver<String>,
    suivant: u64,
}

impl Drop for Serveur {
    fn drop(&mut self) {
        let _ = self.enfant.kill();
        let _ = self.enfant.wait();
    }
}

#[derive(Default)]
struct Etat {
    serveurs: HashMap<String, Serveur>,
    outils: Vec<Entree>,
    /// Serveurs qui n’ont pas pu démarrer : nom et message.
    erreurs: Vec<(String, String)>,
}

static ETAT: LazyLock<Mutex<Etat>> = LazyLock::new(|| Mutex::new(Etat::default()));

pub fn fichier() -> PathBuf {
    Config::config_dir().join("mcp.json")
}

fn lire_fichier() -> Result<Fichier> {
    let chemin = fichier();
    if !chemin.exists() {
        return Ok(Fichier::default());
    }
    let texte = fs::read_to_string(&chemin)
        .with_context(|| format!("Impossible de lire {}", chemin.display()))?;
    serde_json::from_str(&texte)
        .with_context(|| format!("mcp.json invalide : {}", chemin.display()))
}

/// Nom sûr pour un nom de fonction : lettres, chiffres, tirets et tirets bas.
fn nettoyer(nom: &str) -> String {
    nom.chars()
        .map(|c| if c.is_ascii_alphanumeric() || c == '_' || c == '-' { c } else { '_' })
        .collect()
}

fn envoyer(serveur: &mut Serveur, message: &Value) -> Result<()> {
    let mut ligne = message.to_string();
    ligne.push('\n');
    serveur.entree.write_all(ligne.as_bytes())?;
    serveur.entree.flush()?;
    Ok(())
}

/// Envoie une requête JSON-RPC et attend la réponse portant le même identifiant.
fn requete(serveur: &mut Serveur, methode: &str, params: Value) -> Result<Value> {
    serveur.suivant += 1;
    let id = serveur.suivant;
    envoyer(
        serveur,
        &json!({"jsonrpc": "2.0", "id": id, "method": methode, "params": params}),
    )?;
    loop {
        let ligne = serveur
            .lignes
            .recv_timeout(DELAI)
            .map_err(|_| anyhow!("Délai dépassé pour « {methode} » (le serveur ne répond pas)"))?;
        let Ok(message) = serde_json::from_str::<Value>(&ligne) else {
            continue;
        };
        if message.get("id") != Some(&json!(id)) {
            continue;
        }
        if let Some(erreur) = message.get("error") {
            bail!("Erreur MCP pour « {methode} » : {erreur}");
        }
        return Ok(message.get("result").cloned().unwrap_or(Value::Null));
    }
}

/// Démarre un serveur, le initialise et lit la liste de ses outils.
fn demarrer(nom: &str, spec: &Specification) -> Result<(Serveur, Vec<Entree>)> {
    let mut enfant = Command::new(&spec.command)
        .args(&spec.args)
        .envs(&spec.env)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("Commande introuvable : {}", spec.command))?;
    let entree = enfant.stdin.take().ok_or_else(|| anyhow!("stdin indisponible"))?;
    let sortie = enfant.stdout.take().ok_or_else(|| anyhow!("stdout indisponible"))?;
    let (tx, lignes) = mpsc::channel();
    std::thread::spawn(move || {
        for ligne in BufReader::new(sortie).lines().map_while(Result::ok) {
            if tx.send(ligne).is_err() {
                break;
            }
        }
    });
    let mut serveur = Serveur { enfant, entree, lignes, suivant: 0 };
    requete(
        &mut serveur,
        "initialize",
        json!({
            "protocolVersion": VERSION_PROTOCOLE,
            "capabilities": {},
            "clientInfo": {"name": "aichat-code", "version": env!("CARGO_PKG_VERSION")},
        }),
    )?;
    envoyer(&mut serveur, &json!({"jsonrpc": "2.0", "method": "notifications/initialized"}))?;
    let liste = requete(&mut serveur, "tools/list", json!({}))?;
    let mut outils = vec![];
    for outil in liste.get("tools").and_then(Value::as_array).cloned().unwrap_or_default() {
        let Some(nom_outil) = outil.get("name").and_then(Value::as_str) else {
            continue;
        };
        let mut exposé = format!("{PREFIXE}{}__{}", nettoyer(nom), nettoyer(nom_outil));
        exposé.truncate(64);
        outils.push(Entree {
            exposé,
            serveur: nom.to_string(),
            outil: nom_outil.to_string(),
            description: outil
                .get("description")
                .and_then(Value::as_str)
                .unwrap_or("Outil MCP")
                .to_string(),
            schema: outil.get("inputSchema").cloned().unwrap_or_else(|| json!({"type": "object"})),
        });
    }
    Ok((serveur, outils))
}

/// Charge tous les serveurs de `mcp.json`. Un serveur en échec n’empêche pas les autres.
pub fn charger() -> Result<()> {
    let fichier = lire_fichier()?;
    let mut etat = ETAT.lock().map_err(|_| anyhow!("État MCP verrouillé"))?;
    // Les anciens processus sont arrêtés par Drop.
    *etat = Etat::default();
    for (nom, spec) in &fichier.serveurs {
        match demarrer(nom, spec) {
            Ok((serveur, outils)) => {
                etat.outils.extend(outils);
                etat.serveurs.insert(nom.clone(), serveur);
            }
            Err(err) => etat.erreurs.push((nom.clone(), format!("{err:#}"))),
        }
    }
    Ok(())
}

/// Déclarations des outils MCP chargés, à ajouter aux fonctions de la configuration.
pub fn declarations() -> Vec<FunctionDeclaration> {
    let Ok(etat) = ETAT.lock() else {
        return vec![];
    };
    etat.outils
        .iter()
        .map(|entree| FunctionDeclaration {
            name: entree.exposé.clone(),
            description: format!("[MCP {}] {}", entree.serveur, entree.description),
            parameters: serde_json::from_value::<JsonSchema>(entree.schema.clone()).unwrap_or(
                JsonSchema {
                    type_value: Some("object".to_string()),
                    description: None,
                    properties: None,
                    items: None,
                    any_of: None,
                    enum_value: None,
                    default: None,
                    required: None,
                },
            ),
            agent: false,
        })
        .collect()
}

pub fn est_outil(nom: &str) -> bool {
    nom.starts_with(PREFIXE)
        && ETAT
            .lock()
            .map(|etat| etat.outils.iter().any(|e| e.exposé == nom))
            .unwrap_or(false)
}

/// Texte lisible d’un appel à confirmer, pour l’utilisateur.
pub fn resume_appel(nom: &str, arguments: &Value) -> String {
    let arguments = match arguments {
        Value::String(texte) => serde_json::from_str::<Value>(texte).unwrap_or(arguments.clone()),
        autre => autre.clone(),
    };
    format!("{nom} {arguments}")
}

/// Exécute un outil MCP déjà confirmé par l’utilisateur.
pub fn appeler(nom: &str, arguments: &Value) -> Result<Value> {
    let arguments = match arguments {
        Value::String(texte) => serde_json::from_str::<Value>(texte)
            .map_err(|_| anyhow!("Arguments MCP invalides : {texte}"))?,
        autre => autre.clone(),
    };
    let mut etat = ETAT.lock().map_err(|_| anyhow!("État MCP verrouillé"))?;
    let entree = etat
        .outils
        .iter()
        .find(|e| e.exposé == nom)
        .cloned()
        .ok_or_else(|| anyhow!("Outil MCP inconnu : {nom}"))?;
    let serveur = etat
        .serveurs
        .get_mut(&entree.serveur)
        .ok_or_else(|| anyhow!("Serveur MCP arrêté : {}", entree.serveur))?;
    let resultat = requete(
        serveur,
        "tools/call",
        json!({"name": entree.outil, "arguments": arguments}),
    )?;
    let mut texte = resultat
        .get("content")
        .and_then(Value::as_array)
        .map(|blocs| {
            blocs
                .iter()
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .collect::<Vec<_>>()
                .join("\n")
        })
        .unwrap_or_default();
    if texte.chars().count() > SORTIE_MAX {
        texte = texte.chars().take(SORTIE_MAX).collect::<String>() + "\n[sortie tronquée]";
    }
    if resultat.get("isError").and_then(Value::as_bool) == Some(true) {
        bail!("L’outil MCP « {nom} » a échoué : {texte}");
    }
    Ok(json!({"serveur": entree.serveur, "outil": entree.outil, "sortie": texte}))
}

/// Commande `.mcp` : liste les serveurs et outils, recharge à chaud, ajoute ou retire un serveur.
/// Renvoie le texte à afficher (REPL ou conversation du TUI).
pub fn texte_commande(config: &GlobalConfig, args: Option<&str>) -> Result<String> {
    let mut morceaux = args.unwrap_or_default().split_whitespace();
    match morceaux.next() {
        None => afficher_etat(),
        Some("recharger") => {
            let total = config.write().recharger_mcp()?;
            Ok(format!("✓ MCP rechargé à chaud ({total} outil(s))\n{}", afficher_etat()?))
        }
        Some("ajouter") => {
            let nom = morceaux.next().ok_or_else(|| anyhow!("Usage : .mcp ajouter <nom> <commande> [args…]"))?;
            let commande = morceaux.next().ok_or_else(|| anyhow!("Usage : .mcp ajouter <nom> <commande> [args…]"))?;
            let arguments: Vec<String> = morceaux.map(str::to_string).collect();
            let mut racine = lire_json_brut()?;
            let serveurs = racine
                .entry("mcpServers")
                .or_insert_with(|| Value::Object(Map::new()))
                .as_object_mut()
                .ok_or_else(|| anyhow!("mcp.json : « mcpServers » doit être un objet"))?;
            serveurs.insert(nom.to_string(), json!({"command": commande, "args": arguments}));
            ecrire_json(&racine)?;
            let total = config.write().recharger_mcp()?;
            Ok(format!("✓ Serveur MCP « {nom} » ajouté et chargé à chaud ({total} outil(s) actif(s))."))
        }
        Some("retirer") => {
            let nom = morceaux.next().ok_or_else(|| anyhow!("Usage : .mcp retirer <nom>"))?;
            let mut racine = lire_json_brut()?;
            let retire = racine
                .get_mut("mcpServers")
                .and_then(Value::as_object_mut)
                .map(|s| s.remove(nom).is_some())
                .unwrap_or(false);
            if !retire {
                bail!("Serveur MCP introuvable : {nom}");
            }
            ecrire_json(&racine)?;
            let total = config.write().recharger_mcp()?;
            Ok(format!("✓ Serveur MCP « {nom} » retiré à chaud ({total} outil(s) restant(s))."))
        }
        Some(autre) => bail!("Sous-commande inconnue : {autre}. Usage : .mcp [recharger|ajouter|retirer]"),
    }
}

fn lire_json_brut() -> Result<Map<String, Value>> {
    let chemin = fichier();
    if !chemin.exists() {
        return Ok(Map::new());
    }
    let texte = fs::read_to_string(&chemin)?;
    let valeur: Value = serde_json::from_str(&texte)
        .with_context(|| format!("mcp.json invalide : {}", chemin.display()))?;
    match valeur {
        Value::Object(map) => Ok(map),
        _ => bail!("mcp.json doit contenir un objet JSON"),
    }
}

fn ecrire_json(racine: &Map<String, Value>) -> Result<()> {
    let chemin = fichier();
    if let Some(parent) = chemin.parent() {
        fs::create_dir_all(parent)?;
    }
    let texte = serde_json::to_string_pretty(racine)?;
    fs::write(&chemin, texte + "\n")
        .with_context(|| format!("Impossible d’écrire {}", chemin.display()))
}

fn afficher_etat() -> Result<String> {
    let fichier = lire_fichier()?;
    if fichier.serveurs.is_empty() {
        return Ok("Aucun serveur MCP. Ajoutez-en avec : .mcp ajouter <nom> <commande> [args…]".to_string());
    }
    let etat = ETAT.lock().map_err(|_| anyhow!("État MCP verrouillé"))?;
    let mut sortie = String::new();
    for nom in fichier.serveurs.keys() {
        if let Some((_, message)) = etat.erreurs.iter().find(|(n, _)| n == nom) {
            sortie.push_str(&format!("✗ {nom} : {message}\n"));
        } else if etat.serveurs.contains_key(nom) {
            let outils: Vec<&Entree> = etat.outils.iter().filter(|e| &e.serveur == nom).collect();
            sortie.push_str(&format!("✓ {nom} : {} outil(s)\n", outils.len()));
            for outil in outils {
                sortie.push_str(&format!("    {}  {}\n", outil.exposé, outil.description));
            }
        } else {
            sortie.push_str(&format!("· {nom} : non chargé (tapez .mcp recharger)\n"));
        }
    }
    Ok(sortie.trim_end().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Faux serveur MCP en Python (stdio) : initialize, tools/list et tools/call avec un outil « echo ».
    const SERVEUR_FACTICE: &str = r#"
import sys, json
for ligne in sys.stdin:
    m = json.loads(ligne)
    if "id" not in m:
        continue
    meth = m["method"]
    if meth == "initialize":
        r = {"protocolVersion": "2024-11-05", "capabilities": {"tools": {}}, "serverInfo": {"name": "factice", "version": "0"}}
    elif meth == "tools/list":
        r = {"tools": [{"name": "echo", "description": "Répète le texte", "inputSchema": {"type": "object", "properties": {"texte": {"type": "string"}}, "required": ["texte"]}}]}
    elif meth == "tools/call":
        r = {"content": [{"type": "text", "text": "écho: " + m["params"]["arguments"]["texte"]}], "isError": False}
    else:
        r = {}
    print(json.dumps({"jsonrpc": "2.0", "id": m["id"], "result": r}), flush=True)
"#;

    #[test]
    fn serveur_factice_aller_retour() {
        if Command::new("python3").arg("--version").output().is_err() {
            return;
        }
        let dir = PathBuf::from("/tmp/opencode/mcp-test");
        fs::create_dir_all(&dir).unwrap();
        let script = dir.join("serveur_factice.py");
        fs::write(&script, SERVEUR_FACTICE).unwrap();
        let spec = Specification {
            command: "python3".to_string(),
            args: vec![script.display().to_string()],
            env: BTreeMap::new(),
        };
        let (mut serveur, outils) = demarrer("factice", &spec).expect("démarrage");
        assert_eq!(outils.len(), 1);
        assert_eq!(outils[0].exposé, "mcp__factice__echo");
        let resultat = requete(
            &mut serveur,
            "tools/call",
            json!({"name": "echo", "arguments": {"texte": "bonjour"}}),
        )
        .unwrap();
        assert_eq!(resultat["content"][0]["text"], "écho: bonjour");
    }
}
