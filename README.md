<p align="center"><b>English</b> · <a href="README.ru.md">Русский</a></p>

<h1 align="center">
  <picture>
    <source media="(prefers-color-scheme: dark)" srcset="docs/skyfade-dark.svg">
    <img src="docs/skyfade-light.svg" alt="Skyfade" width="300">
  </picture>
</h1>

<p align="center">
  <a href="https://github.com/fearfade2/skyfade/releases/tag/v0.1.5"><img src="https://img.shields.io/badge/release-v0.1.5-d9103b" alt="v0.1.5"></a>
  <a href="Cargo.toml"><img src="https://img.shields.io/badge/Rust-1.89%2B-303039?logo=rust" alt="Rust 1.89+"></a>
  <img src="https://img.shields.io/badge/Windows-x64-2376c7" alt="Windows x64">
  <img src="https://img.shields.io/badge/Linux-X11-5f52ae?logo=linux&amp;logoColor=white" alt="Linux X11">
</p>

<p align="center"><b>Type a command. Review the action. Confirm with one click.</b></p>

<p align="center">
  <img src="docs/practice.svg" width="680" alt="Practice mode illustration. Confirm a click to turn the moon into a sun.">
</p>

**Skyfade** helps you type and click in a single editor window. You can dictate a command, check the exact text and target, then decide whether to proceed. Practice mode and text commands work offline without an AI model or API key.

<p align="center">
  <a href="https://github.com/fearfade2/skyfade/releases/download/v0.1.5/skyfade-0.1.5-windows-x86_64.zip"><img src="docs/windows.svg" width="202" alt="Download for Windows x64"></a>
  &nbsp;
  <a href="https://github.com/fearfade2/skyfade/releases/download/v0.1.5/skyfade-0.1.5-linux-x86_64.tar.gz"><img src="docs/linux.svg" width="202" alt="Download for Linux x86-64"></a>
</p>
<p align="center"><a href="https://github.com/fearfade2/skyfade/releases/download/v0.1.5/skyfade-0.1.5-source.tar.gz">Source archive</a> · <a href="https://github.com/fearfade2/skyfade/releases/download/v0.1.5/skyfade-0.1.5-SHA256.txt">SHA-256</a> · <a href="https://github.com/fearfade2/skyfade/releases/tag/v0.1.5">Release notes</a></p>


## Try it in a minute

The interface is in Russian. You can type commands in English or Russian. Start with the built-in note, which works without access to other windows.

1. Extract the entire archive. Run `./skyfade --demo` on Linux or `.\skyfade.exe --demo` in Windows PowerShell.
2. Type `type Hello` and press **Enter**. Check the proposed text before anything changes.
3. Choose **Подтвердить** (Confirm). The word **Hello** appears in the note. To try a click, select the button under the moon, press the arrow and confirm.

<p align="center">
  <img src="docs/demo.png" width="760" alt="Skyfade running on Linux. A command field on the left faces the practice note and light switch on the right.">
  <br><sub>Skyfade 0.1.5 · Practice mode on Linux</sub>
</p>

## Use it on your desktop

Start Skyfade without `--demo`. Open the included **Okno Fixture** test editor and choose **Окно редактора → Выбрать окно**. Select the window, then click **Сделать снимок** to capture it.

After you confirm a click or text entry, you have **four seconds** to return focus to the editor. Skyfade cancels if the target changes or loses focus. Press **Esc** while Skyfade is focused to cancel a pending action.

| Try this | Where | What happens after confirmation |
| --- | --- | --- |
| `type See you at 6` | Editor | Inserts the text without pressing Enter |
| `click here` | Editor | Clicks the point you marked on the snapshot |
| `open calculator` | Quick session | Opens a supported system calculator |
| `open files` | Quick session | Opens the system file manager on supported desktops |

**Voice.** The optional [Russian voice pack](docs/VOICE.md) produces an editable transcript. Review it before sending a command.

**Browser.** Review a DuckDuckGo query, open a result and find text on the page. Skyfade uses a temporary browser profile. Your usual tabs and accounts stay separate.

**Chat.** Connect a [local llama.cpp server](docs/LOCAL-MODEL.md) or choose a [text provider](docs/PROVIDERS.md). Model replies appear in chat and cannot operate the desktop.

## Platform support

| Platform | Requirements and limits |
| --- | --- |
| Linux x86-64 | glibc 2.35+. Editor control needs X11, XComposite and AT-SPI. Try Xed or KWrite. Browser mode uses system Chromium. Wayland editor control is unavailable. |
| Windows x64 · preview | Windows 10 22H2 or Windows 11. Extract both executables together. The unsigned build was cross-compiled. Desktop and browser control still need testing on native Windows. |

Run as a regular user. When a tray icon is available, closing the window can leave Skyfade in the tray. Use **Ctrl+Q** to quit.

## What leaves your computer?

| Feature | Data flow |
| --- | --- |
| Practice and editor commands | Commands run locally. A preview is limited to the selected editor. |
| Local model | The question goes to your local server. An image request includes one reviewed frame. Text history is optional. |
| External chat | The selected provider receives your current message and authentication. Screenshots, audio and earlier messages stay out of the request. |
| Browser | The search engine receives the query you approve. A site receives a request when you confirm a link. |

Skyfade stores saved API keys in Secret Service on Linux or Credential Manager on Windows. The app keeps chat history in memory for the current session.

## Build from source

Use Rust 1.89 or newer and Cargo. The lockfile pins dependency versions.

```sh
git clone https://github.com/fearfade2/skyfade.git
cd skyfade
cargo test --locked
cargo run --locked -- --demo
cargo build --release --locked
```

The desktop binary is `target/release/okno-assistant` (`.exe` on Windows). The release packages name it `skyfade`. For isolated Linux integration tests, see [tests/linux-x11.sh](tests/linux-x11.sh).

## More information

The detailed guides are in Russian. Start with the [user guide](docs/GUIDE.ru.md), [Linux checks](docs/TESTING.md) or [Windows walkthrough](docs/WINDOWS.md).

[Report a bug](https://github.com/fearfade2/skyfade/issues/new) · [Project origins](PROVENANCE.md) · [Third-party notices](THIRD-PARTY-NOTICES.txt) · [Inter license](Inter-OFL.txt)
