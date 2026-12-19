//! Render-driven scrolling, chart, and overlay contracts for settings/history.
//!
//! Splits shared render/buffer utilities ([`helpers`]), scroll-window and
//! hit-target coverage ([`scrolling`]), and chart/alert occlusion contracts
//! ([`overlays_and_charts`]).

mod helpers;
mod overlays_and_charts;
mod scrolling;
