**English** · [Русский](SOURCE.ru.md) · [0.2.2 download](../README.md)

# Skyfade 0.2.1 from source

This guide covers the source on the `desktop-agent` branch. The packaged 0.2.2 preview has different theme and API settings.

## Build and run

Install Rust 1.89+ with Cargo. For Linux, use a local X11 desktop with XTest and install `xdotool` for text and shortcuts. Wayland input is unavailable. The Windows adapter targets the primary monitor and still needs native testing. Run these commands in this source directory, next to `Cargo.toml`.

```sh
cargo test --locked
cargo run --release --locked --bin okno-assistant
```

## Give it a task

1. Open **Настройки → Модель и доступ** (Settings → Model and access). Select a vision-capable llama.cpp server on `127.0.0.1:8080`, or **Через API** for an HTTPS Chat Completions provider. For a compatible provider without a preset, choose **Свой API** and supply its HTTPS endpoint. Save the key in the system keychain, then select a vision-capable model from the list or enter its ID manually. Changes apply immediately. Choose **Вернуться в приложение** to return.
2. Open a blank test document. Hide private windows and notifications. Try “Find the word sketch in the editor”. Press the arrow or **Ctrl+Enter**, check which model receives your screen and select **Разрешить и начать** to grant capture for this task.
3. Switch to the target window with **Alt+Tab** within four seconds. Read the proposed action and check the marked position. **F8** approves one step. **F9** or **Стоп** stops the session. On Windows the focused app can also receive these keys.
4. The result opens in the conversation above the composer. Use **Недавние** or **Ctrl+K** to find earlier tasks. The upper-right panel button reveals task details. Each run stops after 16 steps or five minutes. Any model can misidentify a target. Stop if the proposed action looks wrong.

<p align="center"><img src="step.png" width="494" alt="Reviewing one proposed click in the isolated test desktop"></p>

| Action | Approval |
| --- | --- |
| Click, double-click, right-click, drag | F8 for each action |
| One line of text, selected navigation or editing keys | F8 for each action |
| Point and scroll | F8 by default, optional automatic navigation |
| Read the next frame and wait | Within the approved task |

## Capture, templates and the tray

- **Обзор экрана** takes one screenshot four seconds after you grant access. No window selection or F8 action is required. Hide private windows and notifications first. The model can describe the image; Skyfade does not accept desktop commands for this mode.
- **Избранное** or **Ctrl+D** opens local templates. Choose **Из черновика** to save a draft or **В избранное** beside an answer to start with your original task. Review the title, text and **Только обзор** (read-only) switch, then click **Сохранить**. New templates default to read-only. Up to 24 templates can be renamed, edited or deleted. Templates contain only those three fields; they are ordinary local text, not encrypted. Do not include passwords or API keys.
- Clicking a template or **Повторить** only fills the composer. If another draft is present, Skyfade asks before replacing it. The imported text cannot resume a running session or restore automatic navigation. Repeating an observation keeps the task read-only, as does inserting a template into a read-only draft. Review the text and mode, then send it and grant fresh access.
- If the system tray is available and closing to the tray is enabled, closing the window stops active work and leaves the icon accessible. Left-click to reopen and use the context menu to quit. Closing without a supported tray exits the app. **Ctrl+Q** requests a full exit.

## Connections and storage

A successful key save uses the system vault (Linux Secret Service or Windows Credential Manager). Restarting or closing to the tray is not a request to delete that key. **Забыть ключ** removes the local credential after confirmation; this does not revoke it at the provider. The endpoint and model ID alone do not prove the key was stored. A successful connection can request the provider's model list using the API key. Catalog lookup does not send a screenshot or start a generation. Enter the model ID manually when a provider has no compatible list.

On Linux, Skyfade needs libsecret and an unlocked, persistent default collection. If there is no default, open your system password manager. In [KWallet Manager](https://docs.kde.org/trunk_kf6/en/kwalletmanager/kwalletmanager/introduction.html), check the configured default wallet (usually `kdewallet`); create it if missing, or unlock it if it already exists. In [GNOME Passwords and Keys](https://help.gnome.org/seahorse/keyring-change-default.html), select a persistent default keyring. Retry saving in Skyfade. Enter the vault password only in your operating system's own dialog. Skyfade does not create a system wallet or silently save the API key in plaintext.

On Linux, **Проверить хранилище** (Check keyring) appears after a storage issue. It checks whether a persistent default vault is available and unlocked without opening the wallet, searching its items, saving a key or contacting the provider. Retry saving explicitly when it is ready.

Display preferences, nonsecret connection metadata and explicitly saved templates use separate files in `$XDG_CONFIG_HOME/Skyfade` (usually `~/.config/Skyfade`) or `%LOCALAPPDATA%\Skyfade`. Session history is not saved there.

## Data and limits

Capture covers the visible desktop, including unrelated windows; on Windows it is limited to the primary monitor. Skyfade masks its floating panel and fits the frame onto a 1000 × 1000 canvas. The selected model receives one image and the task in overview mode. Guided sessions provide a fresh frame, task and previous action summary for each step. An API provider may charge for requests and retain data. Stopping cannot retract a sent request or undo completed actions.

Avoid sensitive accounts and irreversible actions. The model has no direct shell or file API. The optional [voice pack](VOICE.md) lets you dictate an editable goal.

**Other modes** · `--classic` opens the [older editor and chat](GUIDE.ru.md). `--demo` runs the built-in training note without desktop input. The older technical guides apply to those modes.

[Project origins](../PROVENANCE.md) · [Third-party notices](../THIRD-PARTY-NOTICES.txt) · [Inter license](../Inter-OFL.txt)
