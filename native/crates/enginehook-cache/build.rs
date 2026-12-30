//! Finds the DirectStorage runtime the GDeflate tests load
//! (`build_workspace.rs`). Nothing here reaches the product.

#[path = "build_workspace.rs"]
mod workspace;

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed=build_workspace.rs");
    workspace::directstorage();
}
