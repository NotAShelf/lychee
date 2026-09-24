use std::collections::HashSet;
use std::fs::File;
use std::io::BufReader;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

use image::{AnimationDecoder, ImageResult, RgbaImage};

pub struct ImageFrame {
    pub image: RgbaImage,
    pub delay: Duration,
}

/// Decode a static image or all composited frames of an animated GIF.
/// A still image has one frame with zero delay.
pub fn load_frames(path: &Path) -> ImageResult<Vec<ImageFrame>> {
    if image::ImageFormat::from_path(path)? == image::ImageFormat::Gif {
        let decoder = image::codecs::gif::GifDecoder::new(BufReader::new(File::open(path)?))?;
        decoder
            .into_frames()
            .map(|frame| {
                let frame = frame?;
                let (numerator, denominator) = frame.delay().numer_denom_ms();
                Ok(ImageFrame {
                    delay: Duration::from_nanos(
                        (u64::from(numerator) * 1_000_000) / u64::from(denominator),
                    ),
                    image: frame.into_buffer(),
                })
            })
            .collect()
    } else {
        Ok(vec![ImageFrame {
            image: image::open(path)?.into_rgba8(),
            delay: Duration::ZERO,
        }])
    }
}

pub fn is_image_file(path: &Path) -> bool {
    image::ImageFormat::from_path(path).is_ok()
}

pub fn is_hidden_file(path: &Path) -> bool {
    path.components().any(|component| {
        matches!(component, Component::Normal(name) if name.as_encoded_bytes().starts_with(b"."))
    })
}

/// Expand image files and directories in argument order. Directory contents are
/// visited in sorted order; recursive traversal does not follow directory symlinks.
/// Missing or unreadable paths are reported to stderr and omitted.
pub fn collect_paths(paths: Vec<String>, recursive: bool) -> Vec<String> {
    let mut images = Vec::new();
    let mut seen_images = HashSet::new();
    let mut seen_dirs = HashSet::new();
    let mut pending: Vec<(PathBuf, Option<std::fs::FileType>)> = Vec::new();
    let mut children = Vec::new();

    for input in paths {
        // Entry file types avoid a second metadata lookup for regular children.
        // Explicit paths have no entry type and may be directory symlinks.
        pending.push((PathBuf::from(input), None));
        while let Some((path, entry_type)) = pending.pop() {
            if entry_type.is_none() && is_hidden_file(&path) {
                continue;
            }

            let discovered = entry_type.is_some();
            let symlink = entry_type.as_ref().is_some_and(|kind| kind.is_symlink());
            let file_type = match entry_type {
                Some(kind) if !kind.is_symlink() => kind,
                _ => match path.metadata() {
                    Ok(metadata) => metadata.file_type(),
                    Err(error) => {
                        eprintln!("lychee: cannot access {}: {error}", path.display());
                        continue;
                    }
                },
            };

            if file_type.is_dir() {
                // Explicit directory symlinks are allowed; discovered ones
                // must not be followed, even when recursion is requested.
                if discovered && (symlink || !recursive) {
                    continue;
                }
                let canonical = match path.canonicalize() {
                    Ok(canonical) => canonical,
                    Err(error) => {
                        eprintln!("lychee: cannot access {}: {error}", path.display());
                        continue;
                    }
                };
                if !seen_dirs.insert(canonical) {
                    continue;
                }

                let entries = match std::fs::read_dir(&path) {
                    Ok(entries) => entries,
                    Err(error) => {
                        eprintln!("lychee: cannot read {}: {error}", path.display());
                        continue;
                    }
                };
                for entry in entries {
                    match entry {
                        Ok(entry) => {
                            let child = entry.path();
                            if child
                                .file_name()
                                .is_some_and(|name| name.as_encoded_bytes().starts_with(b"."))
                            {
                                continue;
                            }
                            match entry.file_type() {
                                Ok(kind) => children.push((child, Some(kind))),
                                Err(error) => {
                                    eprintln!("lychee: cannot access {}: {error}", child.display())
                                }
                            }
                        }
                        Err(error) => eprintln!("lychee: cannot read {}: {error}", path.display()),
                    }
                }
                children.sort_unstable_by(|left, right| left.0.cmp(&right.0));
                pending.extend(children.drain(..).rev());
            } else if file_type.is_file() && is_image_file(&path) {
                let canonical = match path.canonicalize() {
                    Ok(canonical) => canonical,
                    Err(error) => {
                        eprintln!("lychee: cannot access {}: {error}", path.display());
                        continue;
                    }
                };
                if !seen_images.contains(&canonical) {
                    match path.into_os_string().into_string() {
                        Ok(path) => {
                            seen_images.insert(canonical);
                            images.push(path);
                        }
                        Err(path) => eprintln!(
                            "lychee: cannot represent image path as UTF-8: {}",
                            Path::new(&path).display()
                        ),
                    }
                }
            }
        }
    }
    images
}

#[cfg(test)]
mod tests {
    use super::{collect_paths, is_image_file, load_frames};
    use image::{Delay, Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
    use std::io::ErrorKind;
    use std::path::{Path, PathBuf};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Duration;

    static NEXT_DIR: AtomicU64 = AtomicU64::new(0);

    struct Fixture(PathBuf);

    impl Fixture {
        fn new() -> Self {
            loop {
                let path = std::env::temp_dir().join(format!(
                    "lychee-img-{}-{}",
                    std::process::id(),
                    NEXT_DIR.fetch_add(1, Ordering::Relaxed)
                ));
                match std::fs::create_dir(&path) {
                    Ok(()) => return Self(path),
                    Err(error) if error.kind() == ErrorKind::AlreadyExists => continue,
                    Err(error) => {
                        panic!("cannot create test directory {}: {error}", path.display())
                    }
                }
            }
        }

        fn file(&self, relative: &str) -> String {
            let path = self.0.join(relative);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, b"image").unwrap();
            path.into_os_string().into_string().unwrap()
        }

        fn path(&self) -> String {
            self.0.to_str().unwrap().to_owned()
        }
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            std::fs::remove_dir_all(&self.0).unwrap();
        }
    }

    #[test]
    fn expands_mixed_inputs_and_nested_directories_without_hidden_files() {
        let fixture = Fixture::new();
        let root_b = fixture.file("b.JPG");
        let root_a = fixture.file("a.png");
        let nested = fixture.file("folder/inner.gif");
        fixture.file("folder/.private/secret.png");
        fixture.file(".hidden/secret.png");
        fixture.file(".hidden.png");
        fixture.file("not-image.txt");
        fixture.file("icon.svg");

        let inputs = vec![
            root_b.clone(),
            fixture.path(),
            root_b.clone(),
            fixture.0.join("missing.png").to_str().unwrap().to_owned(),
        ];
        assert_eq!(
            collect_paths(inputs.clone(), false),
            vec![root_b.clone(), root_a.clone()]
        );
        assert_eq!(collect_paths(inputs, true), vec![root_b, root_a, nested]);
    }

    #[test]
    fn skips_unsupported_and_missing_explicit_paths() {
        let fixture = Fixture::new();
        let svg = fixture.file("vector.svg");
        let png = fixture.file("visible.png");
        let hidden = fixture.file(".secret.png");
        let hidden_child = fixture.file(".private/visible.png");
        assert!(!is_image_file(Path::new(&svg)));
        assert_eq!(
            collect_paths(
                vec![
                    svg,
                    hidden,
                    hidden_child,
                    fixture.0.join("missing.png").to_str().unwrap().to_owned(),
                    png.clone(),
                ],
                true,
            ),
            vec![png]
        );
    }

    #[test]
    fn loads_static_image_and_composited_gif_frames_with_delays() {
        let fixture = Fixture::new();
        let png = fixture.0.join("still.png");
        RgbaImage::from_pixel(1, 1, Rgba([1, 2, 3, 255]))
            .save(&png)
            .unwrap();
        let still = load_frames(&png).unwrap();
        assert_eq!(still.len(), 1);
        assert_eq!(still[0].delay, Duration::ZERO);
        assert_eq!(still[0].image.get_pixel(0, 0).0, [1, 2, 3, 255]);

        let gif = fixture.0.join("animated.gif");
        let mut encoder = GifEncoder::new(std::fs::File::create(&gif).unwrap());
        encoder
            .encode_frames([
                Frame::from_parts(
                    RgbaImage::from_pixel(1, 1, Rgba([255, 0, 0, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(20, 1),
                ),
                Frame::from_parts(
                    RgbaImage::from_pixel(1, 1, Rgba([0, 0, 255, 255])),
                    0,
                    0,
                    Delay::from_numer_denom_ms(70, 1),
                ),
            ])
            .unwrap();
        drop(encoder);

        let frames = load_frames(&gif).unwrap();
        assert_eq!(frames.len(), 2);
        assert_eq!(frames[0].delay, Duration::from_millis(20));
        assert_eq!(frames[1].delay, Duration::from_millis(70));
        assert_eq!(frames[0].image.get_pixel(0, 0).0, [255, 0, 0, 255]);
        assert_eq!(frames[1].image.get_pixel(0, 0).0, [0, 0, 255, 255]);
    }

    #[cfg(unix)]
    #[test]
    fn does_not_follow_nested_directory_symlinks_or_repeat_images() {
        let fixture = Fixture::new();
        let image = fixture.file("nested/image.png");
        std::os::unix::fs::symlink(&fixture.0, fixture.0.join("nested/back")).unwrap();
        std::os::unix::fs::symlink(&image, fixture.0.join("nested/zz-alias.png")).unwrap();
        assert_eq!(
            collect_paths(vec![fixture.path(), image.clone()], true),
            vec![image]
        );
    }

    #[cfg(unix)]
    #[test]
    fn explicit_directory_symlink_preserves_argument_priority_and_skips_discovered_aliases() {
        let fixture = Fixture::new();
        fixture.file("real/b.png");
        fixture.file("real/a.gif");
        let alias = fixture.0.join("alias");
        std::os::unix::fs::symlink(fixture.0.join("real"), &alias).unwrap();

        let alias_string = alias.to_str().unwrap().to_owned();
        assert_eq!(
            collect_paths(vec![alias_string, fixture.path()], true),
            vec![
                alias.join("a.gif").to_str().unwrap().to_owned(),
                alias.join("b.png").to_str().unwrap().to_owned(),
            ]
        );
        assert_eq!(
            collect_paths(vec![fixture.path()], true),
            vec![
                fixture.0.join("real/a.gif").to_str().unwrap().to_owned(),
                fixture.0.join("real/b.png").to_str().unwrap().to_owned(),
            ]
        );
    }
}
