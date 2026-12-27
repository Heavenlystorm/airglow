//! Compile reviewed hardware data into read-only slices. No HID calls or network access.
#[path = "../../hardware/build/bridge_usb.rs"]
mod bridge_usb;
#[path = "../../hardware/build/components.rs"]
mod components;
#[path = "src/catalog/evidence.rs"]
pub mod evidence;
#[path = "../../hardware/build/native.rs"]
mod native;
#[path = "../../hardware/build/validate.rs"]
mod validate;

use std::fmt::Write;
use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    let (products, profiles, _) = native::read(false).expect("native catalog");
    let records = native::parse("evidence", include_str!("../../hardware/evidence.json"))
        .expect("evidence format");
    validate::evidence(&records, &products).expect("hardware evidence");
    let parts: Vec<components::Component> =
        native::parse("components", include_str!("../../hardware/components.json"))
            .expect("component catalog");
    components::validate(&parts, &products, &profiles).expect("component validation");

    // Only typed enum variants and Rust-escaped literals enter the output.
    let mut output = String::from("const NATIVE: &[NativeProfile] = &[\n");
    for p in &products {
        let model = profiles
            .native_models
            .iter()
            .find(|m| m.model == p.model)
            .unwrap();
        let (vid, pid) = native::usb(&p.id).unwrap();
        writeln!(output,"NativeProfile {{ id: {:?}, vid: {vid}, pid: {pid}, model: {:?}, aliases: &{:?}, \
            family: {:?}, protocol_version: {}, rgb: {}, pwm: {}, windows: Support::{:?}, linux: Support::{:?} }},",
            p.id,p.model,model.aliases,p.family,model.protocol_version,p.rgb,p.pwm,p.windows,p.linux).unwrap();
    }
    output.push_str("];\nconst COMPONENTS: &[ComponentProfile] = &[\n");
    for p in &parts {
        write!(output,"ComponentProfile {{ id: {:?}, model: {:?}, aliases: &{:?}, leds: {}, shape: Shape::{:?}, \
            wiring: Wiring::{:?}, controller: {:?}, source: {:?}, layout: ",
            p.id(),p.model,p.aliases,p.leds,p.shape,p.wiring,p.controller,p.source).unwrap();
        if let Some(layout) = &p.layout {
            write!(
                output,
                "Some(PhysicalLayout {{ order: &{:?}, coordinates: &{:?}, source: {:?} }})",
                layout.order, layout.coordinates, layout.source
            )
            .unwrap();
        } else {
            output.push_str("None");
        }
        output.push_str(" },\n");
    }
    output.push_str("];\n");
    bridge_usb::emit(&mut output);
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap());
    fs::write(out.join("catalog.rs"), output).expect("write static hardware catalog");
}
