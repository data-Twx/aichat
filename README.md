# AIChat : outil CLI LLM tout-en-un (adaptation française)

[![CI](https://github.com/sigoden/aichat/actions/workflows/ci.yaml/badge.svg)](https://github.com/sigoden/aichat/actions/workflows/ci.yaml)
[![Crates](https://img.shields.io/crates/v/aichat.svg)](https://crates.io/crates/aichat)
[![Discord](https://img.shields.io/discord/1226737085453701222?label=Discord)](https://discord.gg/mr3ZZUB9hG)

> Adaptation française non officielle du projet [sigoden/aichat](https://github.com/sigoden/aichat) (version 0.30.0), publiée sous la même licence MIT/Apache-2.0. L’interface, l’aide CLI, les messages du REPL et la documentation sont traduits en français.

AIChat est un outil CLI LLM tout-en-un proposant un assistant shell, des modes CMD et REPL, le RAG, des outils et agents IA, et bien plus encore.

## Installation

### Gestionnaires de paquets

- **Développeurs Rust :** `cargo install aichat`
- **Utilisateurs Homebrew/Linuxbrew :** `brew install aichat`
- **Utilisateurs Pacman :** `pacman -S aichat`
- **Utilisateurs Windows Scoop :** `scoop install aichat`
- **Utilisateurs Android Termux :** `pkg install aichat`

### Binaires précompilés

Téléchargez les binaires précompilés pour macOS, Linux et Windows depuis les [versions GitHub](https://github.com/sigoden/aichat/releases), extrayez-les et ajoutez le binaire `aichat` à votre `$PATH`.

## Fonctionnalités

### Multi-fournisseurs

Intégrez facilement plus de 20 fournisseurs LLM majeurs via une interface unifiée : OpenAI, Claude, Gemini (Google AI Studio), Ollama, Groq, Azure-OpenAI, VertexAI, Bedrock, Github Models, Mistral, Deepseek, AI21, XAI Grok, Cohere, Perplexity, Cloudflare, OpenRouter, Ernie, Qianwen, Moonshot, ZhipuAI, MiniMax, Deepinfra, VoyageAI et tout fournisseur compatible OpenAI.

### Mode CMD

Découvrez les fonctionnalités puissantes en ligne de commande du mode CMD d’AIChat.

![aichat-cmd](https://github.com/user-attachments/assets/6c58c549-1564-43cf-b772-e1c9fe91d19c)

### Mode REPL

Profitez d’un chat interactif en REPL avec complétion par tabulation, saisie multi-lignes, recherche dans l’historique, raccourcis configurables et invites REPL personnalisées.

![aichat-repl](https://github.com/user-attachments/assets/218fab08-cdae-4c3b-bcf8-39b6651f1362)

### Assistant shell

Améliorez votre efficacité en ligne de commande. Décrivez vos tâches en langage naturel et laissez AIChat les transformer en commandes shell précises. AIChat s’adapte intelligemment à votre système d’exploitation et à votre shell.

![aichat-execute](https://github.com/user-attachments/assets/0c77e901-0da2-4151-aefc-a2af96bbb004)

### Entrées multi-formats

Acceptez diverses formes d’entrée : stdin, fichiers et dossiers locaux, URL distantes, pour une manipulation souple des données.

| Entrée             | CMD                                  | REPL                             |
| ------------------ | ------------------------------------ | -------------------------------- |
| CMD                | `aichat bonjour`                     |                                  |
| STDIN              | `cat data.txt \| aichat`             |                                  |
| Dernière réponse   |                                      | `.file %%`                       |
| Fichiers locaux    | `aichat -f image.png -f data.txt`    | `.file image.png data.txt`       |
| Dossiers locaux    | `aichat -f dir/`                     | `.file dir/`                     |
| URL distantes      | `aichat -f https://example.com`      | `.file https://example.com`      |
| Commandes externes | ```aichat -f '`git diff`'```         | ```.file `git diff` ```          |
| Entrées combinées  | `aichat -f dir/ -f data.txt expliquer` | `.file dir/ data.txt -- expliquer` |

### Rôle

Personnalisez des rôles pour adapter le comportement du LLM, améliorer l’efficacité des interactions et la productivité.

![aichat-role](https://github.com/user-attachments/assets/023df6d2-409c-40bd-ac93-4174fd72f030)

> Un rôle comprend une consigne et une configuration de modèle.

### Session

Maintenez des conversations conscientes du contexte grâce aux sessions, pour une continuité des interactions.

![aichat-session](https://github.com/user-attachments/assets/56583566-0f43-435f-95b3-730ae55df031)

> Le côté gauche utilise une session, le côté droit n’en utilise pas.

### Macro

Rationalisez les tâches répétitives en combinant une série de commandes REPL dans une macro personnalisée.

![aichat-macro](https://github.com/user-attachments/assets/23c2a08f-5bd7-4bf3-817c-c484aa74a651)

### RAG

Intégrez des documents externes à vos conversations LLM pour des réponses plus précises et contextuellement pertinentes.

![aichat-rag](https://github.com/user-attachments/assets/359f0cb8-ee37-432f-a89f-96a2ebab01f6)

### Appel de fonctions

L’appel de fonctions amplifie les LLM en les connectant à des outils et sources de données externes. Cela ouvre un champ de possibilités, permettant aux LLM d’aller au-delà de leurs capacités de base et de traiter un plus large éventail de tâches.

Nous avons créé un nouveau dépôt [https://github.com/sigoden/llm-functions](https://github.com/sigoden/llm-functions) pour vous aider à tirer le meilleur parti de cette fonctionnalité.

#### Outils IA et MCP

Intégrez des outils externes pour automatiser des tâches, récupérer des informations et effectuer des actions directement dans votre flux de travail.

![aichat-tool](https://github.com/user-attachments/assets/7459a111-7258-4ef0-a2dd-624d0f1b4f92)

#### Agents IA (version CLI des GPTs OpenAI)

Agent IA = Instructions (consigne) + Outils (appels de fonctions) + Documents (RAG).

![aichat-agent](https://github.com/user-attachments/assets/0b7e687d-e642-4e8a-b1c1-d2d9b2da2b6b)

### Capacités de serveur local

AIChat inclut un serveur HTTP léger intégré pour un déploiement facile.

```
$ aichat --serve
Chat Completions API: http://127.0.0.1:8000/v1/chat/completions
Embeddings API:       http://127.0.0.1:8000/v1/embeddings
Rerank API:           http://127.0.0.1:8000/v1/rerank
LLM Playground:       http://127.0.0.1:8000/playground
LLM Arena:            http://127.0.0.1:8000/arena?num=2
```

#### Proxy des API LLM

LLM Arena est une plateforme web où vous pouvez comparer différents LLM côte à côte.

Tester avec curl :

```sh
curl -X POST -H "Content-Type: application/json" -d '{
  "model":"claude:claude-3-5-sonnet-20240620",
  "messages":[{"role":"user","content":"hello"}], 
  "stream":true
}' http://127.0.0.1:8000/v1/chat/completions
```

#### LLM Playground

Une application web pour interagir avec les LLM pris en charge directement depuis votre navigateur.

![aichat-llm-playground](https://github.com/user-attachments/assets/aab1e124-1274-4452-b703-ef15cda55439)

#### LLM Arena

Une plateforme web pour comparer différents LLM côte à côte.

![aichat-llm-arena](https://github.com/user-attachments/assets/edabba53-a1ef-4817-9153-38542ffbfec6)

## Thèmes personnalisés

AIChat prend en charge des thèmes sombres et clairs personnalisés, qui mettent en valeur le texte des réponses et les blocs de code.

![aichat-themes](https://github.com/sigoden/aichat/assets/4012553/29fa8b79-031e-405d-9caa-70d24fa0acf8)

## Documentation

- [Guide Chat-REPL](https://github.com/sigoden/aichat/wiki/Chat-REPL-Guide)
- [Guide ligne de commande](https://github.com/sigoden/aichat/wiki/Command-Line-Guide)
- [Guide des rôles](https://github.com/sigoden/aichat/wiki/Role-Guide)
- [Guide des macros](https://github.com/sigoden/aichat/wiki/Macro-Guide)
- [Guide RAG](https://github.com/sigoden/aichat/wiki/RAG-Guide)
- [Variables d’environnement](https://github.com/sigoden/aichat/wiki/Environment-Variables)
- [Guide de configuration](https://github.com/sigoden/aichat/wiki/Configuration-Guide)
- [Thème personnalisé](https://github.com/sigoden/aichat/wiki/Custom-Theme)
- [Invite REPL personnalisée](https://github.com/sigoden/aichat/wiki/Custom-REPL-Prompt)
- [FAQ](https://github.com/sigoden/aichat/wiki/FAQ)

## Licence

Copyright (c) 2023-2025 aichat-developers.

AIChat est mis à disposition selon les termes de la licence MIT ou de la licence Apache 2.0, à votre choix.

Voir les fichiers LICENSE-APACHE et LICENSE-MIT pour les détails de licence.
