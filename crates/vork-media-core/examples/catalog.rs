//! Prints what a library holds as media, and reads the start of its first
//! video: `cargo run -p vork-media-core --example catalog -- LIBRARY`
//! (through this machine's own node, as its owner).

fn main() {
    let ns = std::env::args().nth(1).expect("usage: catalog LIBRARY");
    let lib = vork_media_core::Library::new();
    let files = lib.files(&ns).expect("the library's files");
    let plays = lib.plays(&ns).expect("its plays");
    let cat = vork_media_core::Catalog::build(&[(ns.clone(), files)]);
    let mut kinds = std::collections::BTreeMap::new();
    for it in cat.items.values() {
        *kinds.entry(format!("{:?}", it.kind)).or_insert(0) += 1;
    }
    println!("{kinds:?}, {} plays, writable: {}", plays.len(), lib.writable(&ns));
    if let Some(v) = cat.items.values().find(|i| matches!(i.kind, vork_media_core::Kind::Movie | vork_media_core::Kind::Episode)) {
        let f = v.file.as_ref().unwrap();
        let t = std::time::Instant::now();
        let data = lib.read_range(&f.ns, &f.cap, 0, 256 << 10, 30_000).expect("a read");
        println!("{}: {} bytes in {:?}", v.name, data.len(), t.elapsed());
    }
    let j = vork_media_core::catalog_json(&cat);
    println!("json: {} bytes", j.to_string().len());
}
