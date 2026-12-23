fn main() {
    // The migrations are built into the program, and cargo does not see that by itself.
    println!("cargo:rerun-if-changed=migrations");
}
