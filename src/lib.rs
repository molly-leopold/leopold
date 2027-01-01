//! Leopold: versioned, deterministic source and documentation graphs for citing every call in
//! generated code.
//!
//! [`model`] decides what to record. [`graph`] turns the files of a release into its graph, with
//! [`php`], [`code`], [`template`], [`markdown`], [`pdf`], [`epub`] and [`text`]. None of them does input or output. [`git`],
//! [`book`] and [`project`] do the input and output and decide nothing. [`commands`] is what the program runs.
//! It reaches GitHub through [`github`], and [`issue`] reads the issues found there. [`tracker`] keeps
//! track of what was imported, and [`ui`] shows it.

pub mod book;
pub mod code;
pub mod commands;
pub mod epub;
pub mod git;
pub mod github;
pub mod graph;
pub mod issue;
pub mod markdown;
pub mod model;
pub mod pdf;
pub mod php;
pub mod project;
pub mod template;
pub mod text;
pub mod tracker;
pub mod ui;
