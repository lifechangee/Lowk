use lowk_stealth::swatches::{run_all, to_html, to_json};

fn main() {
    let dir = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures");
    let rs = run_all();
    std::fs::write(dir.join("swatches.json"), to_json(&rs)).unwrap();
    std::fs::write(dir.join("swatches.html"), to_html(&rs)).unwrap();
    let bad: Vec<_> = rs.iter().filter(|r| !r.ok()).map(|r| r.name).collect();
    println!("{} swatches, {} failing {:?}", rs.len(), bad.len(), bad);
}
