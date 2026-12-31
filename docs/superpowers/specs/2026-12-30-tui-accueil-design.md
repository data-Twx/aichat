# Design — Accueil TUI et démarrage des agents

## Intention

Présenter un écran d’accueil identifiable à chaque lancement interactif d’AIChat Code, afin de choisir un agent, un dossier de travail ou une session avant de commencer. L’utilisateur ne doit pas avoir à demander à un agent de changer de répertoire.

## Approches considérées

1. **Accueil TUI à chaque lancement (retenu)** : choix visibles et navigables immédiatement; adapté à l’objectif d’initialiser agent et dossier au démarrage.
2. **Accueil au premier lancement seulement** : plus rapide ensuite, mais oblige à retrouver une commande pour changer d’agent ou de workspace.

## Design proposé

- L’écran affiche un titre ASCII « AICHAT-CODE », le dossier courant et une liste sélectionnable par ↑/↓ et Entrée; les chiffres servent de raccourcis.
- Les choix sont : `code`, `analyst`, `plan`, changer de répertoire, reprendre une session, démarrer une conversation sans agent.
- Choisir un agent crée une session automatiquement nommée et enregistrée, dans le répertoire courant. Aucune question de nom ou de sauvegarde n’interrompt le démarrage.
- « Changer de répertoire » demande un chemin local, puis met à jour le répertoire de travail sans appeler de modèle ou d’agent.
- Reprendre une session ouvre une session existante sans en créer une autre.
- Échap quitte l’application; « Sans agent » reste une option explicite.
- L’accueil concerne le démarrage TUI interactif sans tâche CLI explicite. Les invocations CLI directes, notamment `--agent`, conservent leur comportement.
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
