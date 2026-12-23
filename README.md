# Giternium

Un client git natif pour macOS, écrit en Rust avec [GPUI Kit](https://github.com/longbridge/gpui-kit).
Il reprend l'esprit de [peek](https://github.com/hyoban/peek) et y ajoute un graphe des commits.

## Installer

```bash
./build.sh --install
```

L'app arrive dans `~/Applications/Giternium.app`. Il faut Rust et les outils de ligne de commande de Xcode.
Sans `--install`, elle reste dans `build/`.

Pour ouvrir un dépôt depuis un terminal :

```bash
open -na Giternium --args "$PWD"
```

| Outil | Sert à |
| --- | --- |
| `git` | tout |
| `claude` | conversations, relectures, messages de commit |
| `gh` | lister et ouvrir les pull requests |
| `rust-analyzer` | aller à la définition en Rust : `rustup component add rust-analyzer` |
| `typescript-language-server` | idem en TypeScript et JavaScript : `npm install -g typescript-language-server typescript` |

Seul `git` est indispensable.

## Les trois modes

- **Changements** (⌘1) : le diff des modifications en cours, d'un commit, d'une branche ou entre deux commits.
  On y choisit les fichiers à commiter, on annote des lignes, on marque les fichiers vus.
- **Fichiers** (⌘2) : le dépôt à n'importe quel commit, avec aperçu des images et du Markdown.
- **Graphe** (⌘3) : toutes les branches, tags et stashes. ⌘-clic sur un second commit pour comparer,
  clic droit pour les actions. Rien n'y réécrit l'historique.

## Raccourcis

| | |
| --- | --- |
| ⌘O | ouvrir un dossier |
| ⌘F | chercher dans le mode affiché |
| ⌃⌘↑ ⌃⌘↓ | changement précédent, suivant |
| ⌥⌃⌘↑ ⌥⌃⌘↓ | fichier précédent, suivant |
| ⌃⌘D | côte à côte ou unifié |
| ⌃⌘I | panneau de droite |
| ⌘B | changer de branche ou ouvrir une PR |
| ⇧⌘N | créer une branche |
| ⌘P | publier : message par Claude, commit, push |
| ⇧⌘P | pull (sans fusion implicite) |
| ⌘R | actualiser |
| ⇧⌘A, ⇧⌘E, ⇧⌘R | demander à Claude, expliquer, relire |
| ⌃\` ou ⌘J | terminal |
| F12 ou ⌘-clic | aller à la définition |
| ⌃⌘← ⌃⌘→ | fichier précédent, suivant dans la visite |
| ⌘, | réglages |

## Bon à savoir

- Claude ne reçoit que des outils de lecture : il ne peut ni modifier un fichier, ni lancer une commande.
  Le diff affiché et ce qu'il choisit de lire dans le dépôt sont envoyés à Anthropic, avec votre compte Claude Code.
- Les réglages et les conversations sont dans `~/Library/Application Support/Giternium`.
  Les notes posées sur un diff durent tant que l'app est ouverte.
- La langue suit celle du système ; tous les textes sont dans `src/strings.rs`.

## Développer

```bash
cargo run -- /chemin/du/depot
cargo test
```

`cargo test -- --ignored` essaie aussi le vrai `rust-analyzer`, s'il est installé.

| Fichier | Rôle |
| --- | --- |
| `src/git/` | lecture de git, calcul du graphe, commandes qui écrivent |
| `src/store.rs` | l'état d'un dépôt ouvert, partagé par les vues |
| `src/workspace.rs` | la fenêtre, les menus et les raccourcis |
| `src/changes.rs`, `files.rs`, `graph_view.rs`, `history.rs` | les vues |
| `src/chat.rs`, `claude.rs` | le panneau Claude et l'appel à Claude Code |
| `src/terminal.rs`, `lsp.rs` | le terminal et les serveurs de langage |

## Licence

[MIT](LICENSE). Les mentions des projets dont Giternium s'inspire sont dans [LICENSES.md](LICENSES.md).
