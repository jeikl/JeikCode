# Updates and Uninstall

The desktop app, a browser opened from another machine, and a headless CLI all support multi-version updates and rollbacks. Windows, macOS, and Linux use the same commands. Prompts follow the JeikCode interface language (Simplified Chinese, English, and Vietnamese).

## Desktop and WebUI

Open the update panel at the top right, choose **Stable** or **Preview**, read the release notes, and install. The desktop app also provides two update modes:

- **Quick Core Hot-Update**: replaces only the core service and UI;
- **Full Desktop Update**: downloads and installs the complete desktop package, updating both the shell and core.

When the update finishes, the page reloads. A phone, another computer, or any other browser connected to the same service updates and rolls back the same way.

### Download Source, Mirror Persistence, and Stop Control

- **Download Source Selection**: Switch between **Global** and **Mainland China** directly in the update dialog to probe latency and select from built-in mirrors (`https://v4.gh-proxy.org` Preferred, `https://gh-proxy.org`, `https://v6.gh-proxy.org`, `https://g.blfrp.cn`) or add custom mirror URLs.
- **Metadata vs. Download Routing**: Version checks and release announcements continue using `https://jeikcode.top/api/releases`, while manifest and package downloads prioritize your selected mirror and automatically fall back to GitHub if needed.
- **Stop Update**: If a download stalls or uses a slow mirror, click **Stop Update** to abort the transfer immediately, clean incomplete temporary files, and restore the source selector.
- **Automatic Persistence**: Installing via `-Mirror`, `--mirror`, or `JEIKCODE_MIRROR` automatically writes `update_region`, `update_mirror`, and `update_custom_mirrors` to the top of `~/.jeikcode/config.toml` so WebUI, Desktop, TUI (`/update`), and CLI (`up`, `down`, `update`) share the same setting.

## Command Line

Run these commands on a headless server. No desktop window is required. Add `-y` to apply configuration changes without a prompt.

### List Published Versions

```bash
jeikcode list
jeikcode list main
jeikcode list beta
```

`list` and `list main` show stable releases. `list beta` shows preview releases. The newest row is marked `latest`. The version you are running is marked `current`.

### Move to a Newer Version

```bash
jeikcode up
jeikcode up main
jeikcode up main vX.Y.Z
jeikcode up beta
jeikcode up beta vX.Y.Z-beta.N
jeikcode upgrade --beta -y
```

`up`, `update`, and `upgrade` are the same command. With no channel, it installs the latest stable release. `up main` installs the latest stable release; a version after it installs that stable release. `up beta` installs the latest preview; a version after it installs that preview. `--main` and `--beta` also work after `upgrade`.

If the target is not newer than the running version, the command tells you to use `down`.

### Install a Specific or Older Version

```bash
jeikcode down main vX.Y.Z
jeikcode down beta vX.Y.Z-beta.N
```

`down` and `downgrade` are the same command. Both the channel and the version are required.

### Return to the Previous Binary on Disk

```bash
jeikcode rollback
```

This swaps the running program with the previous backup kept on disk. It does not download again. `jeikcode up rollback` does the same thing.

## Uninstall

```bash
jeikcode uninstall
jeikcode uninstall simple
jeikcode uninstall all
```

- `jeikcode uninstall` walks through the removal and asks whether to keep user configuration. The program and its PATH entry are always removed.
- `jeikcode uninstall simple` removes only the program and its PATH entry, and keeps user configuration. It asks nothing, so scripts and agents can run it.
- `jeikcode uninstall all` removes the program, its PATH entry, and all user configuration. It asks nothing, so scripts and agents can run it.

User configuration lives in `.jeikcode` under the home directory (`~/.jeikcode` on Unix). When `JEIKCODE_HOME` is set, that directory is used instead. `simple` and `all` stop other running JeikCode processes before removing the program.
