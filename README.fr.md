<div align="center">
  <img src="./assets/jeikcode-logo.svg" alt="JeikCode Logo" width="120" />
  <h1>JeikCode: Graphe de Code Natif · Cache KV Extrême · Agent Tout-en-Un Multiplateforme (TUI / WebUI / Desktop)</h1>
  <p><strong>Graphe de Code Natif · Protection du Cache KV 98–99% · Agent Tout-en-Un (TUI, WebUI, Desktop) · Auto-Réparation Rapide</strong></p>
  <p>
    <em>Agent de programmation IA autonome de nouvelle génération conçu pour l'ingénierie logicielle complexe en production — éliminant la saturation du contexte, les boucles d'outils défaillantes et la dégradation du cache.</em>
  </p>
  <p>
    <a href="./README.md"><strong>English (Default)</strong></a> · <a href="./README.zh-CN.md"><strong>简体中文</strong></a> · <a href="./README.zh-TW.md"><strong>繁體中文</strong></a> · <a href="./README.ja.md"><strong>日本語</strong></a> · <a href="./README.ko.md"><strong>한국어</strong></a> · <a href="./README.ru.md"><strong>Русский</strong></a> · <strong>Français</strong> · <a href="./README.es.md"><strong>Español</strong></a> · <a href="./README.de.md"><strong>Deutsch</strong></a> · <a href="./README.ar.md"><strong>العربية</strong></a> · <a href="./README.vi.md"><strong>Tiếng Việt</strong></a>
  </p>
  <p>
    <a href="https://github.com/jeikl/JeikCode/releases" target="_blank">
      <img src="https://img.shields.io/github/v/release/jeikl/JeikCode?color=blue&label=version" alt="version">
    </a>
    <img src="https://img.shields.io/badge/rust-1.93%2B-orange.svg" alt="rust">
    <img src="https://img.shields.io/badge/license-Commercial%20Use%20Requires%20Authorization-blue.svg" alt="license">
    <img src="https://img.shields.io/badge/platform-macOS%20%7C%20Linux%20%7C%20Windows-lightgrey.svg" alt="platform">
    <a href="https://github.com/jeikl/JeikCode" target="_blank">
      <img src="https://img.shields.io/github/stars/jeikl/JeikCode?style=social" alt="GitHub Stars"/>
    </a>
  </p>
  <p>⭐ <a href="https://jeikcode.top"><strong>Site officiel et documentation</strong></a></p>
</div>

---

## ✨ Points forts

JeikCode est un agent de programmation IA basé sur Rust, conçu pour les dépôts réels. Il combine recherche de code en langage naturel, cache de prompts stable et outils personnalisables sur terminal, bureau et WebUI.

- **CodeExplore** : trouvez symboles, chaînes d’appels et dépendances en langage naturel.
- **Cache stable** : gardez les préfixes de prompts stables pour réduire la latence et le coût des tokens.
- **Outils légers** : réduisez les tâches répétitives et les erreurs évitables.
- **Contrôle multiplateforme** : utilisez le même agent sur TUI, WebUI, bureau et serveurs headless, avec prompts, outils, MCP et Skills personnalisables.

<p align="center">
  <img src="./assets/jeikcode-desktop.png" width="900" alt="Espace de travail JeikCode Desktop" />
</p>

## 🚀 Installation et démarrage rapide

[👉 **Utilisateurs en Chine continentale : cliquez ici pour télécharger (Site officiel & miroirs)**](https://jeikcode.top)

### 1. Installation en une ligne et avec l'IA (recommandée)

**Installer avec l'IA (copiez ce prompt vers votre assistant IA)**

```text
Aidez l'utilisateur à installer JeikCode. En cas de doute, vérifiez son OS et son architecture, demandez s'il préfère Bureau + TUI ou TUI uniquement, et donnez votre recommandation : https://jeikcode.top/fr/guide/installation.html
```

**Installation en une ligne (Bureau + TUI automatique)**

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

> Les appareils sans interface (box, NAS, routeurs logiciels) n'ont besoin que du binaire CLI. Voir [Options d'installation](https://jeikcode.top/fr/guide/installation).

### 2. Installation manuelle de l'application de bureau

Application de bureau multiplateforme prête à l'emploi, avec WebUI intégrée et ajout automatique du CLI `jeikcode` au PATH :

| OS / architecture | Programme d'installation | Description |
| :--- | :--- | :--- |
| **Windows** (64-bit) | [📥 **Télécharger l'installateur Windows (.exe)**](https://github.com/jeikl/JeikCode/releases/latest) | Assistant graphique |
| **macOS** (Apple Silicon / Intel) | [🍏 **Télécharger l'installateur macOS (.dmg)**](https://github.com/jeikl/JeikCode/releases/latest) | Compatible Apple Mac |
| **Linux** (x64 : Debian / Ubuntu / universel) | [🐧 **Télécharger le paquet Linux (.deb / .AppImage)**](https://github.com/jeikl/JeikCode/releases/latest) | Paquet autonome |

> 🍎 **macOS : corriger le message « application endommagée et ne peut pas être ouverte »** :
> Glissez l'application dans `/Applications`, puis exécutez dans le terminal :
> `xattr -cr "/Applications/JeikCode Desktop.app"`

---

## 🖼️ Aperçu du produit

### CodeExplore

Construisez le graphe de code directement depuis WebUI avec `/init`.

<p align="center">
  <img src="./assets/jeikcode-codegraph.png" width="900" alt="Construire un graphe de code depuis WebUI" />
</p>

### Efficacité du cache

Consultez la consommation de tokens et de cache après chaque requête.

<p align="center">
  <img src="./assets/jeikcode-cache.png" width="900" alt="Statistiques de cache JeikCode" />
</p>

---

## 💡 Démarrage rapide

Placez-vous dans n'importe quel dépôt de code et lancez :

```bash
cd /path/to/your/project
jeikcode
```

Options CLI courantes :
```bash
# Démarrer dans un répertoire donné
jeikcode -C /path/to/project

# Ouvrir la WebUI dans le navigateur
jeikcode webui

# Continuer la session précédente
jeikcode -c

# Exécution autonome d'une tâche (CI/CD et scripts)
jeikcode -p "Investigate and fix OAuth callback 404 issue"

# Mise à jour en un clic vers la dernière version
jeikcode update
```

---

## 📝 Journal des modifications (Changelog)

> Historique complet dans [CHANGELOG.md](./CHANGELOG.md) et [GitHub Releases](https://github.com/jeikl/JeikCode/releases).

---

## ☕ Support et sponsoring

Si JeikCode améliore votre flux de travail, vous pouvez soutenir le développement continu et la maintenance open source !

<div align="center">
  <img src="./assets/jeikpaypal.jpg" width="220" alt="PayPal Sponsor QR Code" style="border-radius: 8px; box-shadow: 0 4px 12px rgba(0,0,0,0.15);" />
</div>

---


## 📄 Licence

Ce projet utilise la **licence d’autorisation commerciale JeikCode**. L’utilisation, la modification et la distribution non commerciales sont libres. Toute utilisation commerciale nécessite l’autorisation écrite préalable de l’auteur. Voir [LICENSE](./LICENSE).
