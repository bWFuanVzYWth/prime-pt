mod capture;
use clap::Parser;
use prime_renderer::Result;
use std::path::PathBuf;
#[derive(Parser)]
struct Args {
    /// Directory containing complete, frame.bin and resources-N.bin
    capture: PathBuf,
    #[arg(long, default_value = "target/prime-pt")]
    output: PathBuf,
    #[arg(long, default_value_t = 320)]
    width: u32,
    #[arg(long)]
    validate: bool,
}

fn main() -> Result<()> {
    let args = Args::parse();
    prime_renderer::replay(
        capture::read(&args.capture)?,
        args.width,
        args.validate,
        &args.output,
    )
}
