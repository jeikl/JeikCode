# Installation rapide (Terminal, Desktop, Autonome)

JeikCode propose deux gammes de produits issues du même cœur Rust :

- **Headless** — un binaire autonome `jeikcode` incluant la WebUI intégrée, l'API HTTP, l'enregistrement en tant que service hôte et la mise à jour automatique. C'est le bon choix pour les boîtiers, NAS, serveurs et la CI.
- **Desktop** — une enveloppe Tauri pour les machines avec interface graphique. Elle ouvre la même WebUI et ajoute la CLI au `PATH`.

## Téléchargement Desktop

L'application de bureau prend en charge **Windows, macOS et Linux**.

[Télécharger l'installateur Desktop de JeikCode](https://github.com/jeikl/JeikCode/releases/latest)

> Correctif macOS « l'application est endommagée » : glissez l'application dans `/Applications`, puis exécutez `xattr -cr "/Applications/JeikCode Desktop.app"`.

## Ligne de commande du terminal (Terminal / TUI)

Le moteur principal est écrit en Rust et prend en charge Linux, macOS, Windows et OpenWrt sur x64 / ARM64 :

```bash [Linux / macOS / OpenWrt]
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell [Windows (PowerShell)]
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

L'installateur détecte votre système d'exploitation et l'architecture du processeur, lit le manifeste de publication, vérifie le SHA256 et la taille du fichier, puis installe un binaire unique.

## Binaire autonome et compilation depuis les sources

Les ressources de publication sont **un exécutable par cible** (`.exe` sous Windows, sans archive). Téléchargez depuis [GitHub Releases](https://github.com/jeikl/JeikCode/releases), rendez-le exécutable et placez-le dans votre `PATH`.

Pour compiler depuis les sources (Rust 1.93+, fixé par `rust-toolchain.toml`) :

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```