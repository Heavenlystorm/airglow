use super::native::{self, Product, Profiles};
use serde::Deserialize;
use std::collections::BTreeSet;

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Shape {
    Ring,
    Strip,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Wiring {
    Series,
    Mirror,
    Unknown,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    pub id: Option<String>,
    pub model: String,
    pub aliases: Vec<String>,
    pub leds: usize,
    pub shape: Shape,
    pub wiring: Wiring,
    pub controller: Option<String>,
    pub source: String,
    pub layout: Option<Layout>,
}

/// Physical coordinates are optional. A nominal ring or strip is not evidence
/// of where an individual LED sits on a multi-ring or reverse-wired product.
#[derive(Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Layout {
    pub order: Vec<u16>,
    pub coordinates: Vec<[u16; 2]>,
    pub source: String,
}

impl Component {
    pub fn id(&self) -> String {
        self.id.clone().unwrap_or_else(|| native::slug(&self.model))
    }
}

pub fn validate(
    parts: &[Component],
    products: &[Product],
    profiles: &Profiles,
) -> Result<(), String> {
    if parts.is_empty() {
        return Err("empty component list".into());
    }
    let mut ids = BTreeSet::new();
    let mut names = BTreeSet::new();
    for model in &profiles.native_models {
        native::register(&mut names, &model.model)?;
        for alias in &model.aliases {
            native::register(&mut names, alias)?;
        }
    }
    for ext in &profiles.external_controllers {
        native::register(&mut names, &ext.model)?;
    }
    for p in parts {
        let id = p.id();
        if id.is_empty() || id.len() > 100 || native::slug(&id) != id || !ids.insert(id.clone()) {
            return Err(format!("invalid or duplicate layout ID {id:?}"));
        }
        native::register(&mut names, &p.model)?;
        for alias in &p.aliases {
            native::register(&mut names, alias)?;
        }
        if !(1..=512).contains(&p.leds) || !native::source(&p.source) {
            return Err(format!("{id}: invalid LED count or source"));
        }
        if let Some(key) = &p.controller
            && !products.iter().any(|d| d.id == *key && d.rgb > 0)
            && !profiles.external_controllers.iter().any(|d| d.id == *key)
        {
            return Err(format!("{id}: unknown lighting controller {key:?}"));
        }
        if let Some(layout) = &p.layout {
            if layout.order.len() != p.leds
                || layout.coordinates.len() != p.leds
                || !native::source(&layout.source)
            {
                return Err(format!(
                    "{id}: layout needs a source, an order and one point per LED"
                ));
            }
            if layout
                .order
                .iter()
                .copied()
                .collect::<BTreeSet<_>>()
                .into_iter()
                .ne(0..p.leds as u16)
            {
                return Err(format!(
                    "{id}: order must be a permutation of zero-based LED indices"
                ));
            }
            if layout.coordinates.iter().flatten().any(|&v| v > 1000)
                || layout.coordinates.iter().collect::<BTreeSet<_>>().len() != p.leds
            {
                return Err(format!("{id}: expected distinct coordinates in 0..=1000"));
            }
        }
    }
    Ok(())
}
