/*
######################################################
||                                                  ||
||  File:       lib.rs                              ||
||  Abstract:   Shared radio protocol & creds.      ||
||  Date:       12/11/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Shared IPC protocol types and encrypted credential storage for Word Gremlin.

#![forbid(unsafe_code)]
#![deny(missing_docs)]
#![deny(clippy::indexing_slicing)]
#![warn(
    clippy::cast_possible_truncation,
    clippy::cast_possible_wrap,
    clippy::cast_sign_loss,
    clippy::cast_precision_loss
)]

pub mod creds;
pub mod gec;
pub mod radio;
