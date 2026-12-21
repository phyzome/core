use phyzome::cli::{Failure, Output};
use serde_json::json;
use std::{
    env,
    io::{self, Write},
    process::ExitCode,
};

fn main() -> ExitCode {
    let failure = match phyzome::cli::run(env::args_os().skip(1)) {
        Ok(output) => {
            let mut stdout = io::stdout().lock();
            let written = match &output {
                Output::Json(value) => writeln!(stdout, "{value}"),
                // Written exactly as given: compiled-in Markdown, or a
                // computed line (`diff FILE JSON --revision`).
                Output::Text(text) => stdout.write_all(text.as_bytes()),
            };
            match written.and_then(|_| stdout.flush()) {
                Ok(()) => return ExitCode::SUCCESS,
                // The reader closed the pipe (`phyzome schema | head`): the
                // operation completed and the reader chose to stop reading.
                Err(error) if error.kind() == io::ErrorKind::BrokenPipe => {
                    return ExitCode::SUCCESS;
                }
                Err(error) => {
                    let mut report = Failure::from(format!("Operation completed, but writing the response to stdout failed: {error}. Do not repeat the operation; inspect the project or output first.")).report();
                    report["completed"] = json!(true);
                    report
                }
            }
        }
        Err(failure) => failure.report(),
    };
    let _ = writeln!(io::stderr().lock(), "{failure}");
    ExitCode::FAILURE
}
