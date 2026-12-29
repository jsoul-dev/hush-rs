//! Zero-dependency Windows resource emitter that embeds `assets/logo/icons/hush-rs.ico`
//! directly into `hush-rs.exe` as a standard Win32 `.res` file consumed natively by `link.exe`.

use std::env;
use std::fs;
use std::path::PathBuf;

const RT_ICON: u16 = 3;
const RT_GROUP_ICON: u16 = 14;

fn main() {
    println!("cargo:rerun-if-changed=assets/logo/icons/hush-rs.ico");

    if env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
        return;
    }

    let ico_path = PathBuf::from("assets/logo/icons/hush-rs.ico");
    let ico_bytes = fs::read(&ico_path)
        .unwrap_or_else(|e| panic!("failed to read {}: {e}", ico_path.display()));

    let res_bytes = build_win32_icon_res(&ico_bytes);
    let out_dir = PathBuf::from(env::var("OUT_DIR").expect("OUT_DIR not set"));
    let res_path = out_dir.join("hush-rs-icon.res");
    fs::write(&res_path, res_bytes)
        .unwrap_or_else(|e| panic!("failed to write {}: {e}", res_path.display()));

    println!("cargo:rustc-link-arg-bins={}", res_path.display());
}

fn build_win32_icon_res(ico: &[u8]) -> Vec<u8> {
    assert!(ico.len() >= 6, "ICO file too small");
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ico_type = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]);
    assert!(
        reserved == 0 && ico_type == 1 && count > 0,
        "invalid ICO header"
    );

    let mut res = Vec::with_capacity(ico.len() + 256);

    // 32-byte empty RES header required at offset 0 of every Win32 .res file.
    write_res_entry(&mut res, 0, 0, &[]);

    // Build RT_GROUP_ICON payload (6-byte header + count * 14-byte GRPICONDIRENTRY).
    let mut group = Vec::with_capacity(6 + usize::from(count) * 14);
    group.extend_from_slice(&0u16.to_le_bytes()); // idReserved
    group.extend_from_slice(&1u16.to_le_bytes()); // idType = ICON
    group.extend_from_slice(&count.to_le_bytes()); // idCount

    for i in 0..count {
        let off = 6 + usize::from(i) * 16;
        assert!(off + 16 <= ico.len(), "truncated ICO directory entry");
        let entry = &ico[off..off + 16];

        let img_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let img_off = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        assert!(img_off + img_size <= ico.len(), "truncated ICO image data");

        let icon_id = i + 1;
        write_res_entry(
            &mut res,
            RT_ICON,
            icon_id,
            &ico[img_off..img_off + img_size],
        );

        // GRPICONDIRENTRY is the first 12 bytes of ICONDIRENTRY + 2-byte resource ID.
        group.extend_from_slice(&entry[0..12]);
        group.extend_from_slice(&icon_id.to_le_bytes());
    }

    // Group icon ID 1 is used by Windows Explorer as the primary executable icon.
    write_res_entry(&mut res, RT_GROUP_ICON, 1, &group);
    res
}

fn write_res_entry(out: &mut Vec<u8>, res_type: u16, res_id: u16, data: &[u8]) {
    let data_size = u32::try_from(data.len()).expect("resource too large");
    let header_size: u32 = 32;

    out.extend_from_slice(&data_size.to_le_bytes());
    out.extend_from_slice(&header_size.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // numeric type marker
    out.extend_from_slice(&res_type.to_le_bytes());
    out.extend_from_slice(&0xFFFFu16.to_le_bytes()); // numeric name/ID marker
    out.extend_from_slice(&res_id.to_le_bytes());
    out.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    out.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags (MOVEABLE | PURE | DISCARDABLE)
    out.extend_from_slice(&0x0409u16.to_le_bytes()); // LanguageId (en-US)
    out.extend_from_slice(&0u32.to_le_bytes()); // Version
    out.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    out.extend_from_slice(data);

    // Pad entry to a 4-byte DWORD boundary.
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
}
