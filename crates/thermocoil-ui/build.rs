//! Gives the Windows program its icon and version details.
//!
//! The resources go into a COFF object written here, so the build needs no
//! resource compiler and every Windows linker accepts it.

use std::{env, fs, path::Path};

const ICON: &str = "assets/thermocoil-studio.ico";
const AUTHOR: &str = "Mohammad Ashraful Alam Shiplu";

const RT_ICON: u32 = 3;
const RT_GROUP_ICON: u32 = 14;
const RT_VERSION: u32 = 16;
const ENGLISH_US: u32 = 0x0409;

struct Resource {
    kind: u32,
    id: u32,
    data: Vec<u8>,
}

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    println!("cargo:rerun-if-changed={ICON}");
    let target = |key: &str| env::var(key).unwrap_or_default();
    if target("CARGO_CFG_TARGET_OS") != "windows" || target("CARGO_CFG_TARGET_ARCH") != "x86_64" {
        return;
    }
    let mut resources = icon(&fs::read(ICON).expect("application icon"));
    resources.push(Resource {
        kind: RT_VERSION,
        id: 1,
        data: version(),
    });
    let object = Path::new(&target("OUT_DIR")).join("resources.o");
    fs::write(&object, coff(&resources)).expect("resource object");
    println!("cargo:rustc-link-arg-bins={}", object.display());
}

fn word(data: &mut Vec<u8>, value: u16) {
    data.extend(value.to_le_bytes());
}

fn long(data: &mut Vec<u8>, value: u32) {
    data.extend(value.to_le_bytes());
}

fn align(data: &mut Vec<u8>, to: usize) {
    data.resize(data.len().next_multiple_of(to), 0);
}

/// Each image of an `.ico` file, and the group that lists them.
fn icon(file: &[u8]) -> Vec<Resource> {
    let count = u16::from_le_bytes([file[4], file[5]]);
    let mut group = file[..6].to_vec();
    let mut resources = Vec::new();
    for index in 0..count {
        let entry = &file[6 + 16 * usize::from(index)..][..16];
        let at = |i: usize| u32::from_le_bytes(entry[i..i + 4].try_into().unwrap()) as usize;
        let (size, offset) = (at(8), at(12));
        // A group entry ends with the image's resource number, not its offset.
        group.extend(&entry[..12]);
        word(&mut group, index + 1);
        resources.push(Resource {
            kind: RT_ICON,
            id: u32::from(index) + 1,
            data: file[offset..offset + size].to_vec(),
        });
    }
    resources.push(Resource {
        kind: RT_GROUP_ICON,
        id: 1,
        data: group,
    });
    resources
}

/// One node of a version resource: length, value length, type, name, value and
/// children, each on a four-byte boundary.
fn node(name: &str, text: bool, value: &[u8], children: &[Vec<u8>]) -> Vec<u8> {
    let mut data = Vec::new();
    word(&mut data, 0);
    let units = if text { value.len() / 2 } else { value.len() };
    word(&mut data, units as u16);
    word(&mut data, u16::from(text));
    data.extend(utf16(name));
    align(&mut data, 4);
    data.extend(value);
    for child in children {
        align(&mut data, 4);
        data.extend(child);
    }
    let length = data.len() as u16;
    data[..2].copy_from_slice(&length.to_le_bytes());
    data
}

fn utf16(text: &str) -> Vec<u8> {
    text.encode_utf16()
        .chain([0])
        .flat_map(u16::to_le_bytes)
        .collect()
}

fn version() -> Vec<u8> {
    let number = env::var("CARGO_PKG_VERSION").unwrap();
    let part = |key: &str| env::var(key).unwrap().parse::<u32>().unwrap();
    let high = part("CARGO_PKG_VERSION_MAJOR") << 16 | part("CARGO_PKG_VERSION_MINOR");
    let low = part("CARGO_PKG_VERSION_PATCH") << 16;
    let mut fixed = Vec::new();
    for value in [
        0xFEEF_04BD, // signature
        0x0001_0000, // structure version
        high,
        low,
        high,
        low,
        0x3F,
        0,
        0x0004_0004, // Windows NT, 32-bit interface
        1,           // application
        0,
        0,
        0,
    ] {
        long(&mut fixed, value);
    }
    let strings: Vec<_> = [
        ("CompanyName", AUTHOR),
        ("FileDescription", "ThermoCoil Studio"),
        ("FileVersion", &number),
        ("InternalName", "thermocoil-studio"),
        ("LegalCopyright", &format!("© 2026 {AUTHOR}")),
        ("OriginalFilename", "thermocoil-studio.exe"),
        ("ProductName", "ThermoCoil Studio"),
        ("ProductVersion", &number),
    ]
    .into_iter()
    .map(|(name, value)| node(name, true, &utf16(value), &[]))
    .collect();
    let table = node("040904B0", true, &[], &strings);
    let mut language = Vec::new();
    word(&mut language, ENGLISH_US as u16);
    word(&mut language, 1200);
    let translation = node("Translation", false, &language, &[]);
    node(
        "VS_VERSION_INFO",
        false,
        &fixed,
        &[
            node("StringFileInfo", true, &[], &[table]),
            node("VarFileInfo", true, &[], &[translation]),
        ],
    )
}

/// An x86-64 object with one `.rsrc` section: the directory of resource kinds,
/// a directory of numbers for each kind, one of languages for each number, the
/// data entries and the data. Resources must be sorted by kind and number.
fn coff(resources: &[Resource]) -> Vec<u8> {
    const SUBDIRECTORY: u32 = 0x8000_0000;
    let mut kinds: Vec<(u32, Vec<&Resource>)> = Vec::new();
    for resource in resources {
        match kinds.last_mut() {
            Some((kind, list)) if *kind == resource.kind => list.push(resource),
            _ => kinds.push((resource.kind, vec![resource])),
        }
    }
    let directory = |entries: usize| 16 + 8 * entries;
    let header = |data: &mut Vec<u8>, entries: usize| {
        data.extend([0; 14]);
        word(data, entries as u16);
    };
    let names = directory(kinds.len());
    let languages = names + kinds.iter().map(|(_, r)| directory(r.len())).sum::<usize>();
    let entries = languages + resources.len() * directory(1);

    let mut section = Vec::new();
    header(&mut section, kinds.len());
    let mut offset = names;
    for (kind, list) in &kinds {
        long(&mut section, *kind);
        long(&mut section, SUBDIRECTORY | offset as u32);
        offset += directory(list.len());
    }
    for (_, list) in &kinds {
        header(&mut section, list.len());
        for resource in list {
            long(&mut section, resource.id);
            long(&mut section, SUBDIRECTORY | offset as u32);
            offset += directory(1);
        }
    }
    for index in 0..resources.len() {
        header(&mut section, 1);
        long(&mut section, ENGLISH_US);
        long(&mut section, (entries + 16 * index) as u32);
    }
    let mut data = entries + 16 * resources.len();
    for resource in resources {
        // The linker adds the section address to this offset.
        long(&mut section, data as u32);
        long(&mut section, resource.data.len() as u32);
        long(&mut section, 0);
        long(&mut section, 0);
        data += resource.data.len().next_multiple_of(8);
    }
    for resource in resources {
        section.extend(&resource.data);
        align(&mut section, 8);
    }

    let raw = 20 + 40;
    let relocations = raw + section.len();
    let symbols = relocations + 10 * resources.len();
    let mut object = Vec::new();
    word(&mut object, 0x8664);
    word(&mut object, 1);
    long(&mut object, 0);
    long(&mut object, symbols as u32);
    long(&mut object, 1);
    word(&mut object, 0);
    word(&mut object, 0);
    object.extend(b".rsrc\0\0\0");
    long(&mut object, 0);
    long(&mut object, 0);
    long(&mut object, section.len() as u32);
    long(&mut object, raw as u32);
    long(&mut object, relocations as u32);
    long(&mut object, 0);
    word(&mut object, resources.len() as u16);
    word(&mut object, 0);
    // Initialized, readable data on an eight-byte boundary.
    long(&mut object, 0x4040_0040);
    object.extend(&section);
    for index in 0..resources.len() {
        long(&mut object, (entries + 16 * index) as u32);
        long(&mut object, 0);
        word(&mut object, 3); // IMAGE_REL_AMD64_ADDR32NB
    }
    object.extend(b".rsrc\0\0\0");
    long(&mut object, 0);
    word(&mut object, 1);
    word(&mut object, 0);
    object.extend([3, 0]); // static, no auxiliary records
    long(&mut object, 4); // empty string table
    object
}
