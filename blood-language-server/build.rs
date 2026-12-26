fn main() {
    let source = "vendor/anomaly-blood/src";
    println!("cargo:rerun-if-changed={source}");
    cc::Build::new()
        .std("c11")
        .include(source)
        .file(format!("{source}/parser.c"))
        .file(format!("{source}/scanner.c"))
        .compile("anomaly_blood_parser");
}
