use craft_print::backends::Backend as _;
use std::{error::Error, ops::ControlFlow, path::Path};
use winprint::{
    printer::{FilePrinter as _, PrintOutcome, PrinterDevice, WinPdfPrinter},
    ticket::PrintTicketBuilder,
};

fn main() -> Result<(), Box<dyn Error>> {
    let mut args = std::env::args().skip(1);
    let case = args.next().ok_or("expected a case")?;
    let queue = args.next().ok_or("expected a private queue")?;
    let file = args.next().ok_or("expected a fixture")?;
    assert!(queue.starts_with("Craft winprint QA "));
    match case.as_str() {
        "submit" => {
            let pdf = std::fs::read(&file)?;
            let job = craft_print::Job { printer: Some(queue), title: "Winprint release pin QA".into(), ..Default::default() };
            let options = craft_print::JobOptions::new().with_resolution(craft_print::Resolution::square(600));
            let request = craft_print::SubmitRequest::new(craft_print::Document::pdf(&pdf), job).with_options(options);
            let receipt = craft_print::SystemSpooler.submit(request)?;
            println!("{receipt:?}");
        }
        "cancel" => {
            let device = PrinterDevice::all()?.into_iter().find(|printer| printer.name() == queue).ok_or("private queue disappeared")?;
            let ticket = PrintTicketBuilder::new(&device)?.build()?;
            let mut observed = Vec::new();
            let outcome = WinPdfPrinter::new(device).print_with_progress(Path::new(&file), ticket, &mut |progress| {
                observed.push(progress.current());
                ControlFlow::Break(())
            })?;
            assert!(matches!(outcome, PrintOutcome::Canceled));
            assert_eq!(observed, [0]);
            println!("The immutable dependency returned Canceled at its first progress checkpoint");
        }
        _ => return Err("unknown case".into()),
    }
    Ok(())
}
