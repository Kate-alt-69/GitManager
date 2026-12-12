use std::{env, fs, path::PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=windows/gitmanager.manifest");
    println!("cargo:rerun-if-changed=../../src-tauri/icons/icon.ico");

    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_env = env::var("CARGO_CFG_TARGET_ENV").unwrap_or_default();
    if target_os != "windows" || target_env != "msvc" {
        return;
    }

    let manifest_dir = PathBuf::from(
        env::var_os("CARGO_MANIFEST_DIR")
            .expect("Cargo must provide CARGO_MANIFEST_DIR"),
    );
    let manifest = manifest_dir.join("windows").join("gitmanager.manifest");
    let icon = manifest_dir.join("../../src-tauri/icons/icon.ico");
    let out_dir = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo must provide OUT_DIR"));
    let resource_file = out_dir.join("gitmanager.res");

    let manifest_bytes = fs::read(&manifest).unwrap_or_else(|error| {
        panic!("Could not read GitManager's Windows application manifest ({}): {error}", manifest.display())
    });
    let icon_bytes = fs::read(&icon).unwrap_or_else(|error| {
        panic!("Could not read GitManager's Windows application icon ({}): {error}", icon.display())
    });

    // Emit the standard Win32 .res container directly. This avoids depending
    // on rc.exe being installed or discoverable on the developer's PATH.
    let resources = build_windows_resources(&icon_bytes, &manifest_bytes)
        .unwrap_or_else(|error| panic!("Could not build GitManager's Windows resources: {error}"));
    fs::write(&resource_file, resources)
        .expect("Could not write GitManager's Windows resource file");

    println!("cargo:rustc-link-arg-bin=gitmanager={}", resource_file.display());
}

fn build_windows_resources(icon: &[u8], manifest: &[u8]) -> Result<Vec<u8>, String> {
    if icon.len() < 6 || read_u16(icon, 0)? != 0 || read_u16(icon, 2)? != 1 {
        return Err("icon.ico has an invalid ICO header".to_string());
    }
    let count = read_u16(icon, 4)? as usize;
    if count == 0 {
        return Err("icon.ico contains no icon images".to_string());
    }
    let directory_end = 6usize
        .checked_add(count.checked_mul(16).ok_or("ICO directory size overflow")?)
        .ok_or("ICO directory size overflow")?;
    if directory_end > icon.len() {
        return Err("icon.ico has a truncated image directory".to_string());
    }

    let mut output = Vec::new();
    // Every .res file begins with a null resource header.
    output.extend_from_slice(&0u32.to_le_bytes());
    output.extend_from_slice(&32u32.to_le_bytes());
    output.extend_from_slice(&[0; 24]);

    let mut group_icon = Vec::with_capacity(6 + count * 14);
    group_icon.extend_from_slice(&0u16.to_le_bytes());
    group_icon.extend_from_slice(&1u16.to_le_bytes());
    group_icon.extend_from_slice(&(count as u16).to_le_bytes());

    for index in 0..count {
        let entry = 6 + index * 16;
        let bytes_in_resource = read_u32(icon, entry + 8)?;
        let image_offset = read_u32(icon, entry + 12)?;
        let image_end = (image_offset as usize)
            .checked_add(bytes_in_resource as usize)
            .ok_or("ICO image range overflow")?;
        if (image_offset as usize) < directory_end || image_end > icon.len() {
            return Err(format!("icon.ico image {} points outside the file", index + 1));
        }
        let resource_id = (index + 1) as u16;
        append_resource(&mut output, 3, resource_id, &icon[image_offset as usize..image_end], 0x0409);

        group_icon.extend_from_slice(&icon[entry..entry + 12]);
        group_icon.extend_from_slice(&resource_id.to_le_bytes());
    }

    append_resource(&mut output, 14, 101, &group_icon, 0x0409);
    append_resource(&mut output, 24, 1, manifest, 0x0409);
    Ok(output)
}

fn append_resource(output: &mut Vec<u8>, resource_type: u16, resource_id: u16, data: &[u8], language: u16) {
    let header_size = 32u32;
    output.extend_from_slice(&(data.len() as u32).to_le_bytes());
    output.extend_from_slice(&header_size.to_le_bytes());
    append_ordinal(output, resource_type);
    append_ordinal(output, resource_id);
    output.extend_from_slice(&0u32.to_le_bytes()); // DataVersion
    output.extend_from_slice(&0x1030u16.to_le_bytes()); // MemoryFlags
    output.extend_from_slice(&language.to_le_bytes());
    output.extend_from_slice(&0u32.to_le_bytes()); // Version
    output.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    output.extend_from_slice(data);
    align_to_dword(output);
}

fn append_ordinal(output: &mut Vec<u8>, value: u16) {
    output.extend_from_slice(&0xffffu16.to_le_bytes());
    output.extend_from_slice(&value.to_le_bytes());
}

fn align_to_dword(bytes: &mut Vec<u8>) {
    while bytes.len() % 4 != 0 {
        bytes.push(0);
    }
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16, String> {
    let value = bytes.get(offset..offset + 2).ok_or("truncated ICO field")?;
    Ok(u16::from_le_bytes([value[0], value[1]]))
}

fn read_u32(bytes: &[u8], offset: usize) -> Result<u32, String> {
    let value = bytes.get(offset..offset + 4).ok_or("truncated ICO field")?;
    Ok(u32::from_le_bytes([value[0], value[1], value[2], value[3]]))
}
