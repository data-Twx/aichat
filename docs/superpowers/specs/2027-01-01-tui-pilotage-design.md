# Design — TUI de pilotage (panneau d’activité)

## Intention

Pendant une session de code, voir en permanence ce que fait l’agent : tour en cours, outils et commandes, fichiers modifiés. Le chat reste la zone principale ; l’information supplémentaire ne doit pas demander de changer d’écran.

## Approche retenue

Option B : un panneau d’activité à droite (30 % de la largeur), à côté du chat. Crossterm est conservé, aucune dépendance nouvelle.

## Design

- Colonnes : dossier/RAG/sessions (gauche, inchangé) · chat (centre) · activité (droite, 30 % de la largeur).
- Le panneau apparaît seulement si le terminal fait au moins 110 colonnes ; en dessous, le chat occupe la place.
- Contenu du panneau, déduit de l’historique sans nouvel état :
  - tour courant (`⏳ Réflexion… (tour n/40)`) ;
  - outils récents (`⚙ …`, dont les commandes `cmd_run` avec leur code de retour) ;
  - fichiers modifiés (`✓ Fichier modifié…`).
- Redessin : l’écran n’est plus effacé entièrement à chaque image ; chaque ligne est effacée avant écriture, pour limiter le scintillement.

## Contraintes

- Le menu, la saisie et les raccourcis ne changent pas.
- Les lignes de l’historique restent identiques : le panneau ne fait que les relire.
- Les terminaux étroits gardent la mise en page actuelle.

## Validation

- Tests unitaires sur l’extraction des lignes du panneau (tour, outils, fichiers).
- Build et tests hors ligne.
- Rendu vérifié par l’utilisateur dans `cargo run --locked --offline`.
