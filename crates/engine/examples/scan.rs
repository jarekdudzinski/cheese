//! Lists the HID++ interfaces found and the mice behind them, printing the
//! traffic. Changes nothing.
use std::io;
use std::time::Duration;

use cheese_engine::Transport;
use cheese_engine::device::Mouse;

struct Traced(Box<dyn Transport>);

impl Transport for Traced {
    fn write(&mut self, report: &[u8]) -> io::Result<()> {
        println!("  -> {}", hex(report));
        self.0.write(report)
    }
    fn read(&mut self, timeout: Duration) -> io::Result<Option<Vec<u8>>> {
        let r = self.0.read(timeout);
        match &r {
            Ok(Some(report)) => println!("  <- {}", hex(report)),
            other => println!("  <- {other:?}"),
        }
        r
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect::<Vec<_>>()
        .join(" ")
}

fn main() {
    let discovery = cheese_engine::platform::discover();
    println!("problems: {:?}", discovery.problems);
    for node in discovery.nodes {
        let mut traced = Traced(node.transport);
        let found = Mouse::find_all(&mut traced);
        println!(
            "{}: {:?}",
            node.label,
            found.map(|m| m.iter().map(|m| m.device).collect::<Vec<_>>())
        );
    }
}
