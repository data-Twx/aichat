# Ce que Claude a fait dans aichat-fr, pour l'agent OpenCode

Document destiné à l'agent OpenCode qui travaille sur ce dépôt. Il résume les changements faits par Claude depuis la reprise du projet, où les trouver, comment les vérifier et ce qui reste ouvert.

## Périmètre

- Dépôt : `/home/datatwix/devellopement/aichat-fr`, branche `main`, remote `origin` (GitHub `data-Twx/aichat-code`).
- Fork français non officiel d'AIChat 0.30.0. Le binaire installé s'appelle `aichat-code`.
- Règles de `AGENTS.md` appliquées : pas de sauvegarde locale (les sauvegardes sont des branches `sauvegarde/…` poussées sur GitHub), commit puis push à chaque lot validé, pas de force-push, pas de secret versionné.
- Le dossier `~/.config/aichat/` et le binaire ne sont modifiés que sur demande explicite de Julien.

## Historique des lots (du plus ancien au plus récent)

| Commit | Contenu |
|---|---|
| `72fc36c` | `! commande` dans le TUI : commande lancée sans passer par le modèle. |
| `8fdd40b` | Résumé Git après chaque écriture (`+A −D`, « nouveau fichier ») et commande `.diff`. |
| `0816c5d` | `.check <commande>` : vérification automatique après chaque `fs_write` / `fs_edit`. Désactivée par défaut. |
| `8817c49` | « Toujours pour cette session » à la confirmation de `cmd_run` et des outils MCP. |
| `e76cfd9` | Refonte de la présentation et de l'ergonomie du TUI. |
| `a19fedc` | Outils de lecture pour les agents, commandes interruptibles, Tab qui garde la conversation. |
| `ca7eef6` | Sortie en direct de `cmd_run` côté agent et arrêt de tout le groupe de processus Unix. |
| `125086d` | Transmission automatique du rapport vérifié de `analyst` à `code` (`build`) et `plan`. |
| `43be7a8` | Suppression du code mort de l'ancien REPL reedline (0 avertissement de compilation). |
| `82f50a8` | Tests de bout en bout Rust intégrés au dépôt (faux serveur OpenAI SSE + `TestBackend` ratatui). |
| `cf695b6` | Rattrapage d'outils en texte (modèles locaux), anti-patinage, élagage des vieilles sorties et `.mcp` à chaud. |
| `6443c29` | Outils d'analyse `code_symboles`, `fs_glob` et paramètre `contexte` dans `fs_grep`. |
| `c20a5b5` | Pont `plan` → `.todo`, vérification des citations de `plan`, relais vers `build` et commande `.plan`. |
| Dernier lot | `fs_multi_edit` atomique, `.check auto` + erreurs compilateur structurées, `.undo tour` et `@fichier` dans le TUI. |

Les lots antérieurs (TUI sur ratatui, sélection de texte à la souris, Tab pour changer d'agent, `.todo`, `.copy`, `.undo`, barre d'état « tour n/40 », etc.) sont décrits dans `README.md` et dans l'historique Git.

## Détail du dernier lot utile : `a19fedc`

### Nouveaux outils (`src/function.rs`)

- **`fs_grep`** : recherche littérale dans un dossier ou un fichier (`motif`, `path`, `insensible`). Renvoie `fichier:ligne: texte`, au plus 100 résultats. Ignore les dossiers cachés et générés (`target`, `node_modules`, etc.), les fichiers de plus de 1 Mo et les fichiers binaires.
- **`git_lire`** : lecture seule de l'historique. Actions : `log`, `diff`, `show`, `blame`, `status`. Paramètres optionnels `fichier` et `revision`. Les révisions commençant par `-` ou contenant un espace sont refusées (pour bloquer des options comme `--output`). La commande est lancée sans shell, avec `--no-ext-diff` et `GIT_PAGER=cat`.
- **`fs_read`** accepte `debut` et `fin` (numéros de lignes à partir de 1). Les lignes sont renvoyées au format `N: texte`, pour pouvoir être citées. Sans ces paramètres, le comportement est inchangé, avec en plus `lignes_total`.
- **`fs_edit`** refuse un texte qui apparaît plusieurs fois, sauf si `toutes=true` est passé. Avant, toutes les occurrences étaient remplacées sans avertissement.

### Fourniture des outils aux agents (`src/config/mod.rs`, `select_functions`)

- Un agent qui a `fs_read` dans `use_tools` reçoit aussi `fs_grep` et `git_lire`. C'est voulu : les agents `plan` et `analyst` ont `fs_read,fs_list` et n'ont donc pas besoin de changer de configuration.
- Les agents déjà installés dans `~/.config/aichat/` ne sont **pas** mis à jour par une réinstallation. La copie de `code/index.yaml` de Julien est plus ancienne que celle du dépôt. Ne pas écraser ces fichiers sans demande.

### Consignes du projet (`src/config/agent.rs`)

- `Agent::to_role` ajoute le contenu de `AGENTS.md` (à défaut `CLAUDE.md`) du dossier courant à la consigne de l'agent, tronqué à 6000 caractères, avec un rappel que les confirmations restent obligatoires.
- Le fichier est relu à chaque construction de la consigne : pas de cache.

### Tab garde la conversation (`src/repl/tui.rs`, `src/config/mod.rs`, `src/config/session.rs`)

- Avant : Tab quittait l'agent et ouvrait une session vide, donc l'agent suivant ne voyait plus l'échange en cours.
- Maintenant, `Config::changer_agent_en_gardant_session` garde la session et remplace la consigne système en tête de conversation (`Session::remplacer_consigne`). Puis la session est sauvegardée dans le dossier du nouvel agent.
- Sans session ouverte, le comportement d'avant est conservé.
- Limite : la conversation est ensuite rattachée au dossier de l'agent actif, l'ancien fichier reste dans le dossier de l'ancien agent.

### Commandes interruptibles (`src/function.rs`, `src/repl/tui.rs`)

- `executer_avec` lit la sortie ligne par ligne et vérifie un drapeau global d'interruption toutes les 30 ms. Sur interruption, la commande est tuée (`kill`), avec un délai de 300 s comme avant.
- Les outils sont évalués dans `spawn_blocking` (`eval_tool_calls_async`, appelé depuis `src/client/common.rs`). Le TUI reste donc réactif pendant une commande ou une confirmation. Avant, la boucle d'événements était bloquée.
- Échap (ou Ctrl+C) pendant une génération pose le drapeau : les commandes `cmd_run` en cours sont arrêtées.
- `! commande` (TUI) passe par `suivre_commande` : la sortie s'affiche au fil de l'eau (`│ ligne`), suivie de `└ code N`.
- `cmd_run` (lancé par l'agent en direct dans le TUI) diffuse désormais lui aussi son encadré, ses lignes (jusqu'à 200 lignes en direct) et son code de retour au fil de l'eau, sans doublon en fin de tour (`ca7eef6`).
- Sous Unix, `sh` est placé dans son propre groupe de processus (`process_group(0)`) et `arreter` envoie `SIGKILL` à `-pid`, ce qui tue aussi les sous-processus fils (`ca7eef6`).

### Confirmations et drapeau d'interface (`src/repl/dialogue.rs`)

- `dialogue::OUVERT` est vrai pendant qu'une fenêtre de confirmation lit le clavier. La boucle de génération ne lit alors plus les touches et ne redessine plus l'écran, pour éviter que deux lecteurs se disputent le clavier.

### Rapport d'analyste vérifié (`src/citations.rs`)

- Après une réponse de l'agent `analyst`, le TUI relit chaque référence `chemin:ligne` citée.
- Sortie : « ✓ N référence(s) vérifiée(s) », ou la liste des références fausses (fichier introuvable, ligne hors du fichier).
- Les adresses `http://…:port` sont ignorées. Les chemins absolus et contenant `..` sont considérés comme introuvables.
- Le rapport vérifié (synthèse nettoyée de `<think>`, références confirmées `✓` et références invalides `✗`) est mémorisé par dossier et injecté automatiquement dans la consigne système lors du passage à `code` (`build`) ou `plan` (`125086d`).

## Lots précédents, à connaître

- **`.check`** : la commande tourne dans le dossier courant après chaque écriture. Son résultat (code et 40 dernières lignes) est renvoyé au modèle avec la réponse de l'outil, et affiché dans le chat.
- **« Toujours pour cette session »** : l'autorisation vaut pour la commande exacte (chaîne identique) ou pour l'outil MCP. Elle est perdue à la fermeture de l'application.
- **`.diff`** : affiche le résumé et le patch du dépôt courant, au plus 80 lignes de patch.
- **Présentation du TUI (`e76cfd9`)** : conversation mise en forme (titres, listes, code, diff coloré), panneau latéral unique (`Ctrl+B`), en-tête avec agent, modèle, dossier, branche et permission en clair. Saisie multiligne (`Alt+Entrée`), rappel des demandes avec `↑`, curseur mobile. Échap efface d'abord, puis quitte à la seconde pression.

## Vérification

- `cargo test --locked --offline` : 100 tests, tous verts (dont tests de bout en bout Rust avec faux serveur OpenAI SSE et `TestBackend` ratatui de 18×8 à 160×50).
- Build : 0 avertissement.
- `cargo clean` exécuté systématiquement après compilation conformément à `AGENTS.md`.

## Ce qui reste soumis à décision de Julien

1. Rafraîchir les consignes des agents installés dans `~/.config/aichat/agents/` (non modifiées sans accord explicite).
2. Réinstaller le binaire global `~/.cargo/bin/aichat-code` sur le dernier commit de `main` (uniquement sur demande explicite).

## Conventions à respecter

- Messages de commit en français, préfixe `feat:` / `fix:`, trailer `Co-Authored-By` de l'auteur du lot.
- Un lot = un commit poussé sur `main`. Pas de force-push, pas de `git reset`.
- Ne pas lancer `cargo install` sans demande de Julien, ni modifier `~/.config/aichat/`.
- Répondre à Julien en français.
