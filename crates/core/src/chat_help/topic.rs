use super::{
    cells_sections, config_help, config_sections, config_topic, help_with_store, keys_sections,
    pairs, section, serve_help, status_sections, topic_name, Command, CONFIG_DOC, IMAGES_HELP,
};
use crate::chat_thread::config_root;
use crate::spec::SPEC_HELP;
use std::path::Path;

pub const TOPIC_NAMES: [&str; 7] = [
    "keys", "cells", "status", "images", "config", "spec", "serve",
];

pub fn topic_names() -> impl Iterator<Item = &'static str> {
    Command::ALL.into_iter().map(topic_name).chain(TOPIC_NAMES)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Section {
    Command(Command),
    Keys,
    Cells,
    Status,
    Images,
    Spec,
    Serve,
}

impl Section {
    const NAMED: [(&'static str, Section); 6] = [
        ("keys", Section::Keys),
        ("cells", Section::Cells),
        ("status", Section::Status),
        ("images", Section::Images),
        ("spec", Section::Spec),
        ("serve", Section::Serve),
    ];

    pub(super) fn parse(text: &str) -> Option<Section> {
        let wanted = text.strip_prefix('/').unwrap_or(text);
        Command::ALL
            .into_iter()
            .find(|command| topic_name(*command).eq_ignore_ascii_case(wanted))
            .map(Section::Command)
            .or_else(|| {
                Section::NAMED
                    .into_iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case(wanted))
                    .map(|(_, section)| section)
            })
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Topic {
    Section(Section),
    Config(Option<String>),
}

impl Topic {
    pub fn parse(text: &str) -> Option<Topic> {
        match config_topic(Some(text)) {
            Some(section) => Some(Topic::Config(section.map(str::to_string))),
            None => Section::parse(text.trim()).map(Topic::Section),
        }
    }
}

pub fn local_help(topic: Option<&Topic>, width: usize, store: &Path, config: &Path) -> String {
    match topic {
        None => help_with_store(width, store),
        Some(Topic::Section(section)) => section_text(*section, width),
        Some(Topic::Config(section)) => {
            config_help(config, Some(&config_root(store)), section.as_deref())
                .unwrap_or_else(|error| error)
        }
    }
}

pub(super) fn section_text(topic: Section, width: usize) -> String {
    let mut out = String::new();
    match topic {
        Section::Command(command) => command_section(&mut out, command, width),
        Section::Keys => keys_sections(&mut out, width),
        Section::Cells => cells_sections(&mut out, width),
        Section::Status => status_sections(&mut out, width),
        Section::Images => out.push_str(IMAGES_HELP),
        Section::Spec => out.push_str(SPEC_HELP),
        Section::Serve => out.push_str(&serve_help(width)),
    }
    out
}

fn command_section(out: &mut String, command: Command, width: usize) {
    section(out, command.name(), pairs(command.usage()), width);
    let name = topic_name(command);
    if config_sections(CONFIG_DOC)
        .iter()
        .any(|(section, _)| section == name)
    {
        out.push_str(&format!("Settings: help topic \"config {name}\"\n"));
    }
}
