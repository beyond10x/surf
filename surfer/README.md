# Surfer

Surfer is a native Linux desktop client for the Surf browser. Its Rust window draws the address bar, tabs and page content with SDL2, OpenGL and egui. Surf fetches the URL, parses the document, follows links, submits forms and maintains session history.

## Open the browser

Install the SDL2 development libraries, Rust and Task. Surfer uses the three matching Surf executables `surf-agent`, `surfd` and `surf-session`. Run these commands from the Surf repository root.

```sh
cd surfer
task engine
task run
```

`task engine` builds the session executables into the user's cache and installs them under `$XDG_DATA_HOME/surfer/engine/bin` (default `~/.local/share/surfer/engine/bin`). Set `SURF_SOURCE` to use a different checkout. With an existing Surf installation, you can open a URL directly:

```sh
cargo run --locked -- --engine /path/to/surf-agent https://example.org/
```

Press **Ctrl+L**, enter an address and press **Enter**. Click a link in the reading view or use the toolbar arrows to traverse history. **Ctrl+T** opens a tab, **Ctrl+Tab** switches tabs and **Ctrl+W** closes the current tab. Each tab has its own Surf session. The default start page is a small HTTP document served on loopback while Surfer is open. Its **Browser guide** link and **Search** form work offline.

Press **Ctrl+F** to find a word or phrase on the current page. **Enter** moves to the next match, **Shift+Enter** moves back, and **Esc** closes Find. Use **Ctrl++** or **Ctrl+−** to change the page zoom for the current tab. **Ctrl+0** restores 100%.

## Rendering

The page area lays out Surf's Markdown output and connects interactive controls to the handles from that same Surf session. It is a reading view. Site CSS, page images and JavaScript layouts are outside this renderer.

Run `task check` for formatting, Clippy and the tests.
