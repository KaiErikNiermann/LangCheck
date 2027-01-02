#![warn(clippy::pedantic, clippy::nursery)]
#![allow(
    clippy::missing_errors_doc,
    clippy::missing_panics_doc,
    clippy::module_name_repetitions
)]

pub mod checker {
    #![allow(clippy::pedantic, clippy::nursery, clippy::all, clippy::restriction)]
    include!(concat!(env!("OUT_DIR"), "/languagecheck.rs"));
}

pub mod cache;
pub mod config;
pub mod config_probe;
pub mod detection;
pub mod dictionary;
pub mod document;
pub mod engines;
pub mod feedback;
pub mod file_stamp;
pub mod foreign;
pub mod fs_util;
pub mod grammars;
pub mod hashing;
pub mod identifiers;
pub mod ignore_rules;
pub mod ignore_tracking;
pub mod insights;
pub mod language_words;
pub mod languages;
pub mod lsp;
pub mod morphology;
pub mod names;
pub mod native_host;
pub mod near_words;
pub mod orchestrator;
pub mod packs;
pub mod path_filter;
pub mod prose;
pub mod rules;
pub mod scoping;
pub mod selection;
pub mod site_dictionary;
pub mod sls;
pub mod style_rules;
pub mod suppression;
pub mod text_util;
pub mod unknown_words;
pub mod wire;
pub mod word_list_problem;
pub mod workspace;
pub mod workspace_state;
