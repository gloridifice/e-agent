<div align="center">

<img src="logo.png" alt="Logo de e" width="128">

# e

[English](../README.md) | [简体中文](README.zh-CN.md) | [日本語](README.ja-JP.md) | Français

</div>

**e est une interface multi-agent conçue pour rester réactive, faciliter la vérification des actions et limiter les distractions. Elle existe en application de bureau et en interface de terminal (TUI).**

Utilisez [Pi](https://pi.dev/), [Codex](https://developers.openai.com/codex/cli/), [Claude Code](https://code.claude.com/docs/en/overview), [Cursor](https://cursor.com/cli), [Antigravity](https://antigravity.google/docs/getting-started/?tab=cli) et [DeepSeek Harness (DSH)](https://github.com/deepseek-ai/deepseek-harness) via leurs outils en ligne de commande natifs. Commencez une conversation sur le bureau et poursuivez-la dans le terminal, ou inversement.

<div align="center">

[Site officiel et démo interactive](https://blog.koiro.xyz/sites/e-desktop/) · [Télécharger](https://github.com/gloridifice/e-agent/releases)

</div>

## Performances, traçabilité et concentration

| Mesures sur l’application de bureau | Résultat |
|---|---:|
| Temps de défilement hors écran (P50) | **8,648 ms** |
| Mémoire au repos avec 10 onglets ouverts (USS) | **80,203 MiB** |

<details>
<summary>Méthode de mesure</summary>

Version Windows en mode release · 2400 × 1600 px · mise à l’échelle à 200 %

- Processeur : Intel Core i9-13900HX
- GPU : NVIDIA GeForce RTX 5070 Ti Laptop GPU

Dans une conversation simulée de 2 000 messages, nous avons mesuré le temps entre l’envoi de l’événement de défilement et la récupération de l’image depuis le GPU, hors affichage à l’écran. Le résultat est la médiane des P50 de sept essais.

Pour la mémoire, nous avons pris la médiane de cinq relevés au repos par essai en fenêtre masquée avec des sessions simulées, puis la médiane des sept essais. Seule l’USS du processus de bureau est prise en compte, hors `e-server`, processus des agents et mémoire GPU.

</details>

L’application de bureau utilise GPUI plutôt qu’un navigateur intégré pour rester fluide et limiter sa consommation de mémoire. Des couleurs sobres, une hiérarchie visuelle claire et le regroupement des appels d’outils courants en sections repliées vous aident à vous concentrer sur le code. Pour vérifier le travail d’un agent, dépliez ces sections et consultez les sorties de commandes, les modifications enregistrées et les tâches déléguées.

## Démarrage rapide

### Application de bureau

![Une conversation avec une formule, du code Rust et un diagramme Mermaid. Le volet de droite montre les modifications apportées au fichier par l’outil.](desktop.webp)

Depuis [GitHub Releases](https://github.com/gloridifice/e-agent/releases), téléchargez le programme d’installation ou le ZIP portable pour **Windows x64**, ou le DMG pour **macOS (Apple Silicon)**. Ouvrez e, ajoutez un dossier de projet et choisissez un agent.

Sur Apple Silicon (macOS 14 ou version ultérieure), vous pouvez aussi utiliser `brew install --cask gloridifice/tap/e-agent`. La [demande d’ajout à WinGet](https://github.com/microsoft/winget-pkgs/pull/519371) est en cours d’examen.

### TUI

L’application de bureau inclut la TUI et le service local. Pour ajouter les commandes au `PATH`, choisissez une seule méthode d’installation :

| Gestionnaire | Installation |
|---|---|
| Scoop (Windows x64) | `scoop bucket add gloridifice https://github.com/gloridifice/scoop-bucket` puis `scoop install gloridifice/e-agent-tui` |
| Homebrew (macOS 14 ou ultérieur sur Apple Silicon, Linux x64) | `brew install gloridifice/tap/e-agent-tui` |
| mise (les trois plateformes) | `mise use -g 'github:gloridifice/e-agent[matching=TUIONLY_]'` |

Pour installer la même version que l’application de bureau avec mise, ajoutez le numéro de version après `]`, avant le guillemet final, par exemple `@0.5.0`.

Pour une installation manuelle, téléchargez l’archive `TUIONLY_` pour Windows x64, Linux x64 ou macOS (Apple Silicon) depuis [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Vérifiez l’archive avec `SHA256SUMS`, puis extrayez `e` et `e-server` dans le même dossier du `PATH`.

Lancez `e` dans le dossier du projet. Consultez `e --help` pour les options de lancement ou `/help` dans la TUI pour les raccourcis clavier.

### Connecter un agent

Il suffit d’installer l’outil en ligne de commande officiel de l’agent de votre choix et de vous connecter.

🟢 Prise en charge complète, validée par une utilisation prolongée<br>
🟡 Pris en charge, mais pas encore validé par une utilisation prolongée

| Agent | Prise en charge |
|---|---|
| Pi | 🟢 |
| Codex | 🟢 |
| Claude Code | 🟡 |
| Cursor | 🟡 |
| Antigravity | 🟡 |
| DeepSeek Harness (DSH) | 🟡 |

Si vous souhaitez qu’un autre agent soit pris en charge, n’hésitez pas à ouvrir une issue.
La troncature locale limite le contexte envoyé au tour suivant sans effacer l’historique. Voir les [critères de compatibilité des agents](../doco/specs/agent-admission.md).

### Mise à jour

Si vous avez utilisé un gestionnaire de paquets, fermez les deux clients et arrêtez `e-server` avant de mettre à jour les paquets avec ce même gestionnaire. Si vous avez installé séparément les versions de bureau et de terminal, gardez-les à la même version.

Pour une mise à jour manuelle, téléchargez la dernière version depuis [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Fermez les deux clients et arrêtez `e-server`. Relancez le programme d’installation ou remplacez l’application ou le paquet portable en entier. Si vous utilisez uniquement la version terminal, remplacez `e` et `e-server` ensemble à partir de la même archive.

## Fonctionnalités

### Fonctions communes

- Reprenez une conversation, mettez des demandes en attente et changez de modèle ou de niveau de raisonnement entre deux échanges.
- Transférez une conversation à un autre agent ou déléguez des tâches en arrière-plan, selon les agents utilisés.
- Consultez le Markdown au fil de la réponse, le code avec coloration syntaxique, les tableaux, les diagrammes et les différences de code.
- Utilisez `/btw` pour poser une question à part à n’importe quel agent connecté.

### Application de bureau

- Classez les conversations par projet, organisez les onglets et les volets et ancrez le terminal intégré.
- Consultez les galeries d’images, les graphiques et les formules. Glissez des fichiers locaux dans la zone de saisie pour les référencer.
- Dictez vos demandes en local ou dans le cloud et consultez la consommation de votre abonnement pour les agents compatibles.

### TUI

https://github.com/user-attachments/assets/45a75c55-7e3b-4af3-b1e2-1c6306b80358

- Examinez les résultats dans un aperçu redimensionnable ou en mode lecture. Créez une branche ou une copie de conversation dans un volet adjacent.
- Rédigez sur plusieurs lignes avec historique de saisie et complétion des commandes et des chemins.
- Exécutez des commandes locales avec vos droits, hors du contexte du modèle et de l’historique de l’agent.

## Configuration

Ouvrez les paramètres sur le bureau ou saisissez `/settings` dans la TUI. Les deux interfaces partagent les [préférences générales](../doco/specs/configuration-and-storage.md) et sont disponibles en anglais et en chinois simplifié. Dans la TUI, utilisez `/econfig` pour localiser la configuration et personnalisez les [raccourcis](../doco/guides/key-mapping.md) et les [thèmes](../crates/e-tui/assets/themes/).

## Compilation depuis les sources

Git et Rust/Cargo sont nécessaires. Consultez le [guide de développement](../doco/guides/development.md) pour les prérequis par plateforme et la création des paquets de bureau.

```bash
git clone --recurse-submodules https://github.com/gloridifice/e-agent.git
cd e-agent
```

Application de bureau, TUI et service (Windows) :

```bash
cargo build --release --locked -p e-agent -p e-desktop --bins
```

TUI et service uniquement :

```bash
cargo build --release --locked -p e-agent --bins
```

Les exécutables se trouvent dans `target/release/`.

## Licence

Au choix, sous licence [MIT](../LICENSE-MIT) ou [Apache-2.0](../LICENSE-APACHE).

## Développement

**Nous n’acceptons pas de pull requests pour le moment, le temps de mettre en place l’intégration continue pour les contributions externes.**

[Ouvrez une issue](https://github.com/gloridifice/e-agent/issues/new/choose) en anglais ou en chinois. Recherchez d’abord les signalements existants et limitez chaque issue à un seul sujet. Pour un bug, indiquez les étapes de reproduction et le résultat attendu. Pour une suggestion, décrivez le problème à résoudre. Retirez les identifiants et les données privées avant publication.

[Documentation](../doco/README.md) · [Architecture](../doco/architecture.md) · [Tests](../doco/guides/testing.md) · [Dépannage](../doco/guides/troubleshooting.md)
