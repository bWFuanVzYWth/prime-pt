mod capture;
use clap::Parser;
use prime_renderer::Result;
use std::path::PathBuf;
#[derive(Clone, Copy, clap::ValueEnum)]
enum Renderer {
    RealtimePt,
    VanillaRt,
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Omm {
    Auto,
    Off,
}

#[derive(Parser)]
struct Args {
    /// Directory containing complete, frame.bin and resources-N.bin
    capture: PathBuf,
    #[arg(long, value_enum, default_value_t=Renderer::RealtimePt)]
    renderer: Renderer,
    #[arg(long, default_value = "target/prime-pt")]
    output: PathBuf,
    #[arg(long, default_value_t = 320)]
    width: u32,
    #[arg(long)]
    validate: bool,
    #[arg(long, value_enum, default_value_t=Omm::Auto)]
    omm: Omm,
}

fn main() -> Result<()> {
    let args = Args::parse();
    prime_renderer::replay(
        match args.renderer {
            Renderer::RealtimePt => prime_renderer::Renderer::RealtimePt,
            Renderer::VanillaRt => prime_renderer::Renderer::VanillaRt,
        },
        capture::read(&args.capture)?,
        args.width,
        args.validate,
        &args.output,
        matches!(args.omm, Omm::Auto),
    )
}
