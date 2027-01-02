//! The user guide names every parameter, setting, wave and effect, with its range.

use gizmo_core::params::{
    ENVELOPES, FILTER_1, FILTER_2, KEYS, LEVEL, LFO, Labels, NOISE, PITCH, Param, SOURCES, WAVE,
    WAVES,
};
use gizmo_core::settings::{EFFECTS, PRESET_SETTINGS, SETTINGS, Setting};
use gizmo_plugin::editor::{GUIDE, Page, guide};
use gizmo_plugin::files::RomKind;
use zerosize_randomize::IgfxCategory;

const PAGE: &str = include_str!("../../../docs/index.html");

/// The part of the guide with this id.
fn section(id: &str) -> &'static str {
    let (_, rest) = PAGE
        .split_once(&format!("id=\"{id}\""))
        .unwrap_or_else(|| panic!("the guide has no section {id}"));
    rest.split_once("</section>").map_or(rest, |(own, _)| own)
}

/// The line of a table for something the editor shows with this name and range.
fn line(name: &str, range: &str) -> String {
    let name = name.to_uppercase().replace('>', "&gt;");
    format!("<tr><th>{name}</th><td>{range}</td>")
}

/// A range as the editor shows it.
fn range(names: &[&str], [min, max]: [String; 2]) -> String {
    if names == SOURCES {
        "<a href=\"#sources\">a source</a>".into()
    } else if (1..=6).contains(&names.len()) {
        names.join(", ").to_uppercase()
    } else {
        format!("{min} to {max}")
    }
}

fn of_param(p: &Param) -> String {
    let names = match p.labels {
        Labels::Number => &[][..],
        Labels::Names(names) => names,
    };
    let is_key = ["Key Low", "Key High", "Rolloff Key", "Track Break"].contains(&p.name);
    let ends = if is_key {
        ["C-1", "G9"].map(String::from)
    } else {
        [p.min, p.max].map(|v| p.text(v).to_uppercase())
    };
    line(p.name, &range(names, ends))
}

fn of_setting(s: &Setting) -> String {
    let ends = if s.name.ends_with(" Note") {
        ["C-1", "G9"].map(String::from)
    } else {
        [s.min, s.max].map(|v| s.text(v).to_uppercase())
    };
    line(s.name, &range(s.labels, ends))
}

fn listed(names: &[&str]) -> Vec<String> {
    let escape = |n: &str| n.to_uppercase().replace('&', "&amp;").replace('>', "&gt;");
    names
        .iter()
        .map(|n| format!("</i> {}</li>", escape(n)))
        .collect()
}

#[test]
fn the_guide_has_every_parameter_and_setting() {
    let params = |groups: &[&[Param]]| groups.concat().iter().map(of_param).collect::<Vec<_>>();
    let settings = |s: &[Setting]| s.iter().map(of_setting).collect::<Vec<_>>();
    let tempo = SETTINGS.iter().position(|s| s.name == "Tempo").unwrap();
    let sources = SOURCES.iter().map(|s| s.to_uppercase()).collect();
    let types = IgfxCategory::ALL.map(|t| format!("<b>{}</b>", t.label()));
    let roms = RomKind::LABELS.map(|l| format!("<th>{l}</th>"));
    let parts = [
        ("wave", params(&[WAVE, PITCH])),
        ("wave", listed(&WAVES)),
        ("filter", params(&[FILTER_1, FILTER_2])),
        ("env", params(&ENVELOPES)),
        ("mod", params(&[LFO, NOISE])),
        ("sources", sources),
        ("mix", params(&[LEVEL, KEYS])),
        ("fx", settings(&SETTINGS[..tempo])),
        ("fx", listed(&EFFECTS)),
        ("arp", settings(&SETTINGS[tempo..PRESET_SETTINGS])),
        ("panel", settings(&SETTINGS[PRESET_SETTINGS..])),
        ("random", types.to_vec()),
        ("rom", roms.to_vec()),
    ];
    let mut gaps = vec![];
    for (id, lines) in parts {
        let text = section(id);
        gaps.extend(
            lines
                .into_iter()
                .filter(|l| !text.contains(l))
                .map(|l| format!("{id}: {l}")),
        );
    }
    assert!(
        gaps.is_empty(),
        "docs/index.html lacks:\n{}",
        gaps.join("\n")
    );
}

#[test]
fn every_help_button_leads_to_a_part_of_the_guide() {
    for page in Page::ALL.map(Some).into_iter().chain([None]) {
        let url = guide(page);
        let id = url
            .strip_prefix(GUIDE)
            .and_then(|rest| rest.strip_prefix('#'));
        let id = id.expect("an anchor in the guide");
        assert!(PAGE.contains(&format!("<section id=\"{id}\"")), "{url}");
    }
}
