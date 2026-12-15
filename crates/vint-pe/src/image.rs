use object::LittleEndian as LE;
use object::Object;
use object::pe::{self, ImageNtHeaders64};
use object::read::pe::{
    ExportTarget, ImageNtHeaders, ImageOptionalHeader, Import, ImportTable, ImportThunkList,
    PeFile64,
};

use crate::layout::{self, dir};
use crate::{MACHINE_AMD64, PeError};

/// Everything we need to know about a PE32+ image, extracted in one pass.
#[derive(Debug, Clone)]
pub struct ImageInfo {
    pub machine: u16,
    /// `IMAGE_FILE_HEADER::Characteristics`.
    pub characteristics: u16,
    pub timestamp: u32,
    pub subsystem: u16,
    /// `IMAGE_OPTIONAL_HEADER64::DllCharacteristics`.
    pub dll_characteristics: u16,
    pub image_base: u64,
    pub size_of_image: u32,
    pub entry_rva: u32,
    pub stack_reserve: u64,
    pub stack_commit: u64,
    pub sections: Vec<SectionInfo>,
    pub imports: Vec<ImportModule>,
    pub delay_imports: Vec<ImportModule>,
    /// In ordinal order, with a separate entry for each alias.
    pub exports: Vec<ExportInfo>,
    pub tls: Option<TlsInfo>,
    pub has_relocations: bool,
    pub has_exception_table: bool,
    pub has_load_config: bool,
    pub codeview: Option<CodeViewInfo>,
}

#[derive(Debug, Clone)]
pub struct SectionInfo {
    pub name: String,
    pub rva: u32,
    pub virtual_size: u32,
    pub file_offset: u32,
    pub file_size: u32,
    pub characteristics: u32,
}

impl SectionInfo {
    fn parse(
        header: &pe::ImageSectionHeader,
        image_size: u32,
        file_len: usize,
    ) -> Result<Self, PeError> {
        let section = Self {
            name: utf8(header.raw_name()),
            rva: header.virtual_address.get(LE),
            virtual_size: header.virtual_size.get(LE),
            file_offset: header.pointer_to_raw_data.get(LE),
            file_size: header.size_of_raw_data.get(LE),
            characteristics: header.characteristics.get(LE).0,
        };
        if section
            .rva
            .checked_add(section.mapped_size())
            .is_none_or(|end| end > image_size)
        {
            return Err(PeError::Malformed(format!(
                "section {} outside the image",
                section.name
            )));
        }
        // Validate the bytes an RVA can reach. A zero-filled section needs
        // no file data, and trailing file-alignment padding is never mapped.
        let backed = section.backed_size();
        if backed != 0
            && section
                .file_offset
                .checked_add(backed)
                .is_none_or(|end| end as usize > file_len)
        {
            return Err(PeError::Malformed(format!(
                "section {} outside the file",
                section.name
            )));
        }
        Ok(section)
    }

    fn mapped_size(&self) -> u32 {
        match self.virtual_size {
            0 => self.file_size,
            size => size,
        }
    }

    fn backed_size(&self) -> u32 {
        self.mapped_size().min(self.file_size)
    }
}

/// One imported DLL and the functions taken from it.
#[derive(Debug, Clone)]
pub struct ImportModule {
    /// DLL name exactly as written in the image (case preserved).
    pub dll: String,
    pub entries: Vec<ImportEntry>,
}

#[derive(Debug, Clone)]
pub struct ImportEntry {
    pub symbol: ImportSymbol,
    /// RVA of the 8-byte IAT slot the loader must fill in.
    pub iat_slot_rva: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum ImportSymbol {
    Name { hint: u16, name: String },
    Ordinal(u16),
}

impl std::fmt::Display for ImportSymbol {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ImportSymbol::Name { name, .. } => f.write_str(name),
            ImportSymbol::Ordinal(o) => write!(f, "#{o}"),
        }
    }
}

#[derive(Debug, Clone)]
pub struct ExportInfo {
    pub name: Option<String>,
    pub ordinal: u16,
    /// `None` for forwarded exports.
    pub rva: Option<u32>,
    /// `"dll.name"` or `"dll.#ordinal"` for forwarded exports.
    pub forward: Option<String>,
}

#[derive(Debug, Clone)]
pub struct TlsInfo {
    /// RVA of `IMAGE_TLS_DIRECTORY64`.
    pub directory_rva: u32,
    /// VA (at the preferred base) of the callback array, 0 if none.
    pub callbacks_va: u64,
    /// Callback RVAs, in call order.
    pub callback_rvas: Vec<u32>,
}

/// CodeView (RSDS) record: identifies the exact build that produced an image.
#[derive(Debug, Clone)]
pub struct CodeViewInfo {
    pub pdb_path: String,
    pub guid: [u8; 16],
    pub age: u32,
}

impl CodeViewInfo {
    /// The key symbol servers use: GUID (Windows byte order) + age.
    pub fn symbol_key(&self) -> String {
        let g = &self.guid;
        let d1 = u32::from_le_bytes([g[0], g[1], g[2], g[3]]);
        let d2 = u16::from_le_bytes([g[4], g[5]]);
        let d3 = u16::from_le_bytes([g[6], g[7]]);
        // The last eight GUID bytes stay in file order.
        let tail = u64::from_be_bytes(g[8..].try_into().unwrap());
        format!("{d1:08X}{d2:04X}{d3:04X}{tail:016X}{:X}", self.age)
    }
}

/// Upper bound on TLS callbacks we are willing to walk (defends against garbage).
const MAX_TLS_CALLBACKS: usize = 1024;

impl ImageInfo {
    /// Parses a complete PE32+ x86-64 image from its file bytes.
    pub fn parse(data: &[u8]) -> Result<Self, PeError> {
        let kind = object::FileKind::parse(data)?;
        if kind != object::FileKind::Pe64 {
            return Err(PeError::Unsupported(format!(
                "expected PE32+, found {kind:?}"
            )));
        }
        let file = PeFile64::parse(data)?;
        let nt = file.nt_headers();
        let fh = nt.file_header();
        let opt = nt.optional_header();

        let machine = fh.machine.get(LE).0;
        if machine != MACHINE_AMD64 {
            return Err(PeError::Unsupported(format!(
                "machine 0x{machine:04x} is not AMD64"
            )));
        }

        let size_of_image = opt.size_of_image();
        let entry_rva = opt.address_of_entry_point();
        if entry_rva >= size_of_image {
            return Err(PeError::Malformed(format!(
                "entry RVA {entry_rva:#x} outside the image"
            )));
        }
        let sections = file
            .section_table()
            .iter()
            .map(|s| SectionInfo::parse(s, size_of_image, data.len()))
            .collect::<Result<Vec<_>, _>>()?;

        // object already excludes directories with a zero RVA.
        let dir_present = |index: usize| {
            file.data_directory(index)
                .is_some_and(|d| d.size.get(LE) != 0)
        };

        let imports = match file.import_table()? {
            Some(table) => parse_imports(&table, size_of_image)?,
            None => Vec::new(),
        };
        let delay_imports = parse_delay_imports(&file, size_of_image)?;
        let exports = parse_exports(&file)?;
        let tls = parse_tls(&file, data)?;
        let codeview = file.pdb_info()?.map(|cv| CodeViewInfo {
            pdb_path: utf8(cv.path()),
            guid: cv.guid(),
            age: cv.age(),
        });

        Ok(ImageInfo {
            machine,
            characteristics: fh.characteristics.get(LE).0,
            timestamp: fh.time_date_stamp.get(LE),
            subsystem: opt.subsystem().0,
            dll_characteristics: opt.dll_characteristics().0,
            image_base: opt.image_base(),
            size_of_image,
            entry_rva,
            stack_reserve: opt.size_of_stack_reserve(),
            stack_commit: opt.size_of_stack_commit(),
            sections,
            imports,
            delay_imports,
            exports,
            tls,
            has_relocations: dir_present(dir::BASERELOC)
                && !has_flag(
                    fh.characteristics.get(LE).0,
                    layout::file_flags::RELOCS_STRIPPED,
                ),
            has_exception_table: dir_present(dir::EXCEPTION),
            has_load_config: dir_present(dir::LOAD_CONFIG),
            codeview,
        })
    }

    pub fn is_dll(&self) -> bool {
        has_flag(self.characteristics, layout::file_flags::DLL)
    }

    /// Maps an RVA to an offset in the file, if it is backed by file data.
    pub fn rva_to_file_offset(&self, rva: u32) -> Option<u32> {
        self.sections.iter().find_map(|s| {
            let delta = rva.checked_sub(s.rva)?;
            (delta < s.backed_size()).then(|| s.file_offset.checked_add(delta))?
        })
    }

    pub fn import_count(&self) -> usize {
        self.imports.iter().map(|m| m.entries.len()).sum()
    }

    pub fn subsystem_name(&self) -> &'static str {
        use layout::subsystem::*;
        match self.subsystem {
            WINDOWS_GUI => "windows-gui",
            WINDOWS_CUI => "windows-cui",
            XBOX => "xbox",
            XBOX_CODE_CATALOG => "xbox-code-catalog",
            _ => "other",
        }
    }
}

fn has_flag(value: u16, flag: u16) -> bool {
    value & flag != 0
}

fn utf8(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn convert_import(import: Import<'_>) -> ImportSymbol {
    match import {
        Import::Ordinal(o) => ImportSymbol::Ordinal(o),
        Import::Name(hint, name) => ImportSymbol::Name {
            hint,
            name: utf8(name),
        },
    }
}

fn parse_imports(
    table: &ImportTable<'_>,
    size_of_image: u32,
) -> Result<Vec<ImportModule>, PeError> {
    let mut modules = Vec::new();
    let mut descriptors = table.descriptors()?;
    while let Some(desc) = descriptors.next()? {
        let iat_rva = desc.first_thunk.get(LE);
        // Prefer the unbound name table; fall back to the IAT for old linkers.
        let int_rva = match desc.original_first_thunk.get(LE) {
            0 => iat_rva,
            rva => rva,
        };
        modules.push(ImportModule {
            dll: utf8(table.name(desc.name.get(LE))?),
            entries: entries(table.thunks(int_rva)?, iat_rva, size_of_image, |t| {
                table.import::<ImageNtHeaders64>(t)
            })?,
        });
    }
    Ok(modules)
}

fn parse_delay_imports(
    file: &PeFile64<'_>,
    size_of_image: u32,
) -> Result<Vec<ImportModule>, PeError> {
    let Some(table) = file.delay_load_import_table()? else {
        return Ok(Vec::new());
    };
    let mut modules = Vec::new();
    let mut descriptors = table.descriptors()?;
    while let Some(desc) = descriptors.next()? {
        modules.push(ImportModule {
            dll: utf8(table.name(desc.dll_name_rva.get(LE))?),
            entries: entries(
                table.thunks(desc.import_name_table_rva.get(LE))?,
                desc.import_address_table_rva.get(LE),
                size_of_image,
                |t| table.import::<ImageNtHeaders64>(t),
            )?,
        });
    }
    Ok(modules)
}

/// Pairs each name-table entry with its IAT slot. The IAT RVA is not checked
/// by `object`, so every slot is checked to lie inside the image here.
fn entries<'data>(
    mut thunks: ImportThunkList<'data>,
    iat_rva: u32,
    size_of_image: u32,
    import: impl Fn(pe::ImageThunkData64) -> object::read::Result<Import<'data>>,
) -> Result<Vec<ImportEntry>, PeError> {
    if iat_rva == 0 {
        return Err(PeError::Malformed("missing import address table".into()));
    }
    let mut entries = Vec::new();
    let mut iat_slot_rva = iat_rva;
    while let Some(thunk) = thunks.next::<ImageNtHeaders64>()? {
        let end = iat_slot_rva
            .checked_add(8)
            .filter(|&end| end <= size_of_image)
            .ok_or_else(|| {
                PeError::Malformed(format!("IAT at {iat_rva:#x} runs outside the image"))
            })?;
        entries.push(ImportEntry {
            symbol: convert_import(import(thunk)?),
            iat_slot_rva,
        });
        iat_slot_rva = end;
    }
    Ok(entries)
}

fn parse_exports(file: &PeFile64<'_>) -> Result<Vec<ExportInfo>, PeError> {
    let Some(table) = file.export_table()? else {
        return Ok(Vec::new());
    };
    // Keep the address indices intact until all names have been assigned.
    // ExportTable::exports() retains only the last name for each ordinal.
    let mut exports = Vec::with_capacity(table.addresses().len());
    for (_, ordinal, address) in table.address_iter() {
        let (rva, forward) = match table.target_from_address(address)? {
            ExportTarget::Address(rva) => (Some(rva), None),
            ExportTarget::ForwardByName(dll, name) => (
                None,
                Some(format!(
                    "{}.{}",
                    String::from_utf8_lossy(dll),
                    String::from_utf8_lossy(name)
                )),
            ),
            ExportTarget::ForwardByOrdinal(dll, ordinal) => (
                None,
                Some(format!("{}.#{}", String::from_utf8_lossy(dll), ordinal)),
            ),
        };
        exports.push(ExportInfo {
            name: None,
            ordinal: ordinal.0,
            rva,
            forward,
        });
    }
    for (pointer, index) in table.name_iter() {
        // Validate against the original table, even after appending aliases.
        let ordinal = table.ordinal_from_index(index)?.0;
        let export = &mut exports[usize::from(index.0)];
        let name = Some(utf8(table.name_from_pointer(pointer)?));
        if export.name.is_none() {
            export.name = name;
        } else {
            let alias = ExportInfo {
                name,
                ordinal,
                rva: export.rva,
                forward: export.forward.clone(),
            };
            exports.push(alias);
        }
    }
    if exports.len() > table.addresses().len() {
        exports.sort_by_key(|export| export.ordinal);
    }
    // Address zero denotes a gap in the ordinals.
    exports.retain(|export| export.rva != Some(0));
    Ok(exports)
}

fn parse_tls(file: &PeFile64<'_>, data: &[u8]) -> Result<Option<TlsInfo>, PeError> {
    let Some(dd) = file.data_directory(pe::IMAGE_DIRECTORY_ENTRY_TLS) else {
        return Ok(None);
    };
    let sections = file.section_table();
    let (tls, _) = object::pod::from_bytes::<pe::ImageTlsDirectory64>(dd.data(data, &sections)?)
        .map_err(|_| PeError::Malformed("truncated TLS directory".into()))?;
    let callbacks_va = tls.address_of_call_backs.get(LE);
    let opt = file.nt_headers().optional_header();
    let va_to_rva = |va: u64| {
        va.checked_sub(opt.image_base())
            .filter(|&rva| rva < u64::from(opt.size_of_image()))
            .map(|rva| rva as u32)
            .ok_or_else(|| PeError::Malformed(format!("TLS VA {va:#x} outside the image")))
    };

    let mut callback_rvas = Vec::new();
    if callbacks_va != 0 {
        let array_rva = va_to_rva(callbacks_va)?;
        let section = sections
            .iter()
            .find(|s| s.contains_rva(array_rva))
            .ok_or_else(|| PeError::Malformed("TLS callback array outside of sections".into()))?;
        let (start, size) = section.pe_address_range();
        let offset = (array_rva - start) as usize;
        let array = section.pe_data(data)?.get(offset..).unwrap_or_default();
        // Finish any partial slot with the section's zero fill. The next
        // slot is then all zero. Neither counts unless fully mapped.
        let (words, tail) = array.as_chunks::<8>();
        let mut last = [0; 8];
        last[..tail.len()].copy_from_slice(tail);
        let mut slots = words
            .iter()
            .copied()
            .chain([last, [0; 8]])
            .take((size as usize - offset) / 8);
        loop {
            let word = slots
                .next()
                .ok_or_else(|| PeError::Malformed("unterminated TLS callback array".into()))?;
            let va = u64::from_le_bytes(word);
            if va == 0 {
                break;
            }
            if callback_rvas.len() == MAX_TLS_CALLBACKS {
                return Err(PeError::Malformed("too many TLS callbacks".into()));
            }
            callback_rvas.push(va_to_rva(va)?);
        }
    }
    Ok(Some(TlsInfo {
        directory_rva: dd.virtual_address.get(LE),
        callbacks_va,
        callback_rvas,
    }))
}
