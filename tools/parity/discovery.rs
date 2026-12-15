//! Compare the native search with the archived MCP implementation without building Horizon.
#[path = "../../mod/mineagent/src/core/src/discovery.rs"]
mod discovery;
#[path = "../../mod/mineagent/src/core/src/json.rs"]
mod json;

use json::Json;
fn main() {
    let mut lines = std::io::stdin().lines();
    let catalog = Json::parse(&lines.next().unwrap().unwrap()).unwrap();
    let all = catalog.as_array().unwrap();
    for line in lines {
        let args = Json::parse(&line.unwrap()).unwrap();
        println!("{}", discovery::discover(all, &args));
    }
}
