<p align="center"><b>English</b> · <a href="README.ru.md">Русский</a></p>

<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skyfade-dark.svg">
    <img src="docs/skyfade-light.svg" alt="Skyfade" width="300">
  </picture>
</h1>

<p align="center">
  <a href="https://github.com/fearfade2/skyfade/tree/desktop-agent"><img src="https://img.shields.io/badge/preview-v0.2.0-d9103b" alt="Preview 0.2.0"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.89%2B-303039?logo=rust" alt="Rust 1.89+"></a>
  <img src="https://img.shields.io/badge/Windows-x64-2376c7" alt="Windows x64">
  <img src="https://img.shields.io/badge/Linux-X11-5f52ae?logo=linux&amp;logoColor=white" alt="Linux X11">
</p>

<p align="center"><b>Describe the task. See the next move. Stay in control.</b></p>

<p align="center"><img src="docs/agent.png" width="900" alt="Skyfade desktop agent with the task composer, model selector and session history"></p>

Skyfade is a visual desktop agent for Linux X11 and Windows. Give it a goal, switch to an app, then review each proposed action in a floating panel. Skyfade takes another screenshot after each step so the model can check what changed. The interface is in Russian.

**This branch is the 0.2.0 preview.** The [published 0.1.5 packages](https://github.com/fearfade2/skyfade/releases/tag/v0.1.5) use the earlier editor-only interface.

## Build and run

Install Rust 1.89+ with Cargo. For Linux, use a local X11 desktop with XTest and install `xdotool` for text and shortcuts. Wayland input is unavailable. The Windows adapter targets the primary monitor and still needs native testing.

```sh
git clone --branch desktop-agent https://github.com/fearfade2/skyfade.git
cd skyfade
cargo test --locked
cargo run --release --locked --bin okno-assistant
```

## Give it a task

1. Open **Модель и доступ** (Model and access). Select a vision-capable llama.cpp server on `127.0.0.1:8080`, or **Через API** for an HTTPS Chat Completions provider. The BluesMinds preset uses `https://api.bluesminds.com/v1`. Supply your own session key. Choose **Готово**.
2. Open a blank test document. Hide private windows and notifications. Try “Find the word sketch in the editor”. Approve screen capture for this task and press the arrow or **Ctrl+Enter**.
3. Switch to the target window with **Alt+Tab** within four seconds. Read the proposed action and check the marked position. **F8** approves one step. **F9** or **Стоп** stops the session. On Windows the focused app can also receive these keys.
4. Review the result in **Недавние**. Each run stops after 16 steps or five minutes. Any model can misidentify a target. Stop if the proposed action looks wrong.

<p align="center"><img src="docs/step.png" width="494" alt="Reviewing one proposed click in the isolated test desktop"></p>

| Action | Approval |
| --- | --- |
| Click, double-click, right-click, drag | F8 for each action |
| One line of text, selected navigation or editing keys | F8 for each action |
| Point and scroll | F8 by default, optional automatic navigation |
| Read the next frame and wait | Within the approved task |

## Data and limits

A task captures the visible desktop, including unrelated windows. Skyfade masks its control panel and fits the screen onto a 1000 × 1000 canvas. The selected model receives that image, your goal and a summary of earlier actions at every step. A hosted API can incur charges and retain requests. Stop cannot retract a sent request or undo completed actions.

The agent keeps task history and its API key in memory. Never include passwords in a task. Avoid sensitive accounts or irreversible actions during a session. The model has no shell command or direct file API. The optional [voice pack](docs/VOICE.md) lets you dictate an editable goal.

**Other modes** · `--classic` opens the [older editor and chat](docs/GUIDE.ru.md). `--demo` runs the built-in training note without desktop input. The older technical guides apply to those modes.

[Project origins](PROVENANCE.md) · [Third-party notices](THIRD-PARTY-NOTICES.txt) · [Inter license](Inter-OFL.txt)
