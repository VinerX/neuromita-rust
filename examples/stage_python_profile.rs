use std::{env, path::PathBuf};
fn main() -> Result<(), &'static str> {
    let args = env::args_os()
        .skip(1)
        .map(PathBuf::from)
        .collect::<Vec<_>>();
    let [source, target] = args.as_slice() else {
        return Err("expected Settings and new scratch directory");
    };
    let report = neuromita::preset_transfer::stage_compatible_profile(source, target)?;
    println!("{report}");
    Ok(())
}
