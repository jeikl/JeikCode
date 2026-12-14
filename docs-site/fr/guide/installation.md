# Installation rapide (Script en une ligne, Bureau, Binaire autonome)

JeikCode propose deux éditions reposant sur le même cœur Rust :

- **Headless / TUI** — un binaire `jeikcode` autonome intégrant WebUI, API HTTP, enregistrement de service système et auto-mise à jour. Idéal pour les serveurs, NAS, routeurs OpenWrt, boîtiers et CI.
- **Bureau (Desktop)** — une interface Tauri pour systèmes graphiques ouvrant la même WebUI et ajoutant `jeikcode` au `PATH`.

## Installation en une ligne (Recommandé : Bureau + TUI automatiques)

Le script d’installation détecte automatiquement votre système et architecture CPU, vérifie le SHA256 et la taille du fichier, puis vous guide pour installer Bureau ou TUI selon votre plateforme. Choisissez l’un des trois canaux ci-dessous :

### 1. Site officiel JeikCode (Chine continentale + International, Recommandé)

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://jeikcode.top/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://jeikcode.top/install.ps1 | iex
```

### 2. Script natif GitHub

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

**Windows (PowerShell)**

```powershell
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 3. Miroir ou proxy GitHub personnalisé

Une seule variable `JEIKCODE_MIRROR` gère les préfixes proxy GitHub, les modèles `{url}` et les miroirs Releases :

**Linux / macOS / OpenWrt (Terminal / Shell)**

```bash
# Avec un préfixe proxy GitHub (ex. ghfast.top)
curl -fsSL https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://ghfast.top sh

# Ou avec votre propre miroir Releases
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | JEIKCODE_MIRROR=https://your-mirror.example.com/releases sh
```

**Windows (PowerShell)**

```powershell
# Avec un préfixe proxy GitHub (ex. ghfast.top)
$env:JEIKCODE_MIRROR="https://ghfast.top"; irm https://ghfast.top/https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex

# Ou avec votre propre miroir Releases
$env:JEIKCODE_MIRROR="https://your-mirror.example.com/releases"; irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

### 4. Installation non interactive (pour Agent / CI)

```bash
# Linux / macOS / OpenWrt : -y accepte le choix par défaut, -n installe uniquement le TUI
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -y
curl -fsSL https://jeikcode.top/install.sh | sh -s -- -n
```

```powershell
# Windows (PowerShell) : -y installe Desktop, -n installe uniquement le TUI
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -y
& ([scriptblock]::Create((irm https://jeikcode.top/install.ps1))) -n
```

## Installation manuelle du Bureau

Si vous souhaitez télécharger et installer manuellement l’application graphique pour **Windows, macOS ou Linux**, récupérez l’installeur sur GitHub Releases :

[Télécharger manuellement JeikCode Desktop](https://github.com/jeikl/JeikCode/releases/latest)

> Astuce macOS (téléchargement via navigateur) : si macOS indique que *« JeikCode Desktop.app est endommagé »*, glissez l’application dans `/Applications` puis exécutez `xattr -cr "/Applications/JeikCode Desktop.app"`. Le script d’installation en une ligne gère cela automatiquement.

## Binaire autonome et compilation depuis les sources

Les livrables sont **un exécutable par cible** (`.exe` sous Windows, sans archive). Téléchargez depuis [GitHub Releases](https://github.com/jeikl/JeikCode/releases), rendez le fichier exécutable et placez-le dans votre `PATH`.

Compiler depuis les sources (Rust 1.93+, figé par `rust-toolchain.toml`) :

```bash
git clone https://github.com/jeikl/JeikCode.git
cd JeikCode
cd webui && npm run build && cd ..
cargo install --path crates/jeikcode-cli --bin jeikcode --locked
```
