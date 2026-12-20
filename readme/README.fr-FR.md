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

## Caractéristiques principales

### Performances

| Mesures sur l’application de bureau | Résultat |
|---|---:|
| Temps de traitement du défilement sur 2 000 entrées | **5,60 ms** |
| Mémoire privée au repos (USS) | **38,43 MiB** |

<details>
<summary>Méthode de mesure</summary>

Le temps de traitement correspond à la médiane des P50 de sept essais en mode release. Il ne mesure pas la latence de bout en bout.

La mémoire correspond à la médiane de l’USS du processus de bureau sur sept lancements de la démo en fenêtre masquée, avec cinq relevés au repos par lancement. Elle exclut `e-server`, les processus des agents et la mémoire GPU.

</details>

L’application de bureau utilise GPUI sans embarquer de moteur de navigateur. Nous veillons à préserver la fluidité de l’interface et à limiter la consommation de mémoire.

### Traçabilité

Consultez les appels d’outils, les sorties de commandes, les différences enregistrées et les tâches déléguées pour vérifier les actions d’un agent.

### Concentration

Les appels d’outils courants sont regroupés et repliés. Dépliez un groupe pour en examiner le détail.

## Démarrage rapide

### Application de bureau

Téléchargez le programme d’installation (`setup.exe`) ou le ZIP portable depuis [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Les deux contiennent l’application de bureau, la TUI et le service local. Ouvrez e, ajoutez un dossier de projet et choisissez un agent.

> L’application de bureau est actuellement disponible uniquement pour Windows x64. La prise en charge d’autres plateformes est prévue.

### TUI (Windows et Linux x64)

Installez le client de terminal et le service local depuis [crates.io](https://crates.io/crates/e-agent) :

```bash
cargo install e-agent --locked
```

Vous pouvez aussi télécharger le ZIP Windows ou l’archive tar Linux depuis [GitHub Releases](https://github.com/gloridifice/e-agent/releases). Vérifiez l’archive avec `SHA256SUMS`, puis extrayez `e` et `e-server` dans le même dossier du `PATH`.

Lancez `e` dans le dossier du projet. Consultez `e --help` pour les options de lancement ou `/help` dans la TUI pour les raccourcis clavier.

### Connecter un agent

Installez au moins un agent et authentifiez-vous avec son outil en ligne de commande. Chaque agent gère ses propres identifiants et sessions natives.

- **Pi (par défaut) :** `npm install --global @earendil-works/pi-coding-agent`
- **Codex, Claude Code, Cursor ou Antigravity :** installez l’outil correspondant (`codex`, `claude`, Cursor Agent ou `agy`) et ajoutez-le au `PATH`.
- **DSH :** installez [Git](https://git-scm.com/), puis exécutez `npm install --global pnpm @deepseek-ai/dsh` et `e dsh setup`. La passerelle ne permet actuellement qu’une tentative d’envoi par connexion. Consultez le [guide DSH](../doco/guides/dsh-integration.md).

### Mise à jour

Fermez les deux clients et arrêtez `e-server`. Relancez le programme d’installation, remplacez le paquet portable ou les deux exécutables CLI d’une même version, ou répétez la commande Cargo. Si Cargo répertorie `e-server` comme paquet distinct, désinstallez d’abord ce paquet. Si vous utilisez DSH, relancez `e dsh setup` et redémarrez DSH après chaque mise à jour de e ou de DSH.

## Fonctionnalités

### Fonctions communes

- Reprenez une conversation, mettez des demandes en attente et changez de modèle ou de niveau de raisonnement entre deux échanges.
- Transférez une conversation à un autre agent ou déléguez des tâches en arrière-plan, selon les agents utilisés.
- Consultez le Markdown au fil de la réponse, le code avec coloration syntaxique, les tableaux, les diagrammes et les différences de code.

### Application de bureau

![Une conversation avec une formule, du code Rust et un diagramme Mermaid. Le volet de droite montre les modifications apportées au fichier par l’outil.](desktop.webp)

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
