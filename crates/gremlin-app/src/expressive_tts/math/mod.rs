/*
######################################################
||                                                  ||
||  File:       mod.rs                              ||
||  Abstract:   Riemannian, CORAL, and Bures math.  ||
||  Date:       12/19/2026                          ||
||  Author:     Humiditron and Gemini               ||
||  License:    MIT                                 ||
||                                                  ||
######################################################
*/

//! Pure-Rust `f64` linear algebra and geometric voice-steering subsystem:
//!
//! - **Tangent-Space ZCA + Fréchet Mean** on the hypersphere for 1D speaker vectors.
//! - **CORAL** (Correlation Alignment) for full-covariance frame matching.
//! - **Gaussian Wasserstein-2 (Bures) Barycenter** for multi-frame voice prompts.

mod bures;
pub use self::bures::{PromptDistView, bures_barycenter_steer};

mod coral;
pub use self::coral::coral_align_frames;

mod linalg;
pub use self::linalg::{SpeakerSubspace, ThinCovFactor};

mod spherical;
pub use self::spherical::{
    effective_convex_weights, frechet_mean_sphere, normalize_unit, spherical_exp, spherical_log,
};
