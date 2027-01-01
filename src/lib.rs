//! Leopold: versioned, deterministic source and documentation graphs for citing every call in
//! generated code.
//!
//! [`model`] decides what to record. [`graph`] turns the files of a release into its graph, with
//! [`php`], [`code`], [`template`], [`markdown`], [`rest`], [`pdf`], [`epub`], [`web`], [`archive`], [`site`] and [`text`]. None of them does input or output. [`git`],
//! [`book`], [`crawl`] and [`project`] do the input and output and decide nothing. [`commands`] is what the program runs.
//! [`readme`] introduces a published project to its readers. [`guide`] asks the questions of `leopold add`.
//! The program reaches GitHub through [`github`], and [`issue`] reads the issues found there. [`tracker`] keeps
//! track of what was imported, and [`ui`] shows it.

pub mod archive;
pub mod book;
pub mod code;
pub mod commands;
pub mod crawl;
pub mod credits;
pub mod epub;
pub mod git;
pub mod github;
pub mod graph;
pub mod guide;
pub mod issue;
pub mod markdown;
pub mod model;
pub mod pdf;
pub mod php;
pub mod project;
pub mod readme;
pub mod rest;
pub mod site;
pub mod template;
pub mod text;
pub mod tracker;
pub mod ui;
pub mod web;
