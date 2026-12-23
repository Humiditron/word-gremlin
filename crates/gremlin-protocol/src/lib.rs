/*
######################################################
||                                                  ||
||  File:       lib.rs                              ||
||  Abstract:   Shared radio protocol & creds       ||
||              crate.                              ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||                                                  ||
######################################################
*/

//! Shared IPC protocol types and encrypted credential storage for Word Gremlin.

#![forbid(unsafe_code)]
#![deny(missing_docs)]

pub mod creds;
pub mod radio;
