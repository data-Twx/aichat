# AIChat Code (`aichat-code`)

Fork français non officiel d’[AIChat 0.30.0](https://github.com/sigoden/aichat) (auteur amont : [sigoden](https://github.com/sigoden)), repensé pour le **développement assisté par agents** dans un **TUI plein écran** inspiré d’[OpenCode](https://opencode.ai).

Le binaire s’appelle **`aichat-code`**. L’interface, les messages et la documentation sont en français. Les identifiants techniques (options CLI, noms des commandes `.…`, clés de configuration) restent compatibles avec AIChat.

> Dépôt du fork : [data-Twx/aichat-code](https://github.com/data-Twx/aichat-code) · Projet amont : [sigoden/aichat](https://github.com/sigoden/aichat)

![TUI AIChat Code](assets/tui.png)

## Ce que ce fork ajoute

| Domaine | Apport du fork |
|---|---|
| **Écran d’accueil** | Au lancement, `aichat-code` demande le dossier de travail (avec une analyse locale de ce dossier, affichée seulement), puis l’agent à démarrer : `code`, `analyst`, `plan`, reprise d’une session ou sans agent. Taper `.` dans la saisie ouvre un menu déroulant des commandes. |
| **TUI unique** | Le chat interactif est un TUI plein écran : colonne gauche (dossier courant, RAG installés, sessions), onglets de sessions, historique coloré, saisie pleine largeur. Chaque appel d’outil apparaît dans l’historique (`⚙ fs_read AGENTS.md → 592 caractères`). |
| **Sessions** | Reprise d’une session là où elle s’était arrêtée, dans des onglets (`Alt+0..9`), création d’une nouvelle session avec `Ctrl+T`. |
| **Agents simplifiés** | `.agent new <nom> <consigne>` crée, sauvegarde et active un agent en une ligne. Il hérite des outils du rôle actif : avec `.role %code%`, il reçoit `use_tools: all`. |
| **Outils fichiers intégrés** | `fs_read`, `fs_write`, `fs_edit`, `fs_list` (récursif au besoin) exécutés par AIChat Code lui-même, sans script externe. `fs_read` signale quand un fichier est tronqué. |
| **Commandes shell** | `cmd_run` exécute une commande dans le dossier courant, uniquement au niveau `rwx-`, après confirmation explicite de l’utilisateur (délai de 300 s). Les erreurs d’outils sont renvoyées au modèle, qui peut corriger. |
| **Permissions `.perm`** | Niveaux `r--` (lecture seule), `rw-` (lecture/écriture dans le répertoire courant), `rwx-` (accès complet). |
| **ChatGPT Plus/Pro en OAuth** | Fournisseur `chatgpt` avec connexion OAuth (`aichat-code --chatgpt-login`), jetons stockés en `0600` et rafraîchis automatiquement, catalogue de modèles récupéré selon le compte. |
| **Génération de code** | `.codefile "<description>"` écrit un ou plusieurs fichiers dans le répertoire courant ; les agents équipés de `fs_write`/`fs_edit` créent et modifient des projets complets. |
| **Confort** | `.tools`, `.rags`, `.cd`, `.help role`, sélecteurs interactifs pour `.role`, `.model`, `.rags`, `.agent`, messages et aides en français. |

## Installation

Prérequis : [Rust et Cargo](https://rust-lang.org/tools/install/).

```bash
git clone git@github.com:data-Twx/aichat-code.git
cd aichat-code
cargo install --locked --path .
aichat-code --version
```

Le binaire est installé dans `~/.cargo/bin/aichat-code` (vérifiez que `~/.cargo/bin` est dans votre `$PATH`).

Configuration : `~/.config/aichat-code/config.yaml` pour une nouvelle installation, ou reprise automatique du dossier historique `~/.config/aichat/config.yaml` s’il existe déjà (les variables d’environnement `AICHAT_*`, dont `AICHAT_CONFIG_DIR`, restent compatibles).

## Démarrage rapide avec ChatGPT (OAuth)

```bash
aichat-code --chatgpt-login
aichat-code
```

`--chatgpt-login` ouvre le navigateur pour la connexion OAuth, récupère un code sur `127.0.0.1:1455`, puis enregistre les jetons dans `<dossier de config>/chatgpt-auth.json` (créé directement en `0600`). Les jetons sont rafraîchis automatiquement.

Exemple de `config.yaml` minimal :

```yaml
model: "chatgpt:gpt-6-luna"
save_session: true

clients:
  - type: chatgpt
    models:
      - name: gpt-6-luna
        supports_function_calling: true
```

Sans option, `aichat-code` ouvre l’écran d’accueil décrit plus haut. Les options `--code` (`-c`), `--execute` (`-e`), `--agent`, `--session`, `--rag` ou une macro lancent directement le mode demandé, sans accueil.

`aichat-code --list-models` affiche le catalogue du fournisseur ; `aichat-code --model chatgpt:gpt-6-luna` ou `.model` dans le TUI permettent de choisir un modèle parmi ceux du compte. La liste exacte dépend de l’abonnement et du compte.

## Le TUI en action

### Créer un agent et voir ses outils

![Création d’un agent dans le TUI](assets/demo-agent.gif)

Dans le TUI :

1. `.role` (ou `.role <nom>`) choisit un rôle. Ici `%code%`.
2. `.agent new dev Tu es un agent de développement…` crée, enregistre et active l’agent `dev`. Comme le rôle actif est `%code%`, l’agent hérite de tous les outils (`use_tools: all`).
3. `.tools` affiche les outils disponibles pour le rôle ou l’agent actif : `fs_read`, `fs_write`, `fs_edit`, `fs_list`, `cmd_run`.

Les outils sont aussi activables à la main dans la configuration de l’agent (`agents/<nom>/config.yaml`) :

```yaml
use_tools: fs_read,fs_list,fs_write,fs_edit,cmd_run
```

### Créer une application avec l’agent

![Agent qui crée une calculatrice Rust](assets/demo-calculatrice.gif)

Exemple de demande :

```text
Crée une calculatrice Rust en ligne de commande avec Cargo.toml et src/main.rs :
menu, addition, soustraction, multiplication, division, division par zéro gérée.
```

L’agent appelle `fs_write` pour créer `Cargo.toml` et `src/main.rs` ; le TUI affiche les fichiers modifiés et la réponse du modèle. Le projet généré dans la démo compile et se lance avec `cargo run` dans son dossier. Les écritures restent contrôlées par le niveau `.perm` actif.

### Sessions et onglets

![Sessions et onglets dans le TUI](assets/demo-sessions.gif)

- `Ctrl+T` crée une nouvelle session (nom proposé automatiquement, modifiable).
- `Alt+1`…`Alt+9` rouvre la session correspondante et restaure son historique ; `Alt+0` revient à l’état sans session.
- Les onglets et la colonne gauche indiquent la session active, les sessions sauvegardées, le dossier courant et les RAG installés.

## Commandes utiles du TUI

| Commande | Effet |
|---|---|
| `.help` / `.help role` | Aide générale / aide adaptée au rôle actif (consigne et actions utiles) |
| `.role [nom]` | Sélection interactive ou changement de rôle |
| `.agent` / `.agent new <nom> <consigne>` | Sélecteur d’agent / création, sauvegarde et activation immédiates |
| `.tools` | Liste locale des outils configurés pour le rôle ou l’agent actif |
| `.model [nom]` | Sélecteur de modèle ou choix direct |
| `.session <nom>` / `.exit session` | Ouvrir/créer une session ou la quitter |
| `.rags [nom]` / `.rag [nom]` | Choisir un RAG existant / initialiser ou ouvrir un RAG |
| `.perm [r--\|rw-\|rwx-]` | Afficher ou régler le niveau de permissions |
| `.cd <chemin>` | Changer le dossier de travail courant |
| `.codefile "<description>"` | Générer un ou plusieurs fichiers dans le dossier courant |
| `.file <fichier\|dossier\|url\|commande>` | Joindre des entrées au prochain message |
| `.info`, `.set`, `.delete`, `.copy`, `.continue`, `.regenerate`, `.exit` | Commandes AIChat habituelles |

Dans la saisie, une ligne qui commence par `.` ouvre un menu déroulant des commandes : `↑`/`↓` pour choisir, `Tab` pour compléter, `Entrée` pour lancer, `Échap` pour fermer. Après 40 tours d’outils d’affilée, le TUI fait une pause : tapez `continue` pour reprendre.

Raccourcis : `Entrée` envoyer · `Échap` ou `Ctrl+D` quitter · `Ctrl+P` palette de commandes · `Ctrl+T` nouvelle session · `Alt+0..9` onglets · `Tab` compléter une commande · `PgUp`/`PgDn`/`Home`/`End` parcourir l’historique. Dans le TUI, une ligne commençant par `.` est exécutée comme commande AIChat, pas envoyée au modèle ; `/help` et `help` sont acceptés comme raccourcis vers `.help`.

## Niveaux de permissions `.perm`

| Niveau | Portée |
|---|---|
| `r--` | Lecture seule dans le répertoire courant (le dossier de config d’AIChat Code et le dossier temporaire restent accessibles) |
| `rw-` | Lecture et écriture dans le répertoire courant |
| `rwx-` | Accès complet, partout sur le système de fichiers (niveau par défaut, comportement historique) |

`cmd_run` n’est disponible qu’au niveau `rwx-` et demande toujours une confirmation avant d’exécuter la commande.

Le niveau peut être réglé par `.perm <niveau>`, `.set perm_level <niveau>`, la clé `perm_level` de `config.yaml` ou la variable `AICHAT_PERM_LEVEL`. Les contrôles couvrent les lectures `.file`/`-f`, les écritures d’édition, `.codefile` et les arguments de chemin des outils d’agent. Un outil externe personnalisé reste responsable de ses propres contrôles d’accès : `.perm` n’est pas un bac à sable système.

## Fonctionnalités héritées d’AIChat

- **Multi-fournisseurs** : `openai`, `openai-compatible` (Ollama, Mistral, Groq, DeepSeek, OpenRouter…), `claude`, `gemini`, `cohere`, `azure-openai`, `vertexai`, `bedrock`, et `chatgpt` (ajout du fork).
- **Modes** : TUI interactive par défaut, commande directe (`aichat-code "question"`), exécution shell en langage naturel (`aichat-code -e "…"`), rôle code (`-c`).
- **Entrées multiples** : fichiers, dossiers, URL, sortie de commande avec backticks, stdin.
- **Rôles, sessions, macros, RAG, appels de fonctions et agents** : voir `.help` et les commandes ci-dessus.
- **Serveur local** : `aichat-code --serve` expose les API Chat Completions, Embeddings, Rerank et les interfaces web Playground/Arena.
- **Thèmes** : thèmes sombre/clair personnalisables (`highlight`, `theme`, `light_theme`).

## Vérifications du fork

- `cargo test --locked --offline` : 41 tests unitaires (dont outils `fs_*` et `cmd_run`, permissions `.perm`, parsing `.codefile` multi-fichiers, écran d’accueil, analyse de dossier, menu des commandes, lignes d’outils du TUI, jetons OAuth créés en `0600`).
- Démonstrations vérifiées en réel sur ce fork : agent `dev` créé depuis le TUI, calculatrice Rust générée puis compilée, session reprise dans un onglet. Les captures utilisent un dossier et des noms de sessions synthétiques.

## Licence et crédits

Copyright (c) 2023-2025 aichat-developers. Adaptation française et modifications : contributeurs du fork [data-Twx/aichat-code](https://github.com/data-Twx/aichat-code).

AIChat est distribué sous licence MIT ou Apache 2.0, au choix. Voir [LICENSE-APACHE](LICENSE-APACHE) et [LICENSE-MIT](LICENSE-MIT).
