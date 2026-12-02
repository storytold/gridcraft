#[path = "../../acceptance/crates/print/examples/print_acceptance/fixture.rs"]
mod fixture;

fn main() -> std::io::Result<()> {
    let dest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let large: Vec<_> = (1..=104).collect();
    for (name, pages, plotter) in [("range", &[2, 4][..], false), ("large", large.as_slice(), false), ("plotter", &[1][..], true)] {
        std::fs::write(dest.join(format!("{name}.pdf")), fixture::pdf(pages, plotter))?;
    }
    Ok(())
}
