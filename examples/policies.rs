//! Development catalog. No display connection or configuration selector.
pub mod floating_rust;
pub mod local;
use wadi::desktop::scrolling_definition;
use wadi_engine::descriptor::lookup;

fn main() -> Result<(), String> {
    let native = scrolling_definition()?;
    let floating = floating_rust::definition()?;
    let catalog = [native.schema(), floating.schema()];
    for entry in catalog {
        let schema = lookup(&catalog, entry.id())?;
        println!(
            "{} {:?} {:?}",
            schema.id(),
            schema.validate(&[])?,
            schema.actions()
        );
    }
    Ok(())
}
