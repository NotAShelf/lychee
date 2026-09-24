pub use pound::Parse;

#[derive(Parse, Debug)]
#[pound(name = "lychee", version = "1.0.0", required_group = "paths")]
pub struct Args {
    /// Paths to images or directories.
    #[pound(group = "paths")]
    pub paths: Vec<String>,

    /// Open in fullscreen mode.
    #[pound(short, long)]
    pub fullscreen: bool,

    /// Slideshow interval in seconds.
    #[pound(long, default = "5")]
    pub slideshow: u64,

    /// Include images from subdirectories.
    #[pound(short, long)]
    pub recursive: bool,

    /// Stop at the end of the image list rather than wrapping.
    #[pound(long)]
    pub no_loop: bool,

    /// Initial window width in pixels.
    #[pound(long, default = "800", min = "1")]
    pub width: u32,

    /// Initial window height in pixels.
    #[pound(long, default = "600", min = "1")]
    pub height: u32,

    /// Background color (for example, #000000).
    #[pound(long, default = "#000000")]
    pub background: String,

    /// Unix socket path for remote control.
    #[pound(long)]
    pub socket: Option<String>,
}

#[cfg(test)]
mod tests {
    use super::Args;
    use pound::Parse;

    #[test]
    fn requires_at_least_one_path() {
        assert!(Args::try_parse_from([]).is_err());
    }

    #[test]
    fn parses_viewer_options() {
        let custom = Args::try_parse_from([
            "--recursive",
            "--no-loop",
            "--width",
            "1024",
            "--height",
            "768",
            "--background",
            "#123456",
            "--socket",
            "/tmp/lychee.sock",
            "--fullscreen",
            "--slideshow",
            "7",
            "a.png",
            "b.png",
        ])
        .unwrap();
        assert_eq!(custom.paths, ["a.png", "b.png"]);
        assert!(custom.fullscreen);
        assert_eq!(custom.slideshow, 7);
        assert!(custom.recursive && custom.no_loop);
        assert_eq!((custom.width, custom.height), (1024, 768));
        assert_eq!(custom.background, "#123456");
        assert_eq!(custom.socket.as_deref(), Some("/tmp/lychee.sock"));
    }

    #[test]
    fn rejects_invalid_dimensions_and_missing_option_values() {
        for args in [
            vec!["--width", "0", "photo.png"],
            vec!["--height", "oops", "photo.png"],
            vec!["--socket", "photo.png", "--width"],
        ] {
            assert!(Args::try_parse_from(args).is_err());
        }
    }
}
