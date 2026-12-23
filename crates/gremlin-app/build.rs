/*
######################################################
||                                                  ||
||  File:       build.rs                            ||
||  Abstract:   Tauri Windows resource build hook.  ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Tauri build script.

fn main() {
    println!("cargo:rerun-if-changed=icons/icon.ico");
    println!("cargo:rerun-if-changed=icons/icon.png");
    tauri_build::build();
}
