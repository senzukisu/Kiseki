<p align="center"><img src="docs/logo.png" width="88" alt=""></p>

<h1 align="center">Kiseki</h1>

<p align="center">
  Snap Tap on any keyboard. A tiny Windows app written in Rust, tuned for VALORANT.<br>
  <b>English</b> · <a href="README.ru.md">Русский</a>
</p>

<p align="center"><img src="docs/screenshot.jpg" width="640" alt="Kiseki window"></p>

## The short version

You're holding **A** and hit **D** to change direction without letting go.
Windows hands both keys to the game, the game reads "left + right" and your
agent freezes for a moment. In VALORANT that's lost time on every
counter-strafe.

Kiseki watches the pair and stops the two keys from fighting:

```
what you do      A▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▔▁▁▁
                 ▁▁▁▁▁▁▁▁▁D▔▔▔▔▔▔▔▔▔▔▔▔▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁

what the game    A▔▔▔▔▔▔▔▔▁▁▁▁▁▁▁▁▁▁▁▁▁▁A▔▔▔▔▔▔▔▔▔▔▔▁▁▁
gets             ▁▁▁▁▁▁▁▁▁D▔▔▔▔▔▔▔▔▔▔▔▔▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁▁
```

The newer key takes over right away. When you let it go and the older one is
still held down, the older one comes back. Pricey keyboards have this in
firmware. Kiseki does it in software.

## Install

1. Download `kiseki.exe` from [Releases](https://github.com/senzukisu/Kiseki/releases/latest).
   There's no installer, it's a single file.
2. Run it. A VALORANT profile with A ⇄ D is already set up.
3. Launch the game. The dot in the status line turns green once Kiseki spots
   the VALORANT window.

If Windows shows a blue SmartScreen box, click "More info" → "Run anyway".
That happens with any unsigned program.

## What you get

- **Profiles.** Kiseki only kicks in while a profile's game has focus. Your
  browser and Discord get your keyboard untouched. Pick the game from
  running apps or point at its exe.
- **Key pairs.** A ⇄ D, W ⇄ S, arrows or your own. To change a key, click it
  and press the new one.
- **Live check.** While you're in game the keycaps in the window light up:
  dim for what you hold, bright for what the game receives.
- **Two input methods.**
  *Release* uses a keyboard hook and is the right choice for most people.
  *Hybrid* only listens through Raw Input. Use it when AHK or macro software
  starts clashing with the hook.
- **Neutral mode**, the alternative to "last pressed wins": two held keys
  cancel each other.
- **F8** toggles Kiseki from anywhere. You can rebind it.
- **Tray.** The close button hides Kiseki to the tray instead of quitting.
  Sitting there it uses about 15 MB of RAM.
- **Updates.** On start Kiseki checks GitHub, shows how big the new version
  is and downloads it with a progress bar. The SHA-256 is verified before the
  exe gets replaced.
- **English and Russian** UI, one click to switch.

## FAQ

**Can I get banned for this?**
Honestly, I don't know, and nobody can promise you anything here. Kiseki
doesn't read or touch game memory, it sends the same key presses a keyboard
would. But anti-cheat rules on SOCD keep changing, so check Riot's current
stance before you queue ranked. It's your call and your account.

**Does it need admin rights?**
Only if the game itself runs as administrator. In that case Windows hides
its key presses from regular programs. Kiseki has a "Restart as admin"
button for that.

**Where are my settings?**
`%APPDATA%\Kiseki\config.json`. If the file gets corrupted, Kiseki renames it
to `.broken` and starts fresh. Your profiles never get thrown away without a
trace.

**How do I uninstall it?**
Turn off "Start with Windows", quit from the tray, then delete the exe and
the `%APPDATA%\Kiseki` folder.

## Hacking on it

```powershell
cargo test              # the SOCD logic is covered by tests
cargo run               # debug build, keeps a console window
cargo build --release   # target\release\kiseki.exe
```

Where things are:

| File | What's in it |
|---|---|
| `src/socd.rs` | State machine for one key pair. No WinAPI, just logic and tests |
| `src/engine.rs` | Thread with the hook, Raw Input and foreground tracking |
| `src/app.rs` | The egui interface |
| `src/update.rs` | Checking, downloading and installing updates |
| `src/i18n.rs` | Every UI string in both languages |

Releases are cut from tags: bump `version` in `Cargo.toml`, then
`git tag v0.2.0 && git push --tags`. GitHub Actions builds the exe, hashes it
and publishes the release. Running copies of Kiseki pick it up on their own.

Each release has a name. Put it on the first line of
`docs/release-notes/v0.2.0.md` as `# Name` and the release will be called
"Kiseki v0.2.0 — Name".

## License

[Apache 2.0](LICENSE). Use it, copy it, fork it, change it, ship your own
build — that's all fine, commercial use included. The one thing I ask for
(and the license requires) is credit: keep the [NOTICE](NOTICE) file and
mention **Senzuki** with a link to this repo in your README or About screen.
