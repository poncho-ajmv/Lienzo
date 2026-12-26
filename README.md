<p align="center">
  <img src="assets/icons/lienzo.png" width="96" alt="Lienzo logo">
</p>

<h1 align="center">Lienzo</h1>

<p align="center">
  <strong>A classic Paint alternative</strong> for Windows, macOS, and Linux.<br>
  Familiar tools, real transparency, layers, and 20 themes, including classic Windows styles.
</p>

<p align="center">
  <a href="https://github.com/poncho-ajmv/Lienzo/releases/latest">Download the latest release</a> ·
  <a href="https://poncho-ajmv.github.io/Lienzo/">Project website</a> ·
  <a href="README_ES.md">Leer en español</a>
</p>

<p align="center">
  <img src="assets/screenshots/lienzo-principal.png" width="1000" alt="Lienzo drawing canvas with the Windows 10 theme">
</p>

<p align="center"><strong>Free and open source · MIT license · Native desktop builds</strong></p>

> **Release 0.2.2:** downloads are available for Windows, macOS, and Linux.
> Windows and macOS have been tested; Linux packages build, but still need
> validation on a real desktop distribution. Installers are unsigned and may
> show a first-run security prompt. See [platform requirements](#requirements)
> and [downloads](#downloads-and-installation).

---

Lienzo began as a personal alternative to relying on a single operating
system's image editor. It keeps Paint's approachable feel and adds themes inspired
by Windows XP, 7, 10, and 11, GNOME, KDE, macOS, and original styles.

```sh
cargo test    # the engine, without a window
cargo run     # the application
```

---

## Requirements

| What | Version | Why |
|---|---|---|
| Rust | **1.95 or newer** | Required by egui 0.36 through its `rust-version` |
| macOS | 11 or newer, Apple Silicon | Built and tested on ARM64 |
| Windows | 10 or 11, x86_64 | Built and tested on Windows x86_64 |
| Linux | x86_64, glibc 2.35+, X11 or Wayland | Built; validation on a real distribution is still pending |

There is no database, server, or environment variable. There is nothing to
configure.

## Downloads and installation

Visit the [official Lienzo website](https://poncho-ajmv.github.io/Lienzo/) for the project
showcase, theme gallery, and download shortcuts. The binaries themselves are
published on [GitHub Releases](https://github.com/poncho-ajmv/lienzo/releases).
The website is available in English and Spanish.

| System | Portable | System installation |
|---|---|---|
| macOS Apple Silicon | ZIP containing `Lienzo.app` | DMG: drag Lienzo into Applications |
| Windows x86_64 | ZIP containing `Lienzo.exe` | `Setup.exe`, with shortcuts and an uninstaller |
| Linux x86_64 | AppImage | DEB package for Debian and Ubuntu |

The binaries do not yet have a commercial signature. macOS Gatekeeper and
Windows SmartScreen may display a warning the first time they are opened.

A push to `main` that changes the version in `Cargo.toml` starts
`.github/workflows/release.yml`. It validates the code first; if that version
does not already have a tag, it builds all three systems, creates the six
packages, then publishes the tag and release with `SHA256SUMS.txt`. No manual
tag is required.

## Building from source

```sh
git clone https://github.com/poncho-ajmv/lienzo.git
cd lienzo
cargo run --release
```

The first build downloads and compiles all of egui. It takes a few minutes and
uses about 2 GB in `target/`. Later builds take only seconds.

## Usage

The application opens with a 1152 × 648 canvas and the pencil selected. Tools
are available in the top ribbon—or in a side rail or floating console,
depending on the theme—and stroke width is also available in the bottom bar.

| Shortcut | Action |
|---|---|
| `Cmd/Ctrl + N` · `O` · `S` | New · Open · Save |
| `Cmd/Ctrl + Shift + S` | Save as |
| `Cmd/Ctrl + Z` · `Y` | Undo · Redo |
| `Cmd/Ctrl + X` · `C` · `V` | Cut · Copy · Paste |
| `Cmd/Ctrl + A` | Select all |
| `Cmd/Ctrl + W` | Resize and skew |
| `Cmd/Ctrl + E` | Canvas properties |
| `Cmd/Ctrl + Shift + I` | Invert colors |
| `Cmd/Ctrl + +` · `−` · `0` | Zoom in · Zoom out · Actual size |
| `Cmd/Ctrl + wheel` | Zoom in or out over the canvas |
| `Delete` / `Backspace` | Delete the selection |
| `Esc` | Close whatever is open |

The theme, language, and colors are selected under **File → Settings** and are
saved automatically for the next session.

### Selection and mirroring

To rotate the selection, drag the round handle above it, or inside it when
there is no room above. Hold `Shift` to rotate in 15° steps.

After selecting or pasting an image, drag any resize handle through the
opposite edge to mirror the selection on that axis. Crossing the edge again
restores its original orientation. **Image → Flip horizontal/vertical** applies
to the active selection; without a selection, it transforms the whole canvas.

### Layers and transparency

Open the layers panel from the **Layers** button in the status bar or from
**View → Layers**. You can add, duplicate, reorder, merge, hide, rename, and
fade layers. Tools always paint on the selected layer.

- Transparent images keep their transparency. On the background, erasing leaves
  Color 2; on every other layer it leaves a hole. Hide or delete the background
  to save a transparent PNG.
- PNG, WebP, TIFF, TGA, GIF, and ICO keep transparency. JPEG, BMP, and PPM are
  saved on white.
- Only a `.lienzo` file keeps the layers. Any other format saves what you see.

### Opening files and recovery

Drop an image on the window, use **Open with** on Windows and Linux, or run
`lienzo picture.png`. While a drawing has unsaved changes, Lienzo keeps a
recovery copy every 15 seconds; after a crash or power cut it offers to restore
it. The copy is deleted once you save or choose not to.

### View and zoom

The percentage in the status bar is editable directly between **12.5%** and
**800%**. The `−` and `+` buttons, magnifier, and shortcuts use the increment
shown on the `±25%` button; open it to type a value or adjust it with `− / +`.
Escape or a click outside closes the panel; editing keys such as Backspace and
`Cmd/Ctrl+A` remain inside the field. The increment is retained in preferences.
`Cmd/Ctrl + wheel` also changes zoom over the workspace.

Use **View → Canvas-only** to temporarily hide the ribbon, bars, and thumbnail
and focus on the drawing. `Esc` restores the full interface. This is separate
from fullscreen mode. Hovering any of the three canvas resize handles changes
the cursor to indicate horizontal, vertical, or diagonal resizing.

## Appearance and themes

Lienzo adapts both its colors and the arrangement of its tools. This is the
application using the Windows 10 theme:

[![Lienzo with the Windows 10 theme](assets/screenshots/lienzo-principal.png)](assets/screenshots/lienzo-principal.png)

It includes **20 themes in 10 families**, each with a light and dark variant.
The gallery contains screenshots from the real application and separates both
modes so every interface can be seen clearly. Click an image to enlarge it.

### Light themes

[![The 10 light Lienzo themes](assets/screenshots/temas-claros.png)](assets/screenshots/temas-claros.png)

### Dark themes

[![The 10 dark Lienzo themes](assets/screenshots/temas-oscuros.png)](assets/screenshots/temas-oscuros.png)

## Architecture — C4 model

### Level 1 · Context

```mermaid
C4Context
  title Level 1 - Context - Lienzo

  Person(person, "Person drawing", "Opens, edits, and saves images")
  System(lienzo, "Lienzo", "Desktop image editor. One native executable")

  System_Ext(files, "File system", "PNG JPEG WebP BMP GIF TIFF ICO TGA PPM and .lienzo")
  System_Ext(clipboard, "System clipboard", "Images in both directions")
  System_Ext(gpu, "GPU", "OpenGL through glow")

  Rel(person, lienzo, "Draws with the mouse and keyboard")
  Rel(lienzo, files, "Opens and saves", "image-rs")
  Rel(lienzo, clipboard, "Copies and pastes", "arboard")
  Rel(lienzo, gpu, "Uploads the dirty region", "texture")
```

There is no level 2. In C4, a container is a separately deployed and running
unit, and there is only **one** here: the executable. Built-in themes and
languages are embedded with `include_str!`; only custom themes are read from
`themes/` at startup. They are not containers either. Drawing a level 2 with a
single box inside would say nothing that level 1 does not already say.

### Level 3 · Components

Each box is a real file under `src/`.

```mermaid
C4Component
  title Level 3 - Components - the executable

  Person(person, "Person drawing", "")
  System_Ext(files, "File system", "")

  Container_Boundary(app, "Lienzo") {
    Component(main, "Application", "src/main.rs", "Window keyboard files clipboard and dialogs")
    Component(ui, "Chromes", "src/ui.rs", "Eight screen arrangements and every icon")
    Component(theme, "Themes", "src/theme.rs", "Twenty JSON token themes into egui::Style")
    Component(lang, "Languages", "src/lang.rs", "Ten translation tables")
    Component(text, "Text", "src/text.rs", "Transfers font glyphs onto the canvas")
    Component(doc, "Document", "src/doc.rs", "Tools selection and drags")
    Component(shapes, "Shapes", "src/shapes.rs", "Seventy-three shapes and nine brushes")
    Component(canvas, "Canvas", "src/canvas.rs", "Layers and rectangle-based history")
    Component(project, "Project", "src/project.rs", "The .lienzo file and recovery copies")
  }

  Rel(person, main, "Uses")
  Rel(main, files, "Opens and saves")
  Rel(main, project, "Saves layers and copies")
  Rel(main, ui, "Requests the screen and receives commands")
  Rel(ui, theme, "Reads tokens")
  Rel(ui, lang, "Translates every string")
  Rel(main, doc, "Passes pointer and keyboard input")
  Rel(text, canvas, "Rasterizes onto")
  Rel(doc, shapes, "Draws with")
  Rel(doc, canvas, "Writes pixels")
  Rel(shapes, canvas, "Writes pixels")
```

**The boundary lies between `doc` and `main`.** `canvas`, `shapes`, and `doc`
do not know that egui exists: they depend only on `ecolor` for the color type.
That is why the core test suite runs without a window, GPU, or event loop.
Everything that touches egui lives on the other side.

## Decisions worth explaining

**History stores rectangles, not canvases.** A complete snapshot of a
1152 × 648 canvas weighs 2.9 MB; fifty snapshots weigh 145 MB, before opening
anything larger. Lienzo copies the canvas once into a reusable buffer when a
stroke begins and keeps **only the region touched by the stroke**—about 50 KB
for a normal pencil stroke, 56 times less. The budget is measured in bytes
rather than steps, so small strokes buy thousands of undo levels while
whole-canvas operations degrade gradually.

**The same rectangle drives the GPU.** Only the dirty region is uploaded to the
texture. This is not merely an optimization but a requirement: a complete
upload allocates a new texture on every call.

**The interface does not depend on images.** Each shape draws its gallery icon
with the same list of points used to draw on the canvas, while tool icons are
vector strokes that use the theme's color. Only the native application icon
uses the official image and is exported as ICNS, ICO, or PNG depending on the
system.

**Themes are data; arrangements are code.** A theme selects one of eight
*chromes*, and a chrome is a Rust function. egui does not support data-driven
layouts ([issue #4378](https://github.com/emilk/egui/issues/4378)), so you can
write a Windows 2000 theme by reusing the XP chrome, but you cannot invent a
new arrangement from a file.

## Project structure

```
src/            the modules shown in the diagram above
assets/         official logo and public screenshots
themes/         twenty themes in ten families, one light and one dark each
lang/           ten language tables. es.json is intentionally empty
docs/           the website, published by GitHub Pages
mockups/        HTML sketches used to validate each redesign
packaging/      metadata and native installer icons
ESTADO.md       log of what was reviewed, fixed, and remains pending
target/         not included in the repository. Created by Cargo
dist/           local release artifacts; ignored by Git
```

## Themes

A theme is JSON containing about thirty named tokens. Anything omitted is
inherited from the built-in Windows 10 theme, so a working theme can be three
lines long:

```json
{ "name": "My theme", "chrome": "palette", "accent": "#ff0000" }
```

The eight chromes:

| Chrome | Used by |
|---|---|
| `ribbon` | Windows 7, 10, and 11 |
| `palette` | Windows XP |
| `mac` | macOS |
| `gnome` · `kde` | Linux |
| `studio` | Lienzo |
| `neon` | 2077 |
| `holo` | SW |

Each theme declares its opposite-mode counterpart in the `pair` field. When
switching between light and dark mode, Lienzo moves to the matching variant in
the same family instead of the adjacent theme. A test verifies that the pair
works in both directions.

To add a built-in theme, place its JSON file in `themes/`, add its line to
`BUILTIN` in `src/theme.rs`, and rebuild. You can also leave an additional JSON
file under `themes/`; it is loaded at startup without rebuilding as long as its
name does not duplicate an embedded theme. For the installed app, that folder lives inside the data
directory: `%APPDATA%\Lienzo\data\themes` on Windows,
`~/Library/Application Support/Lienzo/themes` on macOS and
`~/.local/share/lienzo/themes` on Linux.

## Languages

Ten languages are included: Spanish, English, Portuguese, French, German,
Italian, Russian, Polish, Turkish, and Dutch. These are the languages that the
font bundled with egui can draw; Chinese or Hindi would appear as empty boxes.

Translation keys are **the Spanish source strings**, so anything not yet
translated falls back to the original instead of displaying a technical key.
The seventy-three shape names still use that fallback.

## Verifying that it works

```sh
cargo test
```

The tests cover the engine and interaction regressions: undo must be exact,
fill must respect boundaries, no shape may leave its box or cross itself,
stretching a selection and returning it to its previous size must reproduce the
previous image, crossing a selection handle must mirror it and crossing back
must restore it, every theme must parse, no translation may be blank, zoom
stays within its safe range, and canvas resize handles expose the correct
cursor.

## Project status

**Working**

The nine tools, nine brushes, seventy-three shapes, undo and redo, rectangular
and free-form selection with eight resize handles and an outline that follows
the lasso, direct horizontal and vertical mirroring, text with real fonts,
layers and transparency, opening and saving nine
image formats plus `.lienzo` projects, crash recovery, native printing and preview, two-way clipboard,
twenty themes, ten languages, configurable zoom from 12.5% to 800%, Canvas-only
view, and persistence across sessions.

**Pending**

| What | Current state |
|---|---|
| Commercial signing | Installers work, but Apple and Microsoft certificates are not available |
| Linux | Builds for x86_64; testing on a real distribution remains pending |

## Security

Report vulnerabilities privately through
[GitHub Security Advisories](https://github.com/poncho-ajmv/Lienzo/security/advisories/new).
Do not publish an uncorrected vulnerability in an issue. See the complete
[security policy](.github/SECURITY.md) for supported versions and response
times.

## License

MIT — poncho-ajmv.
