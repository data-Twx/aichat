# Design — Accueil TUI et démarrage des agents

## Intention

Présenter un écran d’accueil identifiable à chaque lancement interactif d’AIChat Code, afin de choisir un agent, un dossier de travail ou une session avant de commencer. L’utilisateur ne doit pas avoir à demander à un agent de changer de répertoire.

## Approches considérées

1. **Accueil TUI à chaque lancement (retenu)** : choix visibles et navigables immédiatement; adapté à l’objectif d’initialiser agent et dossier au démarrage.
2. **Accueil au premier lancement seulement** : plus rapide ensuite, mais oblige à retrouver une commande pour changer d’agent ou de workspace.

## Design proposé

- Étape 1 « Répertoire de travail » : l’écran affiche le titre ASCII « AICHAT-CODE » et le dossier courant. La liste propose « Utiliser ce dossier », le dossier parent, les sous-dossiers visibles (triés, sans les dossiers cachés) et « Saisir un chemin… ». Entrée ouvre le dossier ou valide le choix ; Échap quitte l’application.
- Étape 2 « Agent » : choix `code`, `analyst`, `plan`, reprendre une session, ou conversation sans agent. Une touche 1 à 5 sélectionne le choix ; Échap revient à l’étape 1.
- Choisir un agent crée une session automatiquement nommée et enregistrée, dans le répertoire validé à l’étape 1. Aucune question de nom ou de sauvegarde n’interrompt le démarrage.
- Analyse du dossier : à la création d’une session (agent ou sans agent), l’accueil lit localement le dossier validé (sans appel de modèle) et affiche en tête de l’historique : technologies détectées d’après les fichiers de manifeste, titre du README, fichiers `AGENTS.md`/`CLAUDE.md`, nombre de fichiers, extensions principales et contenu de la racine. Les dossiers générés ou cachés (`target`, `node_modules`, `.git`, `.ua`…) sont ignorés.
- « Saisir un chemin… » accepte un chemin local (y compris `~`) et met à jour le répertoire de travail sans appeler de modèle ou d’agent.
- Reprendre une session ouvre une session existante sans en créer une autre.
- Le TUI et crossterm existants sont réutilisés; aucune dépendance nouvelle.

## Contraintes et non-objectifs

- Les rôles internes restent masqués et ne redeviennent pas un choix de l’utilisateur.
- Le workspace est le répertoire courant du processus, pas un nouveau format de configuration.
- Le menu doit rester lisible dans un terminal étroit; le titre ASCII peut être compacté ou tronqué, mais les choix restent utilisables.
- L’écran de chat après le choix d’accueil reste inchangé dans ce lot.

## Validation prévue

- Tests unitaires de navigation/sélection et de génération de nom de session.
- Build et tests Rust hors ligne.
- Vérification visuelle dans un pseudo-terminal avec terminal large et étroit.
- Vérifier qu’un changement de dossier n’effectue aucune requête modèle et qu’un agent sélectionné démarre dans le dossier choisi.
