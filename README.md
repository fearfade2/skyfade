<p align="center"><b>English</b> &nbsp;·&nbsp; <a href="README.ru.md">Русский</a></p>

<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skyfade-dark.svg">
    <img src="docs/skyfade-light.svg" alt="Skyfade" width="270">
  </picture>
</h1>

<p align="center">
  <b>Ask a question about your screen or guide an AI through a task, one step at a time.</b><br>
  Use a local vision model or connect your own API. The desktop interface is in Russian.
</p>

<p align="center">
  <a href="https://github.com/fearfade2/skyfade/raw/refs/heads/desktop-agent/downloads/skyfade-0.2.2-preview-linux-x86_64.tar.gz"><b>Download 0.2.2 Preview for Linux x86_64</b></a>
  &nbsp;·&nbsp; <a href="downloads/SHA256SUMS">SHA-256</a>
  &nbsp;·&nbsp; <a href="docs/tour.gif">Watch the tour</a>
  &nbsp;·&nbsp; <a href="https://github.com/fearfade2/skyfade/releases/tag/v0.1.5">Stable 0.1.5</a>
</p>

<p align="center">
  <a href="docs/agent.png"><img src="docs/agent.png" width="960" alt="Skyfade 0.2.2 with shortcuts on the left, the task composer below and approval settings on the right"></a>
</p>

## Two ways to work

| Mode | Try asking | What happens |
| --- | --- | --- |
| **Screen overview**<br>Обзор экрана | “What does this error message mean?” | The model gets one screenshot and your question. Skyfade leaves your mouse and keyboard alone. |
| **Supervised task**<br>С подтверждением | “Find the word ‘sketch’ in my open note.” | Skyfade shows the next action in a floating panel. Check the target, then press <kbd>F8</kbd> to approve that step or <kbd>F9</kbd> to stop. |

Clicks, drags, typing and shortcuts always need approval. You can let Skyfade move the pointer and scroll automatically. A task ends after 16 steps or five minutes, whichever comes first.

## Inside Skyfade

<table>
  <tr>
    <td width="50%"><a href="docs/scenarios.png"><img src="docs/scenarios.png" alt="Six example tasks, from finding text to scrolling a page"></a><br><b>Scenarios</b><br>Pick an example, edit the draft and save it as a favorite.</td>
    <td width="50%"><a href="docs/appearance.png"><img src="docs/appearance.png" alt="Four themes, accent swatches and the reduced motion switch"></a><br><b>Appearance</b><br>Choose a theme, share a custom palette or reduce motion.</td>
  </tr>
  <tr>
    <td width="50%"><a href="docs/remote.png"><img src="docs/remote.png" alt="Connection settings for an HTTPS model provider"></a><br><b>Model access</b><br>Connect a local model or use an API key for one session.</td>
    <td width="50%"><a href="docs/control.png"><img src="docs/control.png" alt="Desktop control settings with approval and stop shortcuts"></a><br><b>Desktop controls</b><br>Check the approval keys and session limits before a task.</td>
  </tr>
</table>

## Run the Linux preview

Use an **X11** session with XTest, glibc 2.35 or later and `xdotool` for text and shortcuts. Desktop input on Wayland is unsupported. Download the archive and [checksum file](https://raw.githubusercontent.com/fearfade2/skyfade/desktop-agent/downloads/SHA256SUMS) into the same directory, then run as a regular user.

```sh
sha256sum -c SHA256SUMS &&
tar -xzf skyfade-0.2.2-preview-linux-x86_64.tar.gz &&
cd skyfade-0.2.2-preview-linux &&
./skyfade
```

For a practice note without desktop input, run `./skyfade --demo`. Use `./skyfade --classic` for the older editor and chat.

1. Open **Настройки → Модель и доступ**. Choose a vision model running in llama.cpp at `127.0.0.1:8080` or select **Через API** for an HTTPS Chat Completions provider. In 0.2.2, **Получить модели** uses the entered key for this session. **Сохранить ключ** stores it in the system keyring.
2. Hide private windows and notifications. Choose a mode, enter a task and press <kbd>Ctrl</kbd> + <kbd>Enter</kbd>. Check who will receive your screen before you grant access for this task.
3. For a supervised task, switch to your target app within four seconds using <kbd>Alt</kbd> + <kbd>Tab</kbd>. Check each proposal. Stop if the model picks the wrong target.

> **What the model sees** · A capture includes the whole visible desktop, even unrelated windows. Supervised tasks send a fresh image, your goal and a summary of earlier actions at each step. A hosted provider may retain requests and charge for them. Stopping cannot recall a request or undo an action.

<details>
<summary><b>Shortcuts, history and saved data</b></summary>

| Shortcut | Action |
| --- | --- |
| Ctrl + K | Search this session’s tasks |
| Ctrl + D | Open favorite templates |
| Ctrl + B / Ctrl + Shift + B | Toggle the sidebar / task details |
| Ctrl + Q | Quit, including when the tray is enabled |

History stays in memory until you quit. Favorites are saved locally as plain text. Keep passwords and keys out of tasks and templates. Reusing a draft requires fresh approval. To remove a saved key, use **Забыть ключ** in model settings. Revocation is handled separately by the provider.

</details>

## Source and releases

The download and screenshots above show **0.2.2 Preview**. The [Rust source](Cargo.toml) in this branch builds **0.2.1**. The exact 0.2.2 source is unavailable here. The Windows adapter still needs native testing. [Stable 0.1.5](https://github.com/fearfade2/skyfade/releases/tag/v0.1.5) has the earlier editor interface.

[Build 0.2.1](docs/SOURCE.md) · [Voice input](docs/VOICE.md) · [Project origins](PROVENANCE.md) · [Third-party notices](THIRD-PARTY-NOTICES.txt) · [Inter license](Inter-OFL.txt)
