# Plateformes prises en charge

JeikCode propose deux gammes de produits issues du même cœur Rust :

- **Headless** — un binaire autonome `jeikcode`. Il intègre la WebUI, l'API HTTP, l'installateur de service hôte (`systemd` / `procd` / `launchd` / tâche d'ouverture de session Windows) ainsi que l'outil de mise à jour automatique. Aucun Node.js, WebView ni environnement de bureau n'est requis.
- **Desktop** — une enveloppe Tauri légère qui ouvre la même WebUI intégrée et copie la même CLI dans votre `PATH`.

Cette page constitue la source de référence unique pour ce que le pipeline de publication délivre réellement. Les tableaux ci-dessous sont générés à partir de [`scripts/platforms.json`](https://github.com/jeikl/JeikCode/blob/main/scripts/platforms.json) et vérifiés en CI.

---

## Politique de prise en charge

- **Espace utilisateur 64 bits uniquement.** Les binaires publiés ciblent `x86_64` et `aarch64`. Un espace utilisateur 32 bits sur matériel 64 bits (`armv8l`) n'est pas pris en charge par les artefacts actuels.
- **Disque :** au moins **256 Mo libres** pour le binaire, le cache de semences intégré, l'index de code SQLite et les fichiers de session.
- **Mémoire :** le binaire lui-même est léger ; 512 Mo de RAM suffisent pour la TUI ou le démon sur de petits projets. CodeGraph conserve le graphe de symboles de l'espace de travail en mémoire : les dépôts de taille moyenne bénéficient donc de 1 Go ou plus, et les compilations ou tests lancés par l'agent nécessitent leur propre marge mémoire.
- **Vérification, pas seulement compilation.** Chaque artefact publié est contrôlé pour vérifier le bon type de machine ; les artefacts Linux doivent être statiques et compatibles avec la taille de page ; les artefacts Linux sont soumis à des tests de fumée (`--version` + `--host` + `GET /health`) en natif ou sous QEMU avant publication.

---

## CLI Headless

<!-- >>> platforms:cli -->
| Binaire headless | OS | Architecture | Notes |
| --- | --- | --- | --- |
| `darwin-arm64` | macOS | ARM64 | Binaire Mach-O |
| `darwin-x64` | macOS | x64 | Binaire Mach-O |
| `linux-arm64` | Linux | ARM64 | Binaire musl statique |
| `linux-x64` | Linux | x64 | Binaire musl statique |
| `windows-arm64` | Windows | ARM64 | Binaire `.exe` |
| `windows-x64` | Windows | x64 | Binaire `.exe` |
<!-- <<< platforms:cli -->

Installez avec la commande officielle en une ligne :

```bash
# Linux / macOS / OpenWrt
curl -fsSL https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.sh | sh
```

```powershell
# Windows (PowerShell)
irm https://raw.githubusercontent.com/jeikl/JeikCode/main/scripts/install.ps1 | iex
```

Démarrez un serveur headless (l'enveloppe Desktop n'est pas nécessaire) :

```bash
jeikcode --host 0.0.0.0 --port 4096 --token sk-your-secret-token
# ou, de manière équivalente :
jeikcode serve --host 0.0.0.0 --port 4096 --token sk-your-secret-token
```

Ouvrez ensuite `http://<host>:4096/?token=sk-your-secret-token`.

---

## Desktop

<!-- >>> platforms:desktop -->
| Paquet Desktop | OS | Architecture | Formats |
| --- | --- | --- | --- |
| `windows-x64` | Windows | x64 | NSIS `.exe` |
| `macos-arm64` | macOS | ARM64 | `.dmg` / `.app` |
| `macos-x64` | macOS | x64 | `.dmg` / `.app` |
| `linux-x64` | Linux | x64 | `.deb` / `.AppImage` |
<!-- <<< platforms:desktop -->

Les installateurs Desktop sont destinés aux machines avec interface graphique. Les appareils headless (boîtiers, NAS, routeurs, runners CI) doivent utiliser le binaire CLI à la place — l'enveloppe Tauri ajoute une dépendance WebView système sans apporter aucune capacité headless.

---

## Volontairement non publiées

| Plateforme | Statut | Raison |
| --- | --- | --- |
| HarmonyOS / OpenHarmony | Non pris en charge | Prise en charge supprimée du pipeline de publication, de l'installateur, de l'outil de mise à jour et du wrapper npm. |
| ARM 32 bits (`armv7l` / `armv8l`) | Pas encore publié | Suivi comme future cible **limitée** : une compilation musl statique `armv7` est réalisable, mais elle ne fait pas partie du manifeste de publication actuel. L'installateur échoue avec un message explicite exigeant du 64 bits au lieu de télécharger un mauvais binaire. |
| x86 32 bits (`i386` / `i686`) | Non pris en charge | Aucune base significative d'appareils non bas de gamme pour cet agent. |
| MIPS / MIPSEL | Non pris en charge | Cible Rust tier-3 sans `std` précompilée ; non viable pour le budget de publication. |
| Android 32 bits / Termux | Non pris en charge | Aucun artefact Android n'est compilé ; utilisez plutôt un hôte Linux 64 bits. |

L'installateur et `jeikcode upgrade` échouent tous deux de manière sûre sur ces plateformes avec une erreur lisible — ils ne se rabattent jamais sur le binaire d'une autre architecture.

---

## Ce que la CI vérifie par plateforme

| Artefact | Vérification d'architecture | Test de fumée à l'exécution |
| --- | --- | --- |
| `linux-x64` | ELF `x86_64`, sans `PT_INTERP`, statique | `--version` + `--host` + `/health` |
| `linux-arm64` | ELF `aarch64`, statique, alignement `PT_LOAD` ≥ 16 KiB | `--version` + `--host` + `/health` sous `qemu-aarch64` |
| `windows-x64` / `windows-arm64` | Machine PE `0x8664` / `0xAA64` | `--version` natif sur `windows-latest` (x64) |
| `darwin-x64` / `darwin-arm64` | Type CPU Mach-O | `--version` natif sur runners macOS |
| Headless arm64 (source) | Compilation native `ubuntu-24.04-arm` | `cargo test --workspace --lib` + `--version` + `--host` + `GET /health` |
| Installateur (arm64) | Fixture de manifeste natif `linux-arm64` | `scripts/test_installers.py` sur arm64 natif |

> Le test de fumée headless est le critère d'acceptation : une compilation qui se contente de réussir à la construction n'est pas considérée comme une plateforme prise en charge.