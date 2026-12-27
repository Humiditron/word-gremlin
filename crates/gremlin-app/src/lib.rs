/*
######################################################
||                                                  ||
||  File:       lib.rs                              ||
||  Abstract:   Core offline proofread library.     ||
||  Date:       12/26/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Library root exposing Word Gremlin's offline lexical, phonetic, configuration,
//! and multi-stage proofreading engine to integration tests and helper binaries.

pub mod config;
pub mod job_object;
pub mod lexical;
pub mod part_file;
pub mod phonetic;
pub mod proofread;
#[cfg(windows)]
pub mod win32_ffi;
