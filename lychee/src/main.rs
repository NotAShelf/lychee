use lychee_cli::{Args, Parse};
use misstep::ResultExt;
use std::cell::RefCell;

fn main() -> misstep::Result<()> {
    misstep::install_panic_hook();
    let args = Args::parse();
    if args.width == 0 || args.height == 0 {
        return Err(misstep::Report::msg(
            "window width and height must be positive",
        ));
    }
    let size = iced::Size::new(args.width as f32, args.height as f32);
    let args = RefCell::new(Some(args));

    iced::application(
        move || lychee_core::App::with_args(args.borrow_mut().take().expect("viewer boots once")),
        lychee_core::App::update,
        lychee_core::App::view,
    )
    .window_size(size)
    .subscription(lychee_core::App::subscription)
    .run()
    .context("failed to start Lychee")?;

    Ok(())
}
