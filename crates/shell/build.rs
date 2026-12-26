//! Gives the program its icon, its manifest and what Explorer says about it.
use std::path::{Path, PathBuf};

fn main() {
    println!("cargo:rerun-if-changed=res");
    let mut r = winresource::WindowsResource::new();
    r.set_icon("res/smooth.ico")
        .set_manifest_file("res/smooth.manifest")
        .set("ProductName", "Monolith Desktop")
        .set("FileDescription", "Monolith Desktop")
        .set("LegalCopyright", "Smooth contributors, GPL-3.0");
    if let Err(e) = r.compile() {
        // Fallback for GNU/LLD toolchains without windres or rc.exe: emit a PE/COFF .rsrc object directly.
        match embed_coff_resources() {
            Ok(obj) => println!("cargo:rustc-link-arg-bin=monolith={}", obj.display()),
            Err(fb) => println!("cargo:warning=no icon: {e} (fallback failed: {fb})"),
        }
    }
}

type ResourceGroup = (u32, Vec<(u32, Vec<u8>)>);

fn embed_coff_resources() -> Result<PathBuf, String> {
    let target_os = std::env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    let target_arch = std::env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    if target_os != "windows" || target_arch != "x86_64" {
        return Err(format!("unsupported target {target_arch}-{target_os}"));
    }
    let ico = std::fs::read("res/smooth.ico").map_err(|e| format!("read smooth.ico: {e}"))?;
    let manifest = std::fs::read("res/smooth.manifest").map_err(|e| format!("read smooth.manifest: {e}"))?;
    let (icons, group) = parse_ico(&ico)?;

    // Resource types MUST be sorted in ascending numeric ID order:
    // 3 = RT_ICON, 14 = RT_GROUP_ICON, 24 = RT_MANIFEST.
    let mut types: Vec<ResourceGroup> = vec![(3, icons.into_iter().enumerate().map(|(i, b)| (i as u32 + 1, b)).collect()), (14, vec![(1, group)]), (24, vec![(1, manifest)])];
    types.sort_by_key(|(ty, _)| *ty);

    let (rsrc, relocs) = build_rsrc_section(&types);
    let obj_bytes = build_x64_coff_rsrc(&rsrc, &relocs);
    let out_dir = PathBuf::from(std::env::var("OUT_DIR").map_err(|e| e.to_string())?);
    let out_path = Path::new(&out_dir).join("smooth_res.o");
    std::fs::write(&out_path, obj_bytes).map_err(|e| format!("write smooth_res.o: {e}"))?;
    Ok(out_path)
}

fn parse_ico(ico: &[u8]) -> Result<(Vec<Vec<u8>>, Vec<u8>), String> {
    if ico.len() < 6 {
        return Err("ico too short".into());
    }
    let reserved = u16::from_le_bytes([ico[0], ico[1]]);
    let ty = u16::from_le_bytes([ico[2], ico[3]]);
    let count = u16::from_le_bytes([ico[4], ico[5]]) as usize;
    if reserved != 0 || ty != 1 || count == 0 || ico.len() < 6 + count * 16 {
        return Err("invalid ico header".into());
    }
    let mut icons = Vec::with_capacity(count);
    let mut group = Vec::with_capacity(6 + count * 14);
    group.extend_from_slice(&ico[0..6]);
    for i in 0..count {
        let entry = &ico[6 + i * 16..6 + (i + 1) * 16];
        let size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let offset = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        let end = offset.checked_add(size).ok_or("ico offset overflow")?;
        if end > ico.len() {
            return Err(format!("ico image {i} out of bounds"));
        }
        icons.push(ico[offset..end].to_vec());
        // GRPICONDIRENTRY: first 12 bytes of ICONDIRENTRY + 16-bit RT_ICON resource ID.
        group.extend_from_slice(&entry[0..12]);
        group.extend_from_slice(&((i + 1) as u16).to_le_bytes());
    }
    Ok((icons, group))
}

fn push_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    buf.extend_from_slice(&id_entries.to_le_bytes());
}

fn build_rsrc_section(types: &[ResourceGroup]) -> (Vec<u8>, Vec<u32>) {
    const DIR_BIT: u32 = 0x8000_0000;
    const LANG_EN_US: u32 = 0x0409;

    // Pre-calculate exact offsets for:
    // 1. Root directory (type level)
    // 2. Name/ID directories (one per type)
    // 3. Language directories (one per leaf)
    // 4. IMAGE_RESOURCE_DATA_ENTRY table (one per leaf)
    // 5. Raw resource payload blobs (4-byte aligned)
    let root_size = 16 + types.len() * 8;
    let mut name_dir_offsets = Vec::with_capacity(types.len());
    let mut cursor = root_size;
    for (_, items) in types {
        name_dir_offsets.push(cursor);
        cursor += 16 + items.len() * 8;
    }

    let mut lang_dir_offsets = Vec::new();
    for (_, items) in types {
        for _ in items {
            lang_dir_offsets.push(cursor);
            cursor += 16 + 8; // 1 language entry each
        }
    }

    let leaf_count = lang_dir_offsets.len();
    let data_entries_offset = cursor;
    cursor += leaf_count * 16;

    let mut payload_offsets = Vec::with_capacity(leaf_count);
    for (_, items) in types {
        for (_, data) in items {
            while !cursor.is_multiple_of(4) {
                cursor += 1;
            }
            payload_offsets.push(cursor);
            cursor += data.len();
        }
    }
    while !cursor.is_multiple_of(4) {
        cursor += 1;
    }

    let mut rsrc = Vec::with_capacity(cursor);
    let mut relocs = Vec::with_capacity(leaf_count);

    // 1. Root directory
    push_dir_header(&mut rsrc, types.len() as u16);
    for ((ty, _), &off) in types.iter().zip(&name_dir_offsets) {
        rsrc.extend_from_slice(&ty.to_le_bytes());
        rsrc.extend_from_slice(&(DIR_BIT | off as u32).to_le_bytes());
    }

    // 2. Name/ID directories
    let mut leaf_idx = 0;
    for (_, items) in types {
        push_dir_header(&mut rsrc, items.len() as u16);
        for (id, _) in items {
            rsrc.extend_from_slice(&id.to_le_bytes());
            rsrc.extend_from_slice(&(DIR_BIT | lang_dir_offsets[leaf_idx] as u32).to_le_bytes());
            leaf_idx += 1;
        }
    }

    // 3. Language directories
    for i in 0..leaf_count {
        push_dir_header(&mut rsrc, 1);
        rsrc.extend_from_slice(&LANG_EN_US.to_le_bytes());
        let entry_off = (data_entries_offset + i * 16) as u32;
        rsrc.extend_from_slice(&entry_off.to_le_bytes());
    }

    // 4. Data entries (with IMAGE_REL_AMD64_ADDR32NB relocations on OffsetToData)
    let mut i = 0;
    for (_, items) in types {
        for (_, data) in items {
            let field_off = rsrc.len() as u32;
            relocs.push(field_off);
            rsrc.extend_from_slice(&(payload_offsets[i] as u32).to_le_bytes());
            rsrc.extend_from_slice(&(data.len() as u32).to_le_bytes());
            rsrc.extend_from_slice(&0u32.to_le_bytes()); // CodePage
            rsrc.extend_from_slice(&0u32.to_le_bytes()); // Reserved
            i += 1;
        }
    }

    // 5. Raw payloads
    for (_, items) in types {
        for (_, data) in items {
            while !rsrc.len().is_multiple_of(4) {
                rsrc.push(0);
            }
            rsrc.extend_from_slice(data);
        }
    }
    while !rsrc.len().is_multiple_of(4) {
        rsrc.push(0);
    }

    (rsrc, relocs)
}

fn build_x64_coff_rsrc(rsrc: &[u8], relocs: &[u32]) -> Vec<u8> {
    const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
    const IMAGE_SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
    const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
    const IMAGE_REL_AMD64_ADDR32NB: u16 = 3;
    const IMAGE_SYM_CLASS_STATIC: u8 = 3;

    let raw_off = 20u32 + 40u32;
    let reloc_off = raw_off + rsrc.len() as u32;
    let sym_off = reloc_off + (relocs.len() as u32) * 10;

    let mut obj = Vec::with_capacity(sym_off as usize + 18 + 4);

    // COFF File Header (20 bytes)
    obj.extend_from_slice(&IMAGE_FILE_MACHINE_AMD64.to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&sym_off.to_le_bytes()); // PointerToSymbolTable
    obj.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // Section Header ".rsrc" (40 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&(rsrc.len() as u32).to_le_bytes()); // SizeOfRawData
    obj.extend_from_slice(&raw_off.to_le_bytes()); // PointerToRawData
    obj.extend_from_slice(&reloc_off.to_le_bytes()); // PointerToRelocations
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&(relocs.len() as u16).to_le_bytes()); // NumberOfRelocations
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&(IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ).to_le_bytes());

    // Raw .rsrc section data
    obj.extend_from_slice(rsrc);

    // Relocations (10 bytes each)
    for &va in relocs {
        obj.extend_from_slice(&va.to_le_bytes());
        obj.extend_from_slice(&0u32.to_le_bytes()); // SymbolTableIndex (.rsrc)
        obj.extend_from_slice(&IMAGE_REL_AMD64_ADDR32NB.to_le_bytes());
    }

    // Symbol Table: 1 section symbol ".rsrc" (18 bytes)
    obj.extend_from_slice(b".rsrc\0\0\0");
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(IMAGE_SYM_CLASS_STATIC);
    obj.push(0); // NumberOfAuxSymbols

    // Empty String Table (4 bytes)
    obj.extend_from_slice(&4u32.to_le_bytes());

    obj
}
