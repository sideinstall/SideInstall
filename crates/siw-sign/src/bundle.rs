// Adapted from BariStore (MIT), src/sign/bundle.rs
// https://github.com/barismd/BariStore
//
//! An IPA: find the bundles, rewrite identifiers, embed profiles, sign
//! deepest-first, seal CodeResources, check the result, write the IPA.
//!
//! BariStore reads the IPA from a file; here it is a byte slice and the
//! signed IPA a growing `Vec`, but the shape is the same so memory stays at
//! about the two archives: only what signing changes or reads is kept
//! (Info.plists, symlinks, fat binaries, the first bytes of thin binaries);
//! every other file is hashed as it is inflated and later copied over still
//! compressed; a thin binary is inflated, signed, hashed and deflated into
//! the signed IPA in one pass, never whole in memory.

use plist::{Dictionary, Value};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, HashMap};
use std::io::{Cursor, Read, Write};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::codesign::{self, Identity, Target};
use crate::{BundleKind, Error, SignProgress};

pub type Source<'a> = ZipArchive<Cursor<&'a [u8]>>;
type Out = ZipWriter<Cursor<Vec<u8>>>;

pub fn zip_err(e: impl std::fmt::Display) -> Error {
    Error::Zip(e.to_string())
}

/// A Mach-O still to sign.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Binary {
    /// Thin: `data` holds its first bytes; it is read from the archive as it
    /// is signed. Its size.
    Thin(u64),
    /// Fat: `data` holds it whole.
    Fat,
}

struct Entry {
    data: Vec<u8>,
    /// Permission bits.
    mode: u32,
    symlink: bool,
    dir: bool,
    /// Index in the original archive while the bytes are unchanged: the
    /// entry is then copied over compressed as it was.
    raw: Option<usize>,
    binary: Option<Binary>,
    /// SHA-1 and SHA-256 of the bytes: a parent bundle seals its nested
    /// bundles' files too.
    digests: Option<(Vec<u8>, Vec<u8>)>,
    /// Written into the signed IPA already, with this signature (SuperBlob
    /// of its arm64 or first slice).
    written: bool,
    signature: Vec<u8>,
    modified: Option<DateTime>,
    /// Uncompressed size in the original (progress).
    size: u64,
}

impl Entry {
    fn new(data: Vec<u8>, mode: u32) -> Entry {
        Entry { data, mode, symlink: false, dir: false, raw: None, binary: None, digests: None, written: false,
                signature: Vec::new(), modified: None, size: 0 }
    }

    fn digests(&mut self) -> &(Vec<u8>, Vec<u8>) {
        let data = &self.data;
        self.digests.get_or_insert_with(|| (Sha1::digest(data).to_vec(), Sha256::digest(data).to_vec()))
    }
}

/// Progress over the whole job: every entry counts twice its size, once
/// read and once written (signed or copied).
pub struct Progress<'p> {
    done: u64,
    total: u64,
    last: u64,
    report: &'p mut dyn FnMut(SignProgress),
    /// What the entry in hand may still add (`begin`/`end`).
    budget: u64,
}

const REPORT_EVERY: u64 = 1 << 20;

impl<'p> Progress<'p> {
    pub fn new(total: u64, report: &'p mut dyn FnMut(SignProgress)) -> Progress<'p> {
        Progress { done: 0, total, last: 0, report, budget: 0 }
    }

    fn add(&mut self, n: u64) {
        self.done = (self.done + n).min(self.total);
        if self.done - self.last >= REPORT_EVERY || self.done == self.total {
            self.last = self.done;
            (self.report)(SignProgress { done_bytes: self.done, total_bytes: self.total });
        }
    }

    fn begin(&mut self, budget: u64) {
        self.budget = budget;
    }

    fn tick(&mut self, n: u64) {
        let n = n.min(self.budget);
        self.budget -= n;
        self.add(n);
    }

    fn end(&mut self) {
        let rest = std::mem::take(&mut self.budget);
        self.add(rest);
    }

    pub fn finish(&mut self) {
        self.done = self.total;
        self.last = self.total;
        (self.report)(SignProgress { done_bytes: self.total, total_bytes: self.total });
    }
}

#[derive(Clone, Debug)]
pub struct Bundle {
    pub dir: String, // "Payload/X.app/PlugIns/W.appex"
    pub kind: BundleKind,
    pub id: String,
    pub executable: String,
    pub info: Dictionary,
}

impl Bundle {
    pub fn depth(&self) -> usize {
        self.dir.matches('/').count()
    }
}

/// A directory name's bundle kind: apps, app extensions (both get App IDs),
/// and other code (frameworks, XPC services, loadable bundles).
pub fn bundle_kind(name: &str) -> Option<BundleKind> {
    if name.ends_with(".app") {
        Some(BundleKind::App)
    } else if name.ends_with(".appex") {
        Some(BundleKind::AppExtension)
    } else if name.ends_with(".framework") || name.ends_with(".xpc") || name.ends_with(".bundle") {
        Some(BundleKind::Other)
    } else {
        None
    }
}

/// The bundles among `paths`: directories of a bundle kind with an
/// Info.plist (`info`) naming an executable that is there. The main app is
/// Payload/X.app.
pub fn find_bundles<'s>(paths: impl Iterator<Item = &'s str> + Clone, info: &dyn Fn(&str) -> Option<Dictionary>,
                        exists: &dyn Fn(&str) -> bool) -> Result<Vec<Bundle>, Error> {
    let mut dirs: Vec<String> = Vec::new();
    let mut seen = std::collections::HashSet::new();
    for path in paths {
        let parts: Vec<&str> = path.split('/').collect();
        let mut prefix = String::new();
        for p in &parts[..parts.len().saturating_sub(1)] {
            if !prefix.is_empty() {
                prefix.push('/');
            }
            prefix.push_str(p);
            if bundle_kind(p).is_some() && seen.insert(prefix.clone()) {
                dirs.push(prefix.clone());
            }
        }
    }
    let mut out = Vec::new();
    for dir in dirs {
        if !dir.starts_with("Payload/") {
            continue;
        }
        let Some(info) = info(&format!("{dir}/Info.plist")) else { continue };
        let text = |k: &str| info.get(k).and_then(Value::as_string).unwrap_or("").to_string();
        let executable = text("CFBundleExecutable");
        if executable.is_empty() || executable.contains('/') || !exists(&format!("{dir}/{executable}")) {
            continue;
        }
        let leaf = dir.rsplit('/').next().unwrap_or("");
        let id = Some(text("CFBundleIdentifier")).filter(|s| !s.is_empty()).unwrap_or_else(|| executable.clone());
        out.push(Bundle { kind: bundle_kind(leaf).unwrap(), id, executable, dir, info });
    }
    if !out.iter().any(|b| b.kind == BundleKind::App && b.depth() == 1) {
        return Err(Error::NotAnIpa("no Payload/*.app with an Info.plist and its executable".into()));
    }
    // Main app first, then by depth (deepest last), then by path.
    out.sort_by(|a, b| (a.depth(), a.kind != BundleKind::App, &a.dir).cmp(&(b.depth(), b.kind != BundleKind::App, &b.dir)));
    Ok(out)
}

pub fn read_info(data: &[u8]) -> Option<Dictionary> {
    plist::from_bytes::<Value>(data).ok().and_then(Value::into_dictionary)
}

fn safe_path(name: &str) -> bool {
    !name.starts_with('/') && !name.split('/').any(|p| p == "..") && !name.contains('\\') && !name.contains('\0')
}

/// Whether `path` is `dir` or inside it.
pub fn within(path: &str, dir: &str) -> bool {
    path.strip_prefix(dir).is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

pub struct Ipa<'a> {
    files: BTreeMap<String, Entry>,
    order: Vec<String>,
    source: Source<'a>,
}

impl<'a> Ipa<'a> {
    /// Opens the archive; the progress total for the whole job.
    pub fn open(ipa: &'a [u8]) -> Result<(Source<'a>, u64), Error> {
        let mut zip = ZipArchive::new(Cursor::new(ipa)).map_err(|e| Error::NotAnIpa(format!("not a zip archive: {e}")))?;
        let mut total = 0u64;
        for i in 0..zip.len() {
            total = total.saturating_add(zip.by_index_raw(i).map_err(zip_err)?.size());
        }
        let total = total.saturating_mul(2);
        Ok((zip, total))
    }

    /// Reads the archive: only what signing changes or reads is kept; every
    /// other file is hashed as it is inflated. Entries inside `remove` are
    /// left out unread.
    pub fn read(mut source: Source<'a>, remove: &[String], progress: &mut Progress) -> Result<Ipa<'a>, Error> {
        let mut files = BTreeMap::new();
        let mut order = Vec::new();
        for i in 0..source.len() {
            let (name, size) = {
                let f = source.by_index_raw(i).map_err(zip_err)?;
                (f.name().map_err(zip_err)?.into_owned(), f.size())
            };
            if !safe_path(&name) {
                return Err(Error::Zip(format!("unsafe path in the IPA: {name}")));
            }
            if remove.iter().any(|r| within(name.trim_end_matches('/'), r)) {
                progress.add(2 * size);
                continue;
            }
            progress.begin(size);
            let entry = read_entry(&mut source, i, &name, progress)?;
            progress.end();
            let key = name.trim_end_matches('/').to_string();
            if files.insert(key.clone(), entry).is_none() {
                order.push(key);
            } else {
                return Err(Error::Zip(format!("{name} is in the IPA twice")));
            }
        }
        Ok(Ipa { files, order, source })
    }

    pub fn bundles(&self) -> Result<Vec<Bundle>, Error> {
        let files = &self.files;
        find_bundles(files.iter().filter(|(_, e)| !e.dir).map(|(p, _)| p.as_str()),
                     &|p| files.get(p).filter(|e| !e.dir && !e.symlink).and_then(|e| read_info(&e.data)),
                     &|p| files.get(p).is_some_and(|e| !e.dir))
    }

    fn put(&mut self, path: &str, data: Vec<u8>, mode: u32) {
        let modified = self.files.get(path).and_then(|e| e.modified);
        let size = self.files.get(path).map_or(0, |e| e.size);
        let mut entry = Entry::new(data, mode);
        entry.modified = modified;
        entry.size = size;
        if !self.files.contains_key(path) {
            self.order.push(path.to_string());
        }
        self.files.insert(path.to_string(), entry);
    }

    pub fn info_data(&self, dir: &str) -> Option<&[u8]> {
        self.files.get(&format!("{dir}/Info.plist")).map(|e| e.data.as_slice())
    }

    pub fn write_info(&mut self, dir: &str, info: &Dictionary) -> Result<(), Error> {
        let path = format!("{dir}/Info.plist");
        let binary = self.files.get(&path).is_some_and(|e| e.data.starts_with(b"bplist00"));
        let mut out = Vec::new();
        let value = Value::Dictionary(info.clone());
        if binary {
            plist::to_writer_binary(&mut out, &value).map_err(|e| Error::Plist(e.to_string()))?;
        } else {
            plist::to_writer_xml(&mut out, &value).map_err(|e| Error::Plist(e.to_string()))?;
        }
        let mode = self.files.get(&path).map_or(0o644, |e| e.mode);
        self.put(&path, out, mode);
        Ok(())
    }

    fn code_resources(&mut self, dir: &str, executable: &str) -> Result<Vec<u8>, Error> {
        let prefix = format!("{dir}/");
        let mut files = Dictionary::new();
        let mut files2 = Dictionary::new();
        let paths: Vec<String> = self.files.range(prefix.clone()..).take_while(|(p, _)| p.starts_with(&prefix))
            .map(|(p, _)| p.clone()).collect();
        for path in paths {
            let rel = &path[prefix.len()..];
            let entry = self.files.get_mut(&path).expect("listed");
            if entry.dir || rel.starts_with("_CodeSignature/") || rel == executable {
                continue;
            }
            let name = rel.rsplit('/').next().unwrap_or(rel);
            let omit_both = name == ".DS_Store" || rel.ends_with(".lproj/locversion.plist");
            let omit_v2 = rel == "Info.plist" || rel == "PkgInfo";
            // "^.*\.lproj/" (optional) unless "^Base\.lproj/" (weighs more).
            let optional = !rel.starts_with("Base.lproj/")
                && rel.split('/').rev().skip(1).any(|part| part.ends_with(".lproj"));
            if omit_both {
                continue;
            }
            if entry.symlink {
                if !omit_v2 {
                    let mut d = Dictionary::new();
                    d.insert("symlink".into(), Value::String(String::from_utf8_lossy(&entry.data).into_owned()));
                    files2.insert(rel.to_string(), Value::Dictionary(d));
                }
                continue;
            }
            if entry.binary.is_some() {
                return Err(Error::MachO(format!("{path} is sealed before it is signed")));
            }
            let (sha1, sha256) = entry.digests().clone();
            let seal = |pairs: Vec<(&str, Value)>| {
                let mut d = Dictionary::new();
                for (k, v) in pairs {
                    d.insert(k.into(), v);
                }
                if optional {
                    d.insert("optional".into(), Value::Boolean(true));
                }
                Value::Dictionary(d)
            };
            files.insert(rel.to_string(),
                         if optional { seal(vec![("hash", Value::Data(sha1.clone()))]) } else { Value::Data(sha1.clone()) });
            if !omit_v2 {
                files2.insert(rel.to_string(), seal(vec![("hash", Value::Data(sha1)), ("hash2", Value::Data(sha256))]));
            }
        }
        let rule = |pairs: &[(&str, Value)]| {
            let mut d = Dictionary::new();
            for (k, v) in pairs {
                d.insert((*k).into(), v.clone());
            }
            Value::Dictionary(d)
        };
        let t = Value::Boolean(true);
        let w = |n: f64| ("weight", Value::Real(n));
        let mut rules = Dictionary::new();
        rules.insert("^.*".into(), t.clone());
        rules.insert("^.*\\.lproj/".into(), rule(&[("optional", t.clone()), w(1000.0)]));
        rules.insert("^.*\\.lproj/locversion.plist$".into(), rule(&[("omit", t.clone()), w(1100.0)]));
        rules.insert("^Base\\.lproj/".into(), rule(&[w(1010.0)]));
        rules.insert("^version.plist$".into(), t.clone());
        let mut rules2 = Dictionary::new();
        rules2.insert(".*\\.dSYM($|/)".into(), rule(&[w(11.0)]));
        rules2.insert("^(.*/)?\\.DS_Store$".into(), rule(&[("omit", t.clone()), w(2000.0)]));
        rules2.insert("^.*".into(), t.clone());
        rules2.insert("^.*\\.lproj/".into(), rule(&[("optional", t.clone()), w(1000.0)]));
        rules2.insert("^.*\\.lproj/locversion.plist$".into(), rule(&[("omit", t.clone()), w(1100.0)]));
        rules2.insert("^Base\\.lproj/".into(), rule(&[w(1010.0)]));
        rules2.insert("^Info\\.plist$".into(), rule(&[("omit", t.clone()), w(20.0)]));
        rules2.insert("^PkgInfo$".into(), rule(&[("omit", t.clone()), w(20.0)]));
        rules2.insert("^embedded\\.provisionprofile$".into(), rule(&[w(20.0)]));
        rules2.insert("^version\\.plist$".into(), rule(&[w(20.0)]));
        let mut top = Dictionary::new();
        top.insert("files".into(), Value::Dictionary(files));
        top.insert("files2".into(), Value::Dictionary(files2));
        top.insert("rules".into(), Value::Dictionary(rules));
        top.insert("rules2".into(), Value::Dictionary(rules2));
        Ok(codesign::plist_xml(&Value::Dictionary(codesign::sorted(&top))))
    }

    /// Signs the Mach-O at `path` into `out`: a thin one straight from the
    /// archive (inflated, signed, hashed and deflated on its way), a fat one
    /// in memory. `sealed`: a parent bundle seals it, so its digests are
    /// kept.
    fn sign_entry(&mut self, out: &mut Out, path: &str, target: &Target, id: &Identity, sealed: bool,
                  progress: &mut Progress) -> Result<(), Error> {
        let err = |e: String| Error::MachO(format!("{path}: {e}"));
        let entry = self.files.get(path).ok_or_else(|| err("missing".into()))?;
        let (mode, modified, size) = (entry.mode, entry.modified, entry.size);
        progress.begin(size);
        let (signature, digests) = match entry.binary {
            None => return Err(err("not a Mach-O that can be signed".into())),
            Some(Binary::Fat) => {
                let (signed, sb) = codesign::sign_macho(&entry.data, target, id, &mut |n| progress.tick(n)).map_err(err)?;
                out.start_file(path, file_options(mode, modified, signed.len() as u64)).map_err(zip_err)?;
                out.write_all(&signed).map_err(zip_err)?;
                (sb, sealed.then(|| (Sha1::digest(&signed).to_vec(), Sha256::digest(&signed).to_vec())))
            }
            Some(Binary::Thin(len)) => {
                let index = entry.raw.ok_or_else(|| err("no longer in the archive".into()))?;
                let mut from = self.source.by_index(index).map_err(zip_err)?;
                out.start_file(path, file_options(mode, modified, len + (len >> 4) + (1 << 20))).map_err(zip_err)?;
                let mut to = Sealing { out: &mut *out, hashes: sealed.then(|| (Sha1::new(), Sha256::new())) };
                let sb = codesign::sign_thin(&mut from, len, target, id, &mut to, &mut |n| progress.tick(n))
                    .map_err(err)?;
                let digests = to.hashes.take().map(|(a, b)| (a.finalize().to_vec(), b.finalize().to_vec()));
                // What is left (an old signature) is read too: the archive's
                // checksum is checked at its end.
                std::io::copy(&mut from, &mut std::io::sink()).map_err(zip_err)?;
                (sb, digests)
            }
        };
        progress.end();
        let entry = self.files.get_mut(path).expect("the entry just signed");
        entry.raw = None;
        entry.binary = None;
        entry.data = Vec::new();
        entry.written = true;
        entry.signature = signature;
        entry.digests = digests;
        Ok(())
    }

    /// Checks the Info.plist and CodeResources slots of each main executable
    /// (both CodeDirectories) against the final bytes: a bundle edited after
    /// it was signed fails here, before an install.
    fn verify(&self, bundles: &[Bundle]) -> Result<(), Error> {
        for b in bundles {
            let main = format!("{}/{}", b.dir, b.executable);
            let entry = &self.files[&main];
            if !entry.written {
                return Err(Error::MachO(format!("{main} was not signed")));
            }
            for slot in [codesign::SLOT_CODEDIRECTORY, codesign::SLOT_ALTERNATE_CODEDIRECTORY] {
                let cd = codesign::blob_in(&entry.signature, slot)
                    .ok_or_else(|| Error::MachO(format!("{main}: no CodeDirectory")))?;
                let hash = codesign::cd_fields(cd).ok_or_else(|| Error::MachO(format!("{main}: bad CodeDirectory")))?.hash;
                for (n, file) in [(1, "Info.plist"), (3, "_CodeSignature/CodeResources")] {
                    let (Some(want), Some(e)) = (codesign::special_slot(cd, n), self.files.get(&format!("{}/{file}", b.dir)))
                        else { return Err(Error::MachO(format!("{main}: no {file} slot"))) };
                    if hash.digest(&e.data) != want {
                        return Err(Error::MachO(format!("{main}: {file} slot mismatch")));
                    }
                }
            }
        }
        Ok(())
    }

    /// Ends the signed IPA: every entry not in it yet, in the archive's
    /// order. Unchanged entries are copied over compressed as they were,
    /// new ones deflated.
    fn write(&mut self, mut out: Out, progress: &mut Progress) -> Result<Vec<u8>, Error> {
        for path in &self.order {
            let Some(entry) = self.files.get(path).filter(|e| !e.written) else { continue };
            if let Some(index) = entry.raw {
                let file = self.source.by_index_raw(index).map_err(zip_err)?;
                out.raw_copy_file(file).map_err(zip_err)?;
            } else if entry.symlink {
                let target = String::from_utf8_lossy(&entry.data).into_owned();
                out.add_symlink(path, target, file_options(0o755, entry.modified, 0)).map_err(zip_err)?;
            } else {
                out.start_file(path, file_options(entry.mode, entry.modified, entry.data.len() as u64))
                    .map_err(zip_err)?;
                out.write_all(&entry.data).map_err(zip_err)?;
            }
            progress.add(entry.size);
        }
        Ok(out.finish().map_err(zip_err)?.into_inner())
    }
}

/// How a new entry is stored: deflated at level 1 (BariStore's choice for
/// signing speed), its mode and time kept, Zip64 when it may need it.
fn file_options(mode: u32, modified: Option<DateTime>, size: u64) -> SimpleFileOptions {
    SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(1))
        .unix_permissions(mode & 0o777)
        .last_modified_time(modified.unwrap_or(DateTime::DEFAULT))
        .system(zip::System::Unix)
        .large_file(size >= 0xFFFF_0000)
}

/// What is written into the signed IPA, hashed on its way when a parent
/// bundle seals it.
struct Sealing<'w, W: Write> {
    out: &'w mut W,
    hashes: Option<(Sha1, Sha256)>,
}

impl<W: Write> Write for Sealing<'_, W> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(data)?;
        if let Some((sha1, sha256)) = &mut self.hashes {
            sha1.update(&data[..n]);
            sha256.update(&data[..n]);
        }
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

/// One entry of the archive: kept whole when signing needs its bytes, a
/// thin binary by its first bytes, else only hashed.
fn read_entry(zip: &mut Source, i: usize, name: &str, progress: &mut Progress) -> Result<Entry, Error> {
    let mut f = zip.by_index(i).map_err(zip_err)?;
    let full_mode = f.unix_mode();
    let symlink = full_mode.is_some_and(|m| m & 0o170000 == 0o120000);
    let mut entry = Entry::new(Vec::new(), full_mode.map_or(0o644, |m| m & 0o7777));
    entry.raw = Some(i);
    entry.symlink = symlink;
    entry.modified = f.last_modified();
    entry.size = f.size();
    if f.is_dir() {
        entry.dir = true;
        return Ok(entry);
    }
    let mut head = [0u8; 4];
    let got = codesign::read_full(&mut f, &mut head).map_err(zip_err)?;
    let head = &head[..got];
    let size = f.size();
    let mut hashing = (Sha1::new(), Sha256::new());
    if !symlink && codesign::is_thin(head) {
        let first = codesign::read_head(&mut head.chain(&mut f), size).map_err(|e| Error::MachO(format!("{name}: {e}")))?;
        progress.tick(first.len() as u64);
        if codesign::signable_thin(&first) {
            if codesign::is_encrypted(&first) {
                return Err(Error::MachO(format!("{name} is encrypted (FairPlay): use a decrypted IPA")));
            }
            if full_mode.is_none() {
                entry.mode = 0o755;
            }
            entry.data = first;
            entry.binary = Some(Binary::Thin(size));
            return Ok(entry);
        }
        hashing.0.update(&first);
        hashing.1.update(&first);
    } else {
        let keep = symlink || codesign::is_fat(head) || name.ends_with("/Info.plist");
        if keep {
            let mut data = Vec::with_capacity(size.min(1 << 30) as usize);
            data.extend_from_slice(head);
            f.read_to_end(&mut data).map_err(zip_err)?;
            if codesign::signable_fat(&data) {
                if codesign::preferred_slice(&data).is_some_and(codesign::is_encrypted) {
                    return Err(Error::MachO(format!("{name} is encrypted (FairPlay): use a decrypted IPA")));
                }
                entry.binary = Some(Binary::Fat);
                if full_mode.is_none() {
                    entry.mode = 0o755;
                }
            }
            entry.data = data;
            return Ok(entry);
        }
        hashing.0.update(head);
        hashing.1.update(head);
    }
    let mut buf = vec![0u8; 64 * 1024];
    loop {
        let n = f.read(&mut buf).map_err(zip_err)?;
        if n == 0 {
            break;
        }
        hashing.0.update(&buf[..n]);
        hashing.1.update(&buf[..n]);
        progress.tick(n as u64);
    }
    entry.digests = Some((hashing.0.finalize().to_vec(), hashing.1.finalize().to_vec()));
    Ok(entry)
}

/// One App or AppExtension bundle's signing: from the plan.
pub struct Signing {
    pub new_id: String,
    pub profile: Vec<u8>,
    pub entitlements: Dictionary,
    pub info_additions: Option<Dictionary>,
}

pub struct Plan<'p> {
    pub identity: Identity,
    /// Keyed by bundle dir; `Other` bundles need no entry.
    pub bundles: HashMap<String, Signing>,
    pub display_name: Option<&'p str>,
}

/// The Info.plist changes for bundle `b`: its identifier (and the keys that
/// name it or its app's: background tasks, watch companions), added keys,
/// and the main app's display name. Whether anything changed.
fn edit_info(info: &mut Dictionary, b: &Bundle, signing: Option<&Signing>, ids: &HashMap<String, String>,
             display_name: Option<&str>) -> bool {
    let before = info.clone();
    if let Some(s) = signing
        && b.id != s.new_id
    {
        info.insert("CFBundleIdentifier".into(), Value::String(s.new_id.clone()));
        if let Some(Value::Array(tasks)) = info.get_mut("BGTaskSchedulerPermittedIdentifiers") {
            for t in tasks.iter_mut() {
                if let Value::String(x) = t
                    && x.starts_with(&b.id)
                {
                    *x = x.replacen(&b.id, &s.new_id, 1);
                }
            }
        }
    }
    let renamed = |v: &mut Value| {
        if let Some(new) = v.as_string().and_then(|old| ids.get(old)) {
            *v = Value::String(new.clone());
        }
    };
    if let Some(v) = info.get_mut("WKCompanionAppBundleIdentifier") {
        renamed(v);
    }
    if let Some(v) = info.get_mut("NSExtension").and_then(Value::as_dictionary_mut)
        .and_then(|e| e.get_mut("NSExtensionAttributes")).and_then(Value::as_dictionary_mut)
        .and_then(|a| a.get_mut("WKAppBundleIdentifier")) {
        renamed(v);
    }
    if let Some(additions) = signing.and_then(|s| s.info_additions.as_ref()) {
        for (k, v) in additions {
            info.insert(k.clone(), v.clone());
        }
    }
    if let Some(name) = display_name {
        info.insert("CFBundleDisplayName".into(), Value::String(name.into()));
    }
    *info != before
}

/// Signs every bundle in `ipa` according to `plan`, deepest first, then
/// self-checks and writes the signed IPA.
pub fn sign(mut ipa: Ipa, plan: &Plan, progress: &mut Progress, capacity: usize) -> Result<Vec<u8>, Error> {
    let mut out = ZipWriter::new(Cursor::new(Vec::with_capacity(capacity)));
    let mut bundles = ipa.bundles()?;
    let ids: HashMap<String, String> = bundles.iter()
        .filter_map(|b| plan.bundles.get(&b.dir).map(|s| (b.id.clone(), s.new_id.clone()))).collect();
    // Identifier rewrites and Info.plist edits first: parents seal children.
    for b in bundles.iter_mut() {
        let mut info = b.info.clone();
        let display = (b.kind == BundleKind::App && b.depth() == 1).then_some(()).and(plan.display_name);
        let signing = plan.bundles.get(&b.dir);
        if edit_info(&mut info, b, signing, &ids, display) {
            ipa.write_info(&b.dir, &info)?;
            b.info = info;
        }
        if let Some(s) = signing {
            b.id = s.new_id.clone();
        }
    }
    let dirs: Vec<String> = bundles.iter().map(|b| b.dir.clone()).collect();
    let mut depths: Vec<usize> = bundles.iter().map(Bundle::depth).collect();
    depths.sort_unstable();
    depths.dedup();
    let id = &plan.identity;
    // Deepest first (parents seal their children), a depth at a time: the
    // bundles of one depth never contain one another.
    for depth in depths.into_iter().rev() {
        let level: Vec<&Bundle> = bundles.iter().filter(|b| b.depth() == depth).collect();
        for b in &level {
            if let Some(s) = plan.bundles.get(&b.dir) {
                ipa.put(&format!("{}/embedded.mobileprovision", b.dir), s.profile.clone(), 0o644);
            }
        }
        // Loose Mach-O files (dylibs, helpers) of these bundles.
        let loose: Vec<String> = level.iter().flat_map(|b| {
            let prefix = format!("{}/", b.dir);
            let main = format!("{}/{}", b.dir, b.executable);
            let nested: Vec<String> = dirs.iter().filter(|d| d.starts_with(&prefix)).map(|d| format!("{d}/")).collect();
            ipa.files.range(prefix.clone()..).take_while(|(p, _)| p.starts_with(&prefix))
                .filter(|(p, e)| **p != main && e.binary.is_some() && !nested.iter().any(|d| p.starts_with(d)))
                .map(|(p, _)| p.clone()).collect::<Vec<_>>()
        }).collect();
        for path in loose {
            let name = path.rsplit('/').next().unwrap_or("");
            let identifier = name.strip_suffix(".dylib").unwrap_or(name).to_string();
            let target = Target { identifier: &identifier, entitlements: None, info_plist: None, code_resources: None };
            ipa.sign_entry(&mut out, &path, &target, id, true, progress)?;
        }
        // Each bundle's seal, then its executable (the app's own is sealed
        // by no one: not hashed).
        for b in &level {
            let resources = ipa.code_resources(&b.dir, &b.executable)?;
            let info = ipa.info_data(&b.dir).map(<[u8]>::to_vec);
            let target = Target { identifier: &b.id, entitlements: plan.bundles.get(&b.dir).map(|s| &s.entitlements),
                                  info_plist: info.as_deref(), code_resources: Some(&resources) };
            let main = format!("{}/{}", b.dir, b.executable);
            ipa.sign_entry(&mut out, &main, &target, id, depth > 1, progress)?;
            let path = format!("{}/_CodeSignature/CodeResources", b.dir);
            let mode = ipa.files.get(&path).map_or(0o644, |e| e.mode);
            ipa.put(&path, resources, mode);
        }
    }
    ipa.verify(&bundles)?;
    let signed = ipa.write(out, progress)?;
    progress.finish();
    Ok(signed)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::codesign::tests::{assert_signed, macho};

    pub fn info(id: &str, exe: &str, extra: &[(&str, Value)]) -> Vec<u8> {
        let mut d = Dictionary::new();
        d.insert("CFBundleIdentifier".into(), Value::String(id.into()));
        d.insert("CFBundleExecutable".into(), Value::String(exe.into()));
        for (k, v) in extra {
            d.insert((*k).into(), v.clone());
        }
        codesign::plist_xml(&Value::Dictionary(d))
    }

    pub fn zip_of(files: &[(&str, Vec<u8>, u32)]) -> Vec<u8> {
        let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
        for (name, data, mode) in files {
            let opts = SimpleFileOptions::default().unix_permissions(*mode);
            zip.start_file(*name, opts).unwrap();
            zip.write_all(data).unwrap();
        }
        zip.finish().unwrap().into_inner()
    }

    /// A fat binary of one arm64 slice (signed in memory).
    pub fn fat(slice: Vec<u8>) -> Vec<u8> {
        let mut d = Vec::new();
        for v in [0xCAFE_BABEu32, 1, 0x0100_000C, 0, 0x4000, slice.len() as u32, 14] {
            d.extend_from_slice(&v.to_be_bytes());
        }
        d.resize(0x4000, 0);
        d.extend(slice);
        d
    }

    /// Every slice of a signed binary is signed, its page hashes its bytes'.
    pub fn assert_pages(signed: &[u8], name: &str) {
        if codesign::is_fat(signed) {
            let be = |o: usize| u32::from_be_bytes(signed[o..o + 4].try_into().unwrap()) as usize;
            for i in 0..be(4) {
                let (off, size) = (be(8 + i * 20 + 8), be(8 + i * 20 + 12));
                assert_signed(&signed[off..off + size], name);
            }
        } else {
            assert_signed(signed, name);
        }
    }

    pub fn read_back(archive: &[u8], name: &str) -> (Vec<u8>, u32) {
        let mut back = ZipArchive::new(Cursor::new(archive)).unwrap();
        let mut f = back.by_name(name).unwrap_or_else(|_| panic!("{name} missing"));
        let mode = f.unix_mode().unwrap_or(0) & 0o777;
        let mut data = Vec::new();
        f.read_to_end(&mut data).unwrap();
        (data, mode)
    }

    #[test]
    fn bundles_are_found_and_ordered() {
        let ipa = zip_of(&[
            ("Payload/A.app/Info.plist", info("com.a", "A", &[]), 0o644),
            ("Payload/A.app/A", macho(0x8000), 0o755),
            ("Payload/A.app/PlugIns/W.appex/Info.plist", info("com.a.w", "W", &[]), 0o644),
            ("Payload/A.app/PlugIns/W.appex/W", macho(0x8000), 0o755),
            ("Payload/A.app/Frameworks/F.framework/Info.plist", info("com.f", "F", &[]), 0o644),
            ("Payload/A.app/Frameworks/F.framework/F", macho(0x8000), 0o755),
            ("Payload/A.app/Res.bundle/Info.plist", info("com.r", "", &[]), 0o644),
        ]);
        let (source, total) = Ipa::open(&ipa).unwrap();
        let mut report = |_| {};
        let mut progress = Progress::new(total, &mut report);
        let ipa = Ipa::read(source, &[], &mut progress).unwrap();
        let b = ipa.bundles().unwrap();
        let dirs: Vec<(&str, BundleKind)> = b.iter().map(|b| (b.dir.as_str(), b.kind)).collect();
        assert_eq!(dirs, [("Payload/A.app", BundleKind::App),
                          ("Payload/A.app/Frameworks/F.framework", BundleKind::Other),
                          ("Payload/A.app/PlugIns/W.appex", BundleKind::AppExtension)]);
        assert!(!within("Payload/A.app2/x", "Payload/A.app"));
        assert!(within("Payload/A.app/x", "Payload/A.app"));
    }
}
