//! Folders of font files, indexed by name when a family is first asked for.

use super::{GENERATION, add, normalise};
use crate::text::system::file_bytes;
use alloc::string::{String, ToString};
use alloc::vec::Vec;
use aurea_font::table::name::{FAMILY, FULL, Name, POSTSCRIPT, TYPOGRAPHIC_FAMILY};
use aurea_foundation::sync::{Mutex, PoisonError};
use aurea_foundation::{AureaError, AureaResult};
use core::sync::atomic::{AtomicBool, Ordering};
use std::fs::{File, read_dir};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};

/// Names a `name` table that big is not worth reading.
const MAX_NAME_TABLE: u32 = 1 << 20;
/// Faces of a collection and tables of a face to look at.
const MAX_COUNT: usize = 512;

static FOLDERS: Mutex<Vec<Folder>> = Mutex::new(Vec::new());
static ANY: AtomicBool = AtomicBool::new(false);

/// See [`register_folder`].
#[deprecated(since = "0.2.0", note = "use `fonts::register_folder`")]
pub fn add_folder(path: impl AsRef<Path>) -> AureaResult<()> {
    register_folder(path)
}

/// Lets [`Font::new`](crate::types::Font::new) find the fonts in `path` by family name. The folder
/// is not read yet: the first request no registered font answers lists its files, and reads only
/// each file's header and `name` table, to know what it is called. A file is registered, whole,
/// when one of its names (family, legacy family, full or PostScript name, in any language) is
/// asked for; the rest stay on disk. Only the folder's own `.ttf`, `.otf`, `.ttc` and `.otc`
/// files count, not its subfolders. Fonts registered with [`register`](super::register) answer
/// first, then these, then the system's. From any thread; costs nothing until a family is missing.
///
/// ```no_run
/// use aurea_render::{Font, text::fonts};
///
/// fonts::register_folder("C:/Program Files (x86)/Hnc/Office 2018/HOffice100/Shared/TTF/Hwp")?;
/// let font = Font::new("함초롬바탕", 14.0);
/// # Ok::<(), aurea_foundation::AureaError>(())
/// ```
///
/// # Errors
///
/// [`AureaError::FileNotFound`] when `path` is not a folder.
pub fn register_folder(path: impl AsRef<Path>) -> AureaResult<()> {
    let path = path.as_ref();
    if !path.is_dir() {
        return Err(AureaError::file_not_found(path));
    }
    let mut folders = FOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
    if !folders.iter().any(|folder| folder.path == path) {
        folders.push(Folder::new(path.to_path_buf()));
        // A family asked for before may be in it now.
        GENERATION.fetch_add(1, Ordering::Relaxed);
    }
    ANY.store(true, Ordering::Release);
    Ok(())
}

/// Registers the files of the added folders that go by the normalised `want`, and the files that
/// share a family with them; whether any were.
pub(super) fn load(want: &str) -> bool {
    if !ANY.load(Ordering::Acquire) {
        return false;
    }
    // Held while registering, so a second asker finds the font there rather than a gap.
    let mut folders = FOLDERS.lock().unwrap_or_else(PoisonError::into_inner);
    let mut any = false;
    for path in claim_family(&mut folders, want) {
        any |= file_bytes(&path).is_some_and(|bytes| add(&bytes, Some(&path)).is_ok());
    }
    any
}

/// The files of `folders` going by `want`, and those sharing a family with them: asked by one
/// weight's full name, a family comes whole.
fn claim_family(folders: &mut [Folder], want: &str) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut asked = alloc::vec![want.to_string()];
    while let Some(name) = asked.pop() {
        for (path, families) in folders.iter_mut().flat_map(|folder| folder.claim(&name)) {
            files.push(path);
            asked.extend(families);
        }
    }
    files
}

struct Indexed {
    path: PathBuf,
    /// Normalised names of every face in the file, sorted.
    names: Vec<String>,
    /// Normalised family names (typographic and legacy), sorted.
    families: Vec<String>,
    taken: bool,
}

struct Folder {
    path: PathBuf,
    files: Option<Vec<Indexed>>,
}

impl Folder {
    fn new(path: PathBuf) -> Self {
        Self { path, files: None }
    }

    /// The files going by `want` not handed out before, with their families, listing the folder
    /// the first time.
    fn claim(&mut self, want: &str) -> Vec<(PathBuf, Vec<String>)> {
        let path = &self.path;
        let files = self.files.get_or_insert_with(|| index(path));
        files
            .iter_mut()
            .filter(|file| {
                !file.taken
                    && file
                        .names
                        .binary_search_by(|n| n.as_str().cmp(want))
                        .is_ok()
            })
            .map(|file| {
                file.taken = true;
                (file.path.clone(), file.families.clone())
            })
            .collect()
    }
}

fn index(folder: &Path) -> Vec<Indexed> {
    let Ok(entries) = read_dir(folder) else {
        return Vec::new();
    };
    let mut paths: Vec<PathBuf> = entries
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            path.extension()
                .and_then(|ext| ext.to_str())
                .is_some_and(|ext| {
                    ["ttf", "otf", "ttc", "otc"]
                        .iter()
                        .any(|want| ext.eq_ignore_ascii_case(want))
                })
        })
        .collect();
    paths.sort();
    paths
        .into_iter()
        .filter_map(|path| {
            let (names, families) = names_of(&path)?;
            Some(Indexed {
                path,
                names,
                families,
                taken: false,
            })
        })
        .collect()
}

fn u16_at(bytes: &[u8], at: usize) -> Option<usize> {
    Some(usize::from(u16::from_be_bytes(
        bytes.get(at..at + 2)?.try_into().ok()?,
    )))
}

fn u32_at(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_at(file: &mut File, at: u64, len: usize) -> Option<Vec<u8>> {
    let mut bytes = alloc::vec![0; len];
    file.seek(SeekFrom::Start(at)).ok()?;
    file.read_exact(&mut bytes).ok()?;
    Some(bytes)
}

/// Where each face of a font file starts: 0, or the offsets of a collection.
fn faces_of(file: &mut File) -> Option<Vec<u64>> {
    let head = read_at(file, 0, 12)?;
    if !head.starts_with(b"ttcf") {
        return Some(alloc::vec![0]);
    }
    let count = usize::try_from(u32_at(&head, 8)?).ok()?.min(MAX_COUNT);
    let offsets = read_at(file, 12, count * 4)?;
    Some(
        (0..count)
            .filter_map(|i| u32_at(&offsets, i * 4))
            .map(u64::from)
            .collect(),
    )
}

/// The file offset and length of the `name` table of the face at `face`.
fn name_table_of(file: &mut File, face: u64) -> Option<(u32, u32)> {
    let head = read_at(file, face, 12)?;
    let count = u16_at(&head, 4)?.min(MAX_COUNT);
    let directory = read_at(file, face + 12, count * 16)?;
    let record = directory
        .as_chunks::<16>()
        .0
        .iter()
        .find(|record| record.starts_with(b"name"))?;
    Some((u32_at(record, 8)?, u32_at(record, 12)?))
}

/// The sorted normalised names of every face in a font file, and the family names among them,
/// from its table directories and `name` tables alone. `None` for a file that is no font.
fn names_of(path: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let mut file = File::open(path).ok()?;
    let mut names = Vec::new();
    let mut families = Vec::new();
    // Faces of a collection often share one table.
    let mut seen = Vec::new();
    for face in faces_of(&mut file)? {
        let Some((offset, len)) = name_table_of(&mut file, face) else {
            continue;
        };
        if len > MAX_NAME_TABLE || seen.contains(&offset) {
            continue;
        }
        seen.push(offset);
        let table = read_at(&mut file, u64::from(offset), usize::try_from(len).ok()?)?;
        let table = Name::from_table(&table)?;
        let read = |ids: &[u16]| -> Vec<String> {
            ids.iter()
                .copied()
                .flat_map(|id| table.strings(id))
                .map(|name| normalise(&name.to_string()))
                .collect()
        };
        families.extend(read(&[TYPOGRAPHIC_FAMILY, FAMILY]));
        names.extend(read(&[TYPOGRAPHIC_FAMILY, FAMILY, FULL, POSTSCRIPT]));
    }
    for list in [&mut names, &mut families] {
        list.sort_unstable();
        list.dedup();
    }
    (!names.is_empty()).then_some((names, families))
}

#[cfg(test)]
mod tests {
    use super::{Folder, claim_family, names_of};
    use crate::text::fonts::{generation, normalise};
    use std::env::temp_dir;
    use std::fs::{create_dir_all, remove_dir_all, write};
    use std::process::id;

    const TUFFY: &[u8] = include_bytes!("../../../fonts/Tuffy.ttf");

    /// A font file holding only a `name` table of `(language, id, string)` records.
    fn named(records: &[(u16, u16, &str)]) -> Vec<u8> {
        let count = u16::try_from(records.len()).expect("few");
        let mut table = Vec::new();
        for value in [0, count, 6 + 12 * count] {
            table.extend(value.to_be_bytes());
        }
        let mut strings = Vec::new();
        for &(language, id, text) in records {
            let utf16: Vec<u8> = text.encode_utf16().flat_map(u16::to_be_bytes).collect();
            for value in [3, 1, language, id] {
                table.extend(value.to_be_bytes());
            }
            for value in [utf16.len(), strings.len()] {
                table.extend(u16::try_from(value).expect("short").to_be_bytes());
            }
            strings.extend(utf16);
        }
        table.extend(strings);
        let mut font = Vec::new();
        font.extend(0x0001_0000u32.to_be_bytes());
        font.extend([0, 1, 0, 0, 0, 0, 0, 0]);
        font.extend(*b"name");
        font.extend(0u32.to_be_bytes());
        font.extend(28u32.to_be_bytes());
        font.extend(u32::try_from(table.len()).expect("short").to_be_bytes());
        font.extend(table);
        font
    }

    #[test]
    fn a_folder_finds_a_family_by_either_name_and_hands_a_file_out_once() {
        let dir = temp_dir().join(format!("aurea_folder_{}", id()));
        create_dir_all(&dir).expect("dir");
        let batang = named(&[(0x409, 1, "HCR Batang"), (0x412, 1, "함초롬바탕")]);
        write(dir.join("batang.ttf"), batang).expect("write");
        write(dir.join("tuffy.ttf"), TUFFY).expect("write");
        write(dir.join("notes.txt"), b"x").expect("write");
        let (names, _) = names_of(&dir.join("batang.ttf")).expect("names");
        assert_eq!(names, [normalise("HCR Batang"), normalise("함초롬바탕")]);
        let mut folder = Folder::new(dir.clone());
        assert_eq!(
            folder.claim(&normalise("함초롬바탕"))[0].0,
            dir.join("batang.ttf")
        );
        assert!(folder.claim(&normalise("HCR Batang")).is_empty());
        assert_eq!(folder.claim("tuffy")[0].0, dir.join("tuffy.ttf"));
        assert!(folder.claim("arial").is_empty());
        remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_full_name_hands_out_the_whole_family() {
        let dir = temp_dir().join(format!("aurea_family_{}", id()));
        create_dir_all(&dir).expect("dir");
        for (file, full) in [
            ("a.ttf", "Report Sans Regular"),
            ("b.ttf", "Report Sans Bold"),
        ] {
            let font = named(&[(0x409, 1, "Report Sans"), (0x409, 4, full)]);
            write(dir.join(file), font).expect("write");
        }
        let other = named(&[(0x409, 1, "Other Sans"), (0x409, 4, "Other Sans Bold")]);
        write(dir.join("c.ttf"), other).expect("write");
        let mut folders = [Folder::new(dir.clone())];
        let mut files = claim_family(&mut folders, &normalise("Report Sans Bold"));
        files.sort();
        assert_eq!(files, [dir.join("a.ttf"), dir.join("b.ttf")]);
        assert!(claim_family(&mut folders, "reportsans").is_empty());
        remove_dir_all(&dir).ok();
    }

    #[test]
    fn a_new_folder_moves_the_generation() {
        let dir = temp_dir().join(format!("aurea_generation_{}", id()));
        create_dir_all(&dir).expect("dir");
        let before = generation();
        super::register_folder(&dir).expect("folder");
        assert!(generation() > before);
        remove_dir_all(&dir).ok();
    }
}
