use misstep::ResultExt;

fn main() -> misstep::Result<()> {
    misstep::install_panic_hook();
    iced::application(
        lychee_core::App::new,
        lychee_core::App::update,
        lychee_core::App::view,
    )
    .subscription(lychee_core::App::subscription)
    .run()
    .context("failed to start Lychee")?;

    Ok(())
}
