use std::{env, fs, path::PathBuf};

fn main() {
    // These two pure items still live in the GPUI binary. Compile the originals,
    // not a benchmark copy. Both end with a closing brace in column zero.
    const APP: &str = "../../src/app.rs";
    println!("cargo:rerun-if-changed={APP}");
    let app = fs::read_to_string(APP).unwrap().replace("\r\n", "\n");
    let mut outline = String::new();
    for prefix in ["pub struct OutlineEntry {", "pub fn build_outline("] {
        let start = app
            .find(&format!("\n{prefix}"))
            .unwrap_or_else(|| panic!("update reading-bench: missing {prefix} in {APP}"));
        let (item, _) = app[start..].split_once("\n}\n").expect("outline item end");
        outline.push_str(item);
        outline.push_str("\n}\n");
    }
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("outline.rs"), outline).unwrap();
}
