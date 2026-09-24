# Lychee

[Iced]: https://iced.rs
[Image]: https://crates.io/crates/image

Lychee is a simple, opinionated image viewer built on top of the[Iced] and the
[Image] crates. It is built _specifically_ to replace `imv` on my system,
particularly in response to its high memory usage, lack of UI polish, and
usability.

Chances are you _don't_ need this. There are enough image viewers as is. However
if you _do_ end up using this, then I'm happy to hear your feedback.

## Usage

Using lychee is easy. Give it something to display. That's it.

```bash
# View a single image. Wow, much png.
$ lychee path/to/image.png

# View all images in directory
$ lychee path/to/directory/

# View specific images
$ lychee image1.png image2.png

# Scan nested folders, disable wraparound, and choose the initial appearance
$ lychee --recursive --no-loop --width 1024 --height 768 --background checks path/to/directory/

# Enable remote control over a local Unix socket
$ lychee --socket /tmp/lychee.sock path/to/image.png
```

Directories are sorted and hidden files are skipped. GIF animations play
automatically; changes to the displayed image are detected and reloaded. Only
the current image and its neighbors stay cached. Use `--fullscreen` for
fullscreen startup and `--slideshow SECONDS` to set the slideshow delay.

Still images keep one display handle per cache entry; the checkered backdrop is
reused while panning and zooming and rebuilt when the viewport size changes.

## Keybindings

### Navigation

| Key               | Action                    |
| ----------------- | ------------------------- |
| `→` or `l` or `n` | Next image                |
| `←` or `h` or `p` | Previous image            |
| `g` / `G`         | First / last image        |
| `L`               | Toggle navigation looping |
| `Shift + arrows`  | Pan image                 |

### Zoom

| Key        | Action                  |
| ---------- | ----------------------- |
| `+` or `=` | Zoom in (4% per step)   |
| `-`        | Zoom out (4% per step)  |
| `0`        | Fit image to window     |
| `1`        | Actual image size (1:1) |

### Transform

| Key       | Action                |
| --------- | --------------------- |
| `r`       | Rotate 90° clockwise  |
| `Shift+R` | Rotate 90° counter-CW |
| `f`       | Flip horizontal       |
| `Shift+F` | Flip vertical         |

### Display

| Key | Action                         |
| --- | ------------------------------ |
| `i` | Toggle image information       |
| `b` | Cycle solid/checkered backdrop |
| `a` | Toggle linear/nearest sampling |

Use `--background checks` or `--background '#RRGGBB'` to choose the starting
backdrop.

### Slideshow

| Key     | Action                         |
| ------- | ------------------------------ |
| `Space` | Toggle slideshow               |
| `t`     | Increase slideshow delay by 1s |
| `T`     | Decrease slideshow delay by 1s |

`P` pauses or resumes GIF playback; `.` advances one animation frame.

### Window

| Key          | Action            |
| ------------ | ----------------- |
| `F11`        | Toggle fullscreen |
| `q` or `Esc` | Quit              |

### Reset

| Key       | Action                                           |
| --------- | ------------------------------------------------ |
| `Shift+0` | Reset all transforms (zoom, pan, rotation, flip) |

### Mouse

- **Scroll**: Zoom around the pointer
- **Left-button drag**: Pan the image

### Commands and configuration

Press `:` to open the command prompt, then enter `goto N` (1-based), `next`,
`prev`, `reload`, `quit`, `overlay`, `fullscreen`, `zoom actual`, `zoom fit`, or
`background checks|#RRGGBB`. Press Enter to execute or Escape to cancel.

Optional keybinding config lives at `$XDG_CONFIG_HOME/lychee/config.toml` (or
`~/.config/lychee/config.toml`); edits are reloaded while the viewer runs:

```toml
[bindings]
"Ctrl+ArrowRight" = "goto 2"
"Shift+ArrowLeft" = "prev"
```

With `--socket PATH` on Unix, send one JSON command per line to that socket.
Supported commands are `next`, `prev`, `goto` (with 1-based `index`), `reload`,
and `close`, for example `{"command":"goto","index":2}`.

## Supported Image Formats

Lychee loads raster formats supported by the enabled [Image crate] decoders,
including PNG, JPEG, WebP, TIFF, AVIF, BMP, QOI, and animated GIF. SVG is not
decoded. Unsupported files are skipped during directory discovery; unreadable
images are reported in the viewer.

## License

<!--markdownlint-disable MD059-->

This project is made available under Mozilla Public License (MPL) version 2.0.
See [LICENSE](LICENSE) for more details on the exact conditions. An online copy
is provided [here](https://www.mozilla.org/en-US/MPL/2.0/).

<!--markdownlint-enable M059-->
