// Adapted from BariStore (MIT), src/sign/codesign.rs
// https://github.com/barismd/BariStore
//
//! Mach-O code signatures, written the way Apple's codesign does: an
//! embedded SuperBlob with two CodeDirectories v0x20400 (SHA-1 in slot 0,
//! SHA-256 as the alternate in slot 0x1000, 16 KiB pages), the designated
//! requirement, XML + DER entitlements, and a detached CMS SignedData over
//! the first CodeDirectory carrying Apple's 1.2.840.113635.100.9.1/.2
//! cdhash ("hash agility") attributes for both.
//!
//! Changes from BariStore: both digests (BariStore writes SHA-256 only),
//! 32-bit slices, FairPlay-encrypted binaries refused, the executable
//! segment flags codesign derives from the entitlements, the signing time
//! passed in (no clock here), and progress ticks instead of rootshell
//! check-ins.

use plist::{Dictionary, Value};
use rsa::{Pkcs1v15Sign, RsaPrivateKey};
use sha1::Sha1;
use sha2::{Digest, Sha256};
use std::io::{Read, Write};

use crate::der;

pub const PAGE_SHIFT: u8 = 14;
pub const PAGE: usize = 1 << PAGE_SHIFT;

const LC_SEGMENT: u32 = 0x1;
const LC_SEGMENT_64: u32 = 0x19;
const LC_CODE_SIGNATURE: u32 = 0x1D;
const LC_ENCRYPTION_INFO: u32 = 0x21;
const LC_ENCRYPTION_INFO_64: u32 = 0x2C;
pub const MH_EXECUTE: u32 = 2;
const MH_DYLIB: u32 = 6;
const MH_DYLINKER: u32 = 7;
const MH_BUNDLE: u32 = 8;
const CPU_ARM64: u32 = 0x0100_000C;

const CSMAGIC_REQUIREMENT: u32 = 0xFADE0C00;
const CSMAGIC_REQUIREMENTS: u32 = 0xFADE0C01;
const CSMAGIC_CODEDIRECTORY: u32 = 0xFADE0C02;
const CSMAGIC_EMBEDDED_SIGNATURE: u32 = 0xFADE0CC0;
const CSMAGIC_ENTITLEMENTS: u32 = 0xFADE7171;
const CSMAGIC_DER_ENTITLEMENTS: u32 = 0xFADE7172;
const CSMAGIC_BLOBWRAPPER: u32 = 0xFADE0B01;

pub const SLOT_CODEDIRECTORY: u32 = 0;
pub const SLOT_INFO: u32 = 1;
pub const SLOT_REQUIREMENTS: u32 = 2;
pub const SLOT_RESOURCES: u32 = 3;
pub const SLOT_ENTITLEMENTS: u32 = 5;
pub const SLOT_DER_ENTITLEMENTS: u32 = 7;
pub const SLOT_ALTERNATE_CODEDIRECTORY: u32 = 0x1000;
pub const SLOT_SIGNATURE: u32 = 0x10000;

/// A CodeDirectory's digest.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashType {
    Sha1,
    Sha256,
}

impl HashType {
    pub fn size(self) -> usize {
        match self {
            HashType::Sha1 => 20,
            HashType::Sha256 => 32,
        }
    }

    pub fn code(self) -> u8 {
        match self {
            HashType::Sha1 => 1,
            HashType::Sha256 => 2,
        }
    }

    pub fn from_code(code: u8) -> Option<HashType> {
        match code {
            1 => Some(HashType::Sha1),
            2 => Some(HashType::Sha256),
            _ => None,
        }
    }

    pub fn digest(self, data: &[u8]) -> Vec<u8> {
        match self {
            HashType::Sha1 => Sha1::digest(data).to_vec(),
            HashType::Sha256 => Sha256::digest(data).to_vec(),
        }
    }

    fn oid(self) -> &'static str {
        match self {
            HashType::Sha1 => "1.3.14.3.2.26",
            HashType::Sha256 => "2.16.840.1.101.3.4.2.1",
        }
    }
}

/// The CodeDirectories every signature has, in slot order: SHA-1 (slot 0,
/// the one the CMS signs) and SHA-256 (slot 0x1000, the one iOS uses).
pub const HASHES: [HashType; 2] = [HashType::Sha1, HashType::Sha256];
const CD_SLOTS: [u32; 2] = [SLOT_CODEDIRECTORY, SLOT_ALTERNATE_CODEDIRECTORY];

/// What signs: the leaf certificate, its chain, the key, the team, and the
/// time the CMS says it was signed at.
pub struct Identity {
    pub leaf: Vec<u8>,
    pub chain: Vec<Vec<u8>>,
    pub key: RsaPrivateKey,
    pub team: String,
    pub common_name: String,
    /// Unix seconds (the caller reads the clock: this crate never does).
    pub signing_time: u64,
}

/// Per-binary inputs.
pub struct Target<'a> {
    pub identifier: &'a str,
    pub entitlements: Option<&'a Dictionary>,
    pub info_plist: Option<&'a [u8]>,
    pub code_resources: Option<&'a [u8]>,
}

/// A thin little-endian Mach-O (64- or 32-bit).
pub fn is_thin(data: &[u8]) -> bool {
    matches!(data.get(..4), Some([0xCF, 0xFA, 0xED, 0xFE]) | Some([0xCE, 0xFA, 0xED, 0xFE]))
}

pub fn is_fat(data: &[u8]) -> bool {
    data.get(..4) == Some(&[0xCA, 0xFE, 0xBA, 0xBE])
}

/// Whether a thin Mach-O's file type is code codesign signs (executables,
/// dylibs, bundles), not an object file or dSYM.
pub fn signable_thin(head: &[u8]) -> bool {
    is_thin(head) && head.len() >= 16 && matches!(le32(head, 12), MH_EXECUTE | MH_DYLIB | MH_DYLINKER | MH_BUNDLE)
}

#[derive(Clone, Copy)]
struct Segment {
    vmsize: u64,
    fileoff: u64,
    filesize: u64,
    cmd_offset: usize,
}

/// A thin Mach-O's header: its first bytes (`read_head`) and its size.
struct Thin<'a> {
    head: &'a [u8],
    len: u64,
    is64: bool,
    filetype: u32,
    ncmds: u32,
    sizeofcmds: u32,
    text: Segment,
    linkedit: Segment,
    last_fileoff: u64,
    first_section: Option<u32>,
    signature: Option<(usize, u32, u32)>, // (cmd offset, dataoff, datasize)
    encrypted: bool,
}

fn le32(d: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(d[o..o + 4].try_into().unwrap())
}
fn le64(d: &[u8], o: usize) -> u64 {
    u64::from_le_bytes(d[o..o + 8].try_into().unwrap())
}
fn be32(d: &[u8], o: usize) -> u32 {
    u32::from_be_bytes(d[o..o + 4].try_into().unwrap())
}

impl<'a> Thin<'a> {
    fn parse(data: &'a [u8], len: u64) -> Result<Thin<'a>, String> {
        if data.len() < 28 {
            return Err("truncated Mach-O".into());
        }
        let is64 = match &data[..4] {
            [0xCF, 0xFA, 0xED, 0xFE] => true,
            [0xCE, 0xFA, 0xED, 0xFE] => false,
            _ => return Err("not a little-endian Mach-O".into()),
        };
        let header = if is64 { 32 } else { 28 };
        let (filetype, ncmds, sizeofcmds) = (le32(data, 12), le32(data, 16), le32(data, 20));
        let end = header + sizeofcmds as usize;
        if end > data.len() {
            return Err("Mach-O load commands run past the file".into());
        }
        let (mut text, mut linkedit, mut last, mut first_section) = (None, None, 0u64, None);
        let (mut signature, mut encrypted) = (None, false);
        let mut off = header;
        for _ in 0..ncmds {
            if off + 8 > end {
                return Err("truncated load command".into());
            }
            let (cmd, size) = (le32(data, off), le32(data, off + 4) as usize);
            if size < 8 || off + size > end {
                return Err("bad load command size".into());
            }
            let segment = match cmd {
                LC_SEGMENT_64 if is64 && size >= 72 => Some((
                    Segment { vmsize: le64(data, off + 32), fileoff: le64(data, off + 40),
                              filesize: le64(data, off + 48), cmd_offset: off },
                    le32(data, off + 64) as usize, 72, 80, 48)),
                LC_SEGMENT if !is64 && size >= 56 => Some((
                    Segment { vmsize: le32(data, off + 28).into(), fileoff: le32(data, off + 32).into(),
                              filesize: le32(data, off + 36).into(), cmd_offset: off },
                    le32(data, off + 48) as usize, 56, 68, 40)),
                _ => None,
            };
            if let Some((seg, nsects, first, sect_size, offset_at)) = segment {
                let name = &data[off + 8..off + 24];
                if seg.filesize > 0 {
                    last = last.max(seg.fileoff);
                }
                for i in 0..nsects {
                    let s = off + first + i * sect_size;
                    if s + sect_size > off + size {
                        break;
                    }
                    let o = le32(data, s + offset_at);
                    if o != 0 {
                        first_section = Some(first_section.map_or(o, |f: u32| f.min(o)));
                    }
                }
                if name.starts_with(b"__TEXT\0") {
                    text = Some(seg);
                } else if name.starts_with(b"__LINKEDIT\0") {
                    linkedit = Some(seg);
                }
            }
            match cmd {
                LC_CODE_SIGNATURE if size >= 16 => signature = Some((off, le32(data, off + 8), le32(data, off + 12))),
                LC_ENCRYPTION_INFO | LC_ENCRYPTION_INFO_64 if size >= 20 => encrypted |= le32(data, off + 16) != 0,
                _ => {}
            }
            off += size;
        }
        Ok(Thin {
            head: data, len, is64, filetype, ncmds, sizeofcmds,
            text: text.ok_or("no __TEXT segment")?,
            linkedit: linkedit.ok_or("no __LINKEDIT segment")?,
            last_fileoff: last, first_section, signature, encrypted,
        })
    }

    fn header_size(&self) -> usize {
        if self.is64 { 32 } else { 28 }
    }

    fn code_end(&self) -> Result<u64, String> {
        if self.linkedit.fileoff != self.last_fileoff {
            return Err("__LINKEDIT is not the last segment; this binary cannot be re-signed safely".into());
        }
        let linkedit_end = self.linkedit.fileoff + self.linkedit.filesize;
        if let Some((_, dataoff, datasize)) = self.signature {
            if u64::from(dataoff) + u64::from(datasize) != self.len || linkedit_end != self.len {
                return Err("the existing signature is not at the end of the binary".into());
            }
            return Ok(dataoff.into());
        }
        if linkedit_end != self.len {
            return Err("the binary has data after __LINKEDIT".into());
        }
        Ok(self.len)
    }

    /// The head with the load commands announcing a signature of
    /// `datasize` bytes at `dataoff`.
    fn patched(&self, dataoff: u64, datasize: usize) -> Result<Vec<u8>, String> {
        let mut d = self.head.to_vec();
        match self.signature {
            Some((off, _, _)) => {
                d[off + 8..off + 12].copy_from_slice(&(dataoff as u32).to_le_bytes());
                d[off + 12..off + 16].copy_from_slice(&(datasize as u32).to_le_bytes());
            }
            None => {
                let at = self.header_size() + self.sizeofcmds as usize;
                if self.first_section.is_none_or(|f| (f as usize) < at + 16) || d.len() < at + 16 {
                    return Err("no room for a signature load command".into());
                }
                d[16..20].copy_from_slice(&(self.ncmds + 1).to_le_bytes());
                d[20..24].copy_from_slice(&(self.sizeofcmds + 16).to_le_bytes());
                for (i, v) in [LC_CODE_SIGNATURE, 16, dataoff as u32, datasize as u32].iter().enumerate() {
                    d[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
                }
            }
        }
        let size = (dataoff - self.linkedit.fileoff) + datasize as u64;
        let c = self.linkedit.cmd_offset;
        if self.is64 {
            let vmsize = self.linkedit.vmsize.max((size + 16383) & !16383);
            d[c + 32..c + 40].copy_from_slice(&vmsize.to_le_bytes());
            d[c + 48..c + 56].copy_from_slice(&size.to_le_bytes());
        } else {
            let vmsize = self.linkedit.vmsize.max((size + 4095) & !4095);
            let (vmsize, size) = (u32::try_from(vmsize), u32::try_from(size));
            let (Ok(vmsize), Ok(size)) = (vmsize, size) else { return Err("32-bit binary too big".into()) };
            d[c + 28..c + 32].copy_from_slice(&vmsize.to_le_bytes());
            d[c + 36..c + 40].copy_from_slice(&size.to_le_bytes());
        }
        Ok(d)
    }
}

/// Whether a thin Mach-O (its head) is FairPlay-encrypted: an App Store
/// binary that was never decrypted, which no re-signing makes run.
pub fn is_encrypted(head: &[u8]) -> bool {
    Thin::parse(head, u64::MAX).is_ok_and(|t| t.encrypted)
}

/// The most of a Mach-O's load commands read.
const MOST_COMMANDS: u64 = 4 << 20;

/// Reads until `buf` is full or the reader ends; how many bytes came.
pub fn read_full(from: &mut dyn Read, buf: &mut [u8]) -> std::io::Result<usize> {
    let mut n = 0;
    while n < buf.len() {
        match from.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(n)
}

/// A thin Mach-O's first bytes, from `from` (at its start, `len` bytes in
/// all): a page at least, and its load commands with room for one more.
pub fn read_head(from: &mut dyn Read, len: u64) -> Result<Vec<u8>, String> {
    let read = |from: &mut dyn Read, buf: &mut Vec<u8>, to: usize| -> Result<(), String> {
        let have = buf.len();
        if to <= have {
            return Ok(());
        }
        buf.resize(to, 0);
        let n = read_full(from, &mut buf[have..]).map_err(|e| e.to_string())?;
        buf.truncate(have + n);
        Ok(())
    };
    let mut head = Vec::new();
    read(from, &mut head, len.min(PAGE as u64) as usize)?;
    if head.len() >= 24 {
        let commands = 32 + u64::from(le32(&head, 20)) + 16;
        read(from, &mut head, commands.min(len).min(MOST_COMMANDS) as usize)?;
    }
    Ok(head)
}

fn blob(magic: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = magic.to_be_bytes().to_vec();
    out.extend_from_slice(&(payload.len() as u32 + 8).to_be_bytes());
    out.extend_from_slice(payload);
    out
}

fn padded(raw: &[u8]) -> Vec<u8> {
    let mut out = (raw.len() as u32).to_be_bytes().to_vec();
    out.extend_from_slice(raw);
    while !out.len().is_multiple_of(4) {
        out.push(0);
    }
    out
}

/// identifier "X" and anchor apple generic and certificate leaf[subject.CN] = "CN"
/// and certificate 1[field.1.2.840.113635.100.6.2.1] exists
pub fn requirements(identifier: &str, common_name: &str) -> Vec<u8> {
    let wwdr = [0x2A, 0x86, 0x48, 0x86, 0xF7, 0x63, 0x64, 0x06, 0x02, 0x01];
    let mut e = Vec::new();
    let w = |e: &mut Vec<u8>, v: u32| e.extend_from_slice(&v.to_be_bytes());
    w(&mut e, 1);
    w(&mut e, 6); w(&mut e, 2); e.extend(padded(identifier.as_bytes()));
    w(&mut e, 6); w(&mut e, 15);
    w(&mut e, 6); w(&mut e, 11); w(&mut e, 0);
    e.extend(padded(b"subject.CN")); w(&mut e, 1); e.extend(padded(common_name.as_bytes()));
    w(&mut e, 14); w(&mut e, 1); e.extend(padded(&wwdr)); w(&mut e, 0);
    let inner = blob(CSMAGIC_REQUIREMENT, &e);
    let mut out = Vec::new();
    for v in [CSMAGIC_REQUIREMENTS, 20 + inner.len() as u32, 1, 3, 20] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend(inner);
    out
}

/// Dictionary with keys sorted (recursively), as codesign writes plists.
pub fn sorted(d: &Dictionary) -> Dictionary {
    let mut keys: Vec<&String> = d.keys().collect();
    keys.sort();
    let mut out = Dictionary::new();
    for k in keys {
        let v = match &d[k] {
            Value::Dictionary(inner) => Value::Dictionary(sorted(inner)),
            other => other.clone(),
        };
        out.insert(k.clone(), v);
    }
    out
}

pub fn plist_xml(value: &Value) -> Vec<u8> {
    let mut out = Vec::new();
    plist::to_writer_xml(&mut out, value).expect("plist to memory");
    out
}

fn der_value(v: &Value) -> Result<Vec<u8>, String> {
    Ok(match v {
        Value::Boolean(b) => der::tlv(0x01, &[if *b { 0xFF } else { 0 }]),
        Value::String(s) => der::utf8(s),
        Value::Integer(i) => der::int(i.as_unsigned().ok_or("negative entitlement integer")?),
        Value::Data(d) => der::octets(d),
        Value::Array(items) => der::tlv(0x30, &items.iter().map(der_value).collect::<Result<Vec<_>, _>>()?.concat()),
        Value::Dictionary(d) => der::tlv(0xB0, &der_entries(d)?),
        other => return Err(format!("entitlement value {other:?} cannot be encoded")),
    })
}

fn der_entries(d: &Dictionary) -> Result<Vec<u8>, String> {
    let mut keys: Vec<&String> = d.keys().collect();
    keys.sort();
    let mut out = Vec::new();
    for k in keys {
        out.extend(der::seq(&[der::utf8(k), der_value(&d[k])?]));
    }
    Ok(out)
}

pub fn der_entitlements(d: &Dictionary) -> Result<Vec<u8>, String> {
    Ok(der::tlv(0x70, &[der::int(1), der::tlv(0xB0, &der_entries(d)?)].concat()))
}

/// The executable segment flags codesign derives: main binary, and what
/// some entitlements allow (get-task-allow lets a debugger change pages).
fn exec_seg_flags(filetype: u32, entitlements: Option<&Dictionary>) -> u64 {
    if filetype != MH_EXECUTE {
        return 0;
    }
    let mut flags = 1; // CS_EXECSEG_MAIN_BINARY
    if let Some(ent) = entitlements {
        let on = |k: &str| ent.get(k).and_then(Value::as_boolean) == Some(true);
        for (key, flag) in [("get-task-allow", 0x10), ("run-unsigned-code", 0x20), ("dynamic-codesigning", 0x40),
                            ("com.apple.private.skip-library-validation", 0x80),
                            ("com.apple.private.amfi.can-load-cdhash", 0x100),
                            ("com.apple.private.amfi.can-execute-cdhash", 0x200)] {
            if on(key) {
                flags |= flag;
            }
        }
    }
    flags
}

/// The fields of a CodeDirectory but its hashes.
struct Directory<'a> {
    identifier: &'a str,
    team: &'a str,
    code_limit: u32,
    exec_base: u64,
    exec_limit: u64,
    exec_flags: u64,
}

/// A CodeDirectory of `hash`: `specials` are (slot, contents) hashed here,
/// `pages` the page hashes one after another.
fn code_directory(d: &Directory, hash: HashType, specials: &[(u32, Vec<u8>)], pages: &[u8]) -> Vec<u8> {
    let size = hash.size();
    let mut ident = d.identifier.as_bytes().to_vec();
    ident.push(0);
    let mut team_bytes = Vec::new();
    if !d.team.is_empty() {
        team_bytes.extend_from_slice(d.team.as_bytes());
        team_bytes.push(0);
    }
    let highest = specials.iter().map(|(s, _)| *s).max().unwrap_or(0);
    let header = 0x58usize;
    let team_offset = if d.team.is_empty() { 0 } else { header + ident.len() };
    let hash_offset = header + ident.len() + team_bytes.len() + highest as usize * size;
    let total = hash_offset + pages.len();
    let mut out = Vec::with_capacity(total);
    for v in [CSMAGIC_CODEDIRECTORY, total as u32, 0x20400, 0, hash_offset as u32, header as u32,
              highest, (pages.len() / size) as u32, d.code_limit] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend_from_slice(&[size as u8, hash.code(), 0, PAGE_SHIFT]);
    for v in [0u32, 0, team_offset as u32, 0] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    for v in [0u64, d.exec_base, d.exec_limit, d.exec_flags] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    debug_assert_eq!(out.len(), header);
    out.extend(ident);
    out.extend(team_bytes);
    for slot in (1..=highest).rev() {
        match specials.iter().find(|(s, _)| *s == slot) {
            Some((_, contents)) => out.extend(hash.digest(contents)),
            None => out.extend(std::iter::repeat_n(0, size)),
        }
    }
    out.extend_from_slice(pages);
    out
}

fn superblob(mut blobs: Vec<(u32, Vec<u8>)>) -> Vec<u8> {
    blobs.sort_by_key(|(slot, _)| *slot);
    let index_size = 12 + 8 * blobs.len();
    let mut index = Vec::new();
    let mut body = Vec::new();
    for (slot, payload) in &blobs {
        index.extend_from_slice(&slot.to_be_bytes());
        index.extend_from_slice(&((index_size + body.len()) as u32).to_be_bytes());
        body.extend_from_slice(payload);
    }
    let mut out = Vec::new();
    for v in [CSMAGIC_EMBEDDED_SIGNATURE, (index_size + body.len()) as u32, blobs.len() as u32] {
        out.extend_from_slice(&v.to_be_bytes());
    }
    out.extend(index);
    out.extend(body);
    out
}

fn attribute(oid: &str, values: &[Vec<u8>]) -> Vec<u8> {
    let mut values = values.to_vec();
    values.sort();
    der::seq(&[der::oid(oid), der::set(&values)])
}

fn algorithm(oid: &str) -> Vec<u8> {
    der::seq(&[der::oid(oid), der::null()])
}

/// Detached CMS SignedData over the first CodeDirectory, with the cdhashes
/// of all of them (`HASHES` order). `sign` false: the same structure with a
/// blank signature, to learn its size without the RSA operation (an RSA
/// signature is as long as the key, the time a fixed-width UTCTime, the
/// digests fixed-size: the size never depends on what is signed).
pub fn cms(code_directories: &[Vec<u8>], id: &Identity, sign: bool) -> Result<Vec<u8>, String> {
    let primary = code_directories.first().ok_or("no CodeDirectory")?;
    let digest = Sha256::digest(primary);
    let info = der::cert_info(&id.leaf)?;
    let issuer_and_serial = der::seq(&[info.issuer.to_vec(), info.serial.to_vec()]);
    let mut cdhashes = Dictionary::new();
    let mut agility = Vec::new();
    let mut list = Vec::new();
    for (hash, cd) in HASHES.iter().zip(code_directories) {
        let full = hash.digest(cd);
        list.push(Value::Data(full[..20].to_vec()));
        agility.push(der::seq(&[der::oid(hash.oid()), der::octets(&full)]));
    }
    cdhashes.insert("cdhashes".into(), Value::Array(list));
    let mut attributes = vec![
        attribute("1.2.840.113549.1.9.3", &[der::oid("1.2.840.113549.1.7.1")]),
        attribute("1.2.840.113549.1.9.5", &[der::utc_time(id.signing_time)]),
        attribute("1.2.840.113549.1.9.4", &[der::octets(&digest)]),
        attribute("1.2.840.113635.100.9.2", &agility),
        attribute("1.2.840.113635.100.9.1", &[der::octets(&plist_xml(&Value::Dictionary(cdhashes)))]),
    ];
    attributes.sort();
    let signed = der::set(&attributes);
    let signature = if sign {
        id.key.sign(Pkcs1v15Sign::new::<Sha256>(), &Sha256::digest(&signed))
            .map_err(|e| format!("RSA signing failed: {e}"))?
    } else {
        vec![0; rsa::traits::PublicKeyParts::size(&id.key)]
    };
    let signer = der::seq(&[
        der::int(1),
        issuer_and_serial,
        algorithm("2.16.840.1.101.3.4.2.1"),
        der::ctx(0, &attributes.concat()),
        algorithm("1.2.840.113549.1.1.1"),
        der::octets(&signature),
    ]);
    let mut certs: Vec<Vec<u8>> = std::iter::once(id.leaf.clone()).chain(id.chain.iter().cloned()).collect();
    certs.sort();
    certs.dedup();
    let signed_data = der::seq(&[
        der::int(1),
        der::set(&[algorithm("2.16.840.1.101.3.4.2.1")]),
        der::seq(&[der::oid("1.2.840.113549.1.7.1")]),
        der::ctx(0, &certs.concat()),
        der::set(&[signer]),
    ]);
    Ok(der::seq(&[der::oid("1.2.840.113549.1.7.2"), der::ctx(0, &signed_data)]))
}

/// How many bytes `tick` is told about at a time while hashing pages.
const TICK_PAGES: usize = 64;

/// Signs one architecture in one pass, as its `len` bytes come from
/// `from`, writing the signed file to `to` as it goes; the signature (its
/// SuperBlob). The signature's size is known before any page is hashed (the
/// CMS has the same size whatever it signs), so the header that announces
/// it is written first, every page hashed once (SHA-1 and SHA-256) on its
/// way out, and one RSA signature made. Only the header and the page hashes
/// are kept: a big binary is never whole in memory. `tick` gets the bytes
/// done now and then.
pub fn sign_thin(from: &mut dyn Read, len: u64, t: &Target, id: &Identity, to: &mut dyn Write,
                 tick: &mut dyn FnMut(u64)) -> Result<Vec<u8>, String> {
    let head = read_head(from, len)?;
    let mach = Thin::parse(&head, len)?;
    if mach.encrypted {
        return Err("the binary is encrypted (FairPlay): use a decrypted IPA".into());
    }
    let code_end = mach.code_end()?;
    let dataoff = (code_end + 15) & !15;
    let req = requirements(t.identifier, &id.common_name);
    let mut specials = vec![(SLOT_REQUIREMENTS, req.clone())];
    if let Some(info) = t.info_plist {
        specials.push((SLOT_INFO, info.to_vec()));
    }
    if let Some(res) = t.code_resources {
        specials.push((SLOT_RESOURCES, res.to_vec()));
    }
    let mut blobs = vec![(SLOT_REQUIREMENTS, req)];
    if let Some(ent) = t.entitlements {
        let xml = blob(CSMAGIC_ENTITLEMENTS, &plist_xml(&Value::Dictionary(sorted(ent))));
        let der_ent = blob(CSMAGIC_DER_ENTITLEMENTS, &der_entitlements(ent)?);
        specials.push((SLOT_ENTITLEMENTS, xml.clone()));
        specials.push((SLOT_DER_ENTITLEMENTS, der_ent.clone()));
        blobs.push((SLOT_ENTITLEMENTS, xml));
        blobs.push((SLOT_DER_ENTITLEMENTS, der_ent));
    }
    let directory = Directory {
        identifier: t.identifier,
        team: &id.team,
        code_limit: u32::try_from(dataoff).map_err(|_| "the binary is too big to sign".to_string())?,
        exec_base: mach.text.fileoff,
        exec_limit: mach.text.fileoff + mach.text.filesize,
        exec_flags: exec_seg_flags(mach.filetype, t.entitlements),
    };
    let pages = dataoff.div_ceil(PAGE as u64) as usize;
    let blanks: Vec<Vec<u8>> = HASHES.iter()
        .map(|h| code_directory(&directory, *h, &specials, &vec![0; pages * h.size()])).collect();
    let wrapper_len = 8 + cms(&blanks, id, false)?.len();
    let size = (12 + 8 * (blobs.len() + HASHES.len() + 1) + blanks.iter().map(Vec::len).sum::<usize>() + wrapper_len
        + blobs.iter().map(|(_, b)| b.len()).sum::<usize>() + 15) & !15;
    let patched = mach.patched(dataoff, size)?;
    // The signed file up to its signature, a page at a time: the patched
    // head, the original's bytes after it up to `code_end`, zeros.
    let write = |to: &mut dyn Write, bytes: &[u8]| to.write_all(bytes).map_err(|e| e.to_string());
    let mut head = &patched[..patched.len().min(code_end as usize)];
    let mut body = code_end.saturating_sub(patched.len() as u64);
    let mut page = vec![0u8; PAGE];
    let mut hashes: Vec<Vec<u8>> = HASHES.iter().map(|h| Vec::with_capacity(pages * h.size())).collect();
    for i in 0..pages {
        let want = (dataoff - (i * PAGE) as u64).min(PAGE as u64) as usize;
        let mut n = want.min(head.len());
        page[..n].copy_from_slice(&head[..n]);
        head = &head[n..];
        if n < want && body > 0 {
            let more = ((want - n) as u64).min(body) as usize;
            from.read_exact(&mut page[n..n + more]).map_err(|e| format!("the binary ends early: {e}"))?;
            body -= more as u64;
            n += more;
        }
        page[n..want].fill(0);
        for (h, out) in HASHES.iter().zip(hashes.iter_mut()) {
            out.extend(h.digest(&page[..want]));
        }
        write(to, &page[..want])?;
        if i % TICK_PAGES == TICK_PAGES - 1 {
            tick((TICK_PAGES * PAGE) as u64);
        }
    }
    tick(((pages % TICK_PAGES) * PAGE) as u64);
    let cds: Vec<Vec<u8>> = HASHES.iter().zip(&hashes).map(|(h, p)| code_directory(&directory, *h, &specials, p)).collect();
    blobs.push((SLOT_SIGNATURE, blob(CSMAGIC_BLOBWRAPPER, &cms(&cds, id, true)?)));
    for (slot, cd) in CD_SLOTS.into_iter().zip(cds) {
        blobs.push((slot, cd));
    }
    let mut sb = superblob(blobs);
    sb.resize((sb.len() + 15) & !15, 0);
    if sb.len() != size {
        return Err(format!("the signature of {} came out at {} bytes, not {size}", t.identifier, sb.len()));
    }
    write(to, &sb)?;
    Ok(sb)
}

/// `sign_thin` from bytes in memory, the signed file in memory.
fn sign_thin_in_memory(data: &[u8], t: &Target, id: &Identity, tick: &mut dyn FnMut(u64))
    -> Result<(Vec<u8>, Vec<u8>), String> {
    let mut out = Vec::with_capacity(data.len() + data.len() / 256 + 64 * 1024);
    let sb = sign_thin(&mut &data[..], data.len() as u64, t, id, &mut out, tick)?;
    Ok((out, sb))
}

/// A fat binary's slice: cputype, cpusubtype, offset, size, align.
type Slice = (u32, u32, usize, usize, u32);

/// The slices of a fat binary.
fn fat_slices(data: &[u8]) -> Result<Vec<Slice>, String> {
    if data.len() < 8 {
        return Err("bad fat header".into());
    }
    let count = be32(data, 4) as usize;
    if count == 0 || count > 16 || data.len() < 8 + count * 20 {
        return Err("bad fat header".into());
    }
    (0..count).map(|i| {
        let b = 8 + i * 20;
        let (off, size) = (be32(data, b + 8) as usize, be32(data, b + 12) as usize);
        if off.checked_add(size).is_none_or(|end| end > data.len()) {
            return Err("fat slice runs past the file".into());
        }
        Ok((be32(data, b), be32(data, b + 4), off, size, be32(data, b + 16).clamp(2, 15)))
    }).collect()
}

/// Whether a fat binary's slices are all thin Mach-Os codesign signs.
pub fn signable_fat(data: &[u8]) -> bool {
    is_fat(data) && fat_slices(data).is_ok_and(|s| s.iter().all(|(_, _, off, size, _)| signable_thin(&data[*off..off + size])))
}

/// Signs a thin or fat (32-bit header) Mach-O in memory: the signed bytes,
/// and the signature (SuperBlob) of its arm64 slice (else its first).
pub fn sign_macho(data: &[u8], t: &Target, id: &Identity, tick: &mut dyn FnMut(u64))
    -> Result<(Vec<u8>, Vec<u8>), String> {
    let magic = u32::from_be_bytes(data.get(..4).ok_or("empty binary")?.try_into().unwrap());
    if magic == 0xCAFEBABF {
        return Err("64-bit fat binaries are not supported".into());
    }
    if magic != 0xCAFEBABE {
        return sign_thin_in_memory(data, t, id, tick);
    }
    let mut slices = Vec::new();
    for (cpu, sub, off, size, align) in fat_slices(data)? {
        let (signed, sb) = sign_thin_in_memory(&data[off..off + size], t, id, tick)?;
        slices.push((cpu, sub, align, signed, sb));
    }
    let count = slices.len();
    let mut out = (0xCAFEBABEu32).to_be_bytes().to_vec();
    out.extend_from_slice(&(count as u32).to_be_bytes());
    let mut pos = 8 + count * 20;
    let mut placed = Vec::new();
    for (_, _, align, d, _) in &slices {
        let boundary = 1usize << align;
        pos = (pos + boundary - 1) & !(boundary - 1);
        placed.push(pos);
        pos += d.len();
    }
    for ((cpu, sub, align, d, _), at) in slices.iter().zip(&placed) {
        for v in [*cpu, *sub, u32::try_from(*at).map_err(|_| "fat binary too big")?, d.len() as u32, *align] {
            out.extend_from_slice(&v.to_be_bytes());
        }
    }
    for ((_, _, _, d, _), at) in slices.iter().zip(&placed) {
        out.resize(*at, 0);
        out.extend_from_slice(d);
    }
    let pick = slices.iter().position(|s| s.0 == CPU_ARM64).unwrap_or(0);
    let sb = slices.swap_remove(pick).4;
    Ok((out, sb))
}

/// The blob at `slot` of a signature (SuperBlob).
pub fn blob_in(sb: &[u8], slot: u32) -> Option<&[u8]> {
    let be = |o: usize| sb.get(o..o + 4).map(|b| u32::from_be_bytes(b.try_into().unwrap()) as usize);
    if be(0)? != CSMAGIC_EMBEDDED_SIGNATURE as usize {
        return None;
    }
    for i in 0..be(8)?.min(64) {
        if be(12 + i * 8)? == slot as usize {
            let at = be(16 + i * 8)?;
            return sb.get(at..at.checked_add(be(at + 4)?)?);
        }
    }
    None
}

/// The XML entitlements in a signature (SuperBlob), if it has any.
pub fn entitlements_xml(sb: &[u8]) -> Option<String> {
    let b = blob_in(sb, SLOT_ENTITLEMENTS)?;
    if b.len() < 8 || be32(b, 0) != CSMAGIC_ENTITLEMENTS {
        return None;
    }
    Some(String::from_utf8_lossy(&b[8..]).into_owned())
}

/// A reader that knows where it is, to skip forward in a stream.
struct Tracked<'a> {
    inner: &'a mut dyn Read,
    pos: u64,
}

impl Tracked<'_> {
    fn skip_to(&mut self, to: u64) -> Result<(), String> {
        if to < self.pos {
            return Err("Mach-O parts out of order".into());
        }
        let n = std::io::copy(&mut (&mut *self.inner).take(to - self.pos), &mut std::io::sink())
            .map_err(|e| e.to_string())?;
        self.pos += n;
        if self.pos != to {
            return Err("the binary ends early".into());
        }
        Ok(())
    }

    fn read_bytes(&mut self, n: usize) -> Result<Vec<u8>, String> {
        let mut buf = vec![0; n];
        let got = read_full(self.inner, &mut buf).map_err(|e| e.to_string())?;
        self.pos += got as u64;
        if got != n {
            return Err("the binary ends early".into());
        }
        Ok(buf)
    }

    fn head(&mut self, len: u64) -> Result<Vec<u8>, String> {
        let head = read_head(self.inner, len)?;
        self.pos += head.len() as u64;
        Ok(head)
    }
}

/// What `read_signature` found.
pub struct Found {
    /// The signature (SuperBlob), None when the binary is not signed.
    pub signature: Option<Vec<u8>>,
    /// FairPlay-encrypted (an App Store binary never decrypted).
    pub encrypted: bool,
}

/// The signature of a Mach-O read as a stream of `len` bytes (its arm64
/// slice, else its first), without keeping the binary: its load commands
/// are read, the code skipped, the signature read.
pub fn read_signature(from: &mut dyn Read, len: u64) -> Result<Found, String> {
    let (head, signature) = read_signature_inner(from, len)?;
    Ok(Found { signature, encrypted: is_encrypted(&head) })
}

fn read_signature_inner(from: &mut dyn Read, len: u64) -> Result<(Vec<u8>, Option<Vec<u8>>), String> {
    let mut r = Tracked { inner: from, pos: 0 };
    let first = r.read_bytes(4.min(len as usize))?;
    let (base, slice_len, head) = if is_fat(&first) {
        let count = r.read_bytes(4)?;
        let count = be32(&count, 0) as usize;
        if count == 0 || count > 16 {
            return Err("bad fat header".into());
        }
        let arches = r.read_bytes(count * 20)?;
        let pick = (0..count).find(|i| be32(&arches, i * 20) == CPU_ARM64).unwrap_or(0);
        let (off, size) = (be32(&arches, pick * 20 + 8) as u64, be32(&arches, pick * 20 + 12) as u64);
        r.skip_to(off)?;
        (off, size, r.head(size)?)
    } else if is_thin(&first) {
        let head = read_head(&mut (&first[..]).chain(&mut *r.inner), len)?;
        r.pos = head.len() as u64;
        (0, len, head)
    } else {
        return Err("not a Mach-O".into());
    };
    let thin = Thin::parse(&head, slice_len)?;
    let Some((_, dataoff, datasize)) = thin.signature else { return Ok((head, None)) };
    let at = base + u64::from(dataoff);
    if at < r.pos {
        let start = u64::from(dataoff) as usize;
        let sb = head.get(start..start + datasize as usize).map(<[u8]>::to_vec);
        return Ok((head, sb));
    }
    r.skip_to(at)?;
    let sb = r.read_bytes(datasize as usize)?;
    Ok((head, Some(sb)))
}

/// The thin arm64 (else first) slice of a Mach-O in memory.
pub fn preferred_slice(data: &[u8]) -> Option<&[u8]> {
    if is_thin(data) {
        return Some(data);
    }
    let slices = fat_slices(data).ok()?;
    let (_, _, off, size, _) = slices.iter().find(|s| s.0 == CPU_ARM64).or(slices.first())?;
    data.get(*off..off + size)
}

/// The signature (SuperBlob) of a thin Mach-O in memory.
#[cfg(test)]
pub fn signature_of(thin: &[u8]) -> Option<&[u8]> {
    let (_, dataoff, datasize) = Thin::parse(thin, thin.len() as u64).ok()?.signature?;
    thin.get(dataoff as usize..dataoff as usize + datasize as usize)
}

/// A CodeDirectory's hash type, special slot count, hash offset, code
/// slot count and code limit.
#[cfg_attr(not(test), allow(dead_code))]
pub struct CdFields {
    pub hash: HashType,
    pub special_slots: usize,
    pub hash_offset: usize,
    pub code_slots: usize,
    pub code_limit: usize,
    pub page_size: usize,
}

pub fn cd_fields(cd: &[u8]) -> Option<CdFields> {
    if cd.len() < 0x58 || be32(cd, 0) != CSMAGIC_CODEDIRECTORY {
        return None;
    }
    Some(CdFields {
        hash: HashType::from_code(cd[37])?,
        special_slots: be32(cd, 24) as usize,
        hash_offset: be32(cd, 16) as usize,
        code_slots: be32(cd, 28) as usize,
        code_limit: be32(cd, 32) as usize,
        page_size: 1usize << cd[39],
    })
}

/// The hash a CodeDirectory has for special slot `n`.
pub fn special_slot(cd: &[u8], n: usize) -> Option<&[u8]> {
    let f = cd_fields(cd)?;
    if n == 0 || n > f.special_slots {
        return None;
    }
    let size = f.hash.size();
    let at = f.hash_offset.checked_sub(n * size)?;
    cd.get(at..at + size)
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    /// A thin arm64 executable: __TEXT (one section at 0x1000, a pattern)
    /// and an empty __LINKEDIT at the end, unsigned.
    pub fn macho(text: usize) -> Vec<u8> {
        let mut d = vec![0u8; text + 0x4000];
        let put32 = |d: &mut [u8], at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        let put64 = |d: &mut [u8], at: usize, v: u64| d[at..at + 8].copy_from_slice(&v.to_le_bytes());
        for (i, v) in [0xFEED_FACF, 0x0100_000C, 0, MH_EXECUTE, 2, 152 + 72, 0, 0].into_iter().enumerate() {
            put32(&mut d, i * 4, v);
        }
        let segment = |d: &mut Vec<u8>, at: usize, size: u32, name: &[u8], fileoff: u64, filesize: u64, nsects: u32| {
            put32(d, at, LC_SEGMENT_64);
            put32(d, at + 4, size);
            d[at + 8..at + 8 + name.len()].copy_from_slice(name);
            put64(d, at + 24, 0x1_0000_0000 + fileoff);
            put64(d, at + 32, filesize);
            put64(d, at + 40, fileoff);
            put64(d, at + 48, filesize);
            put32(d, at + 64, nsects);
        };
        segment(&mut d, 32, 152, b"__TEXT", 0, text as u64, 1);
        d[104..110].copy_from_slice(b"__text");
        d[120..126].copy_from_slice(b"__TEXT");
        put32(&mut d, 104 + 48, 0x1000);
        segment(&mut d, 184, 72, b"__LINKEDIT", text as u64, 0x4000, 0);
        for (i, b) in d[0x1000..text].iter_mut().enumerate() {
            *b = (i * 13 / 7) as u8;
        }
        d
    }

    /// `macho` with an LC_ENCRYPTION_INFO_64 saying FairPlay encrypted it.
    pub fn encrypted_macho() -> Vec<u8> {
        let mut m = macho(0x8000);
        let at = 32 + 224;
        for (i, v) in [LC_ENCRYPTION_INFO_64, 24, 0x4000, 0x4000, 1, 0].into_iter().enumerate() {
            m[at + i * 4..at + i * 4 + 4].copy_from_slice(&v.to_le_bytes());
        }
        m[16..20].copy_from_slice(&3u32.to_le_bytes());
        m[20..24].copy_from_slice(&(224u32 + 24).to_le_bytes());
        m
    }

    /// A thin 32-bit (armv7) dylib, as `macho` lays one out.
    pub fn macho32(text: usize) -> Vec<u8> {
        let mut d = vec![0u8; text + 0x1000];
        let put32 = |d: &mut [u8], at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_le_bytes());
        for (i, v) in [0xFEED_FACE, 12, 9, MH_DYLIB, 2, 124 + 56, 0].into_iter().enumerate() {
            put32(&mut d, i * 4, v);
        }
        let segment = |d: &mut Vec<u8>, at: usize, size: u32, name: &[u8], fileoff: u32, filesize: u32, nsects: u32| {
            put32(d, at, LC_SEGMENT);
            put32(d, at + 4, size);
            d[at + 8..at + 8 + name.len()].copy_from_slice(name);
            put32(d, at + 24, 0x4000 + fileoff);
            put32(d, at + 28, filesize);
            put32(d, at + 32, fileoff);
            put32(d, at + 36, filesize);
            put32(d, at + 48, nsects);
        };
        segment(&mut d, 28, 124, b"__TEXT", 0, text as u32, 1);
        d[84..90].copy_from_slice(b"__text");
        d[100..106].copy_from_slice(b"__TEXT");
        put32(&mut d, 84 + 40, 0x800);
        segment(&mut d, 152, 56, b"__LINKEDIT", text as u32, 0x1000, 0);
        for (i, b) in d[0x800..text].iter_mut().enumerate() {
            *b = (i * 5 / 3) as u8;
        }
        d
    }

    /// A self-signed identity, made here (no OpenSSL needed).
    pub fn identity() -> Identity {
        let (cert, key) = crate::testutil::self_signed("Apple Development: Test (ABCDE12345)", "TEAMID1234");
        Identity {
            leaf: cert,
            chain: vec![],
            key,
            team: "TEAMID1234".into(),
            common_name: "Apple Development: Test (ABCDE12345)".into(),
            signing_time: 1_790_000_000,
        }
    }

    /// The blob at `slot` of a signed thin binary's superblob.
    pub fn blob_at(signed: &[u8], slot: u32) -> Option<Vec<u8>> {
        blob_in(signature_of(signed)?, slot).map(<[u8]>::to_vec)
    }

    /// Every page hash of every CodeDirectory of a thin signed binary is its
    /// bytes', and the CMS signs the first one.
    pub fn assert_signed(m: &[u8], name: &str) {
        let sb = signature_of(m).unwrap_or_else(|| panic!("{name} is not signed"));
        for (slot, hash) in CD_SLOTS.iter().zip(HASHES) {
            let cd = blob_in(sb, *slot).unwrap_or_else(|| panic!("{name}: no CodeDirectory in slot {slot:#x}"));
            let f = cd_fields(cd).unwrap();
            assert_eq!(f.hash, hash, "{name}");
            assert_eq!(f.page_size, PAGE, "{name}");
            assert_eq!(f.code_slots, f.code_limit.div_ceil(PAGE), "{name}");
            let size = hash.size();
            for i in 0..f.code_slots {
                let page = &m[i * PAGE..((i + 1) * PAGE).min(f.code_limit)];
                assert_eq!(&cd[f.hash_offset + i * size..f.hash_offset + (i + 1) * size], &hash.digest(page)[..],
                           "{name} page {i}");
            }
            let req = blob_in(sb, SLOT_REQUIREMENTS).unwrap();
            assert_eq!(special_slot(cd, 2).unwrap(), &hash.digest(req)[..], "{name} requirements slot");
        }
        let cms = &blob_in(sb, SLOT_SIGNATURE).unwrap()[8..];
        let primary = blob_in(sb, SLOT_CODEDIRECTORY).unwrap();
        crate::testutil::verify_cms(cms, primary);
    }

    /// One pass gives a signature of the size its load command announces,
    /// page hashes of the final bytes (both digests), and a CMS that
    /// verifies.
    #[test]
    fn signature_in_one_pass() {
        let id = identity();
        let mut ent = Dictionary::new();
        ent.insert("get-task-allow".into(), Value::Boolean(true));
        let target = Target { identifier: "com.example.test", entitlements: Some(&ent), info_plist: Some(b"info"),
                              code_resources: Some(b"resources") };
        let macho = macho(0x4_8000);
        let mut ticked = 0;
        let (signed, sb) = sign_macho(&macho, &target, &id, &mut |n| ticked += n).unwrap();
        assert_eq!(ticked as usize, macho.len().div_ceil(PAGE) * PAGE);
        assert_eq!(signature_of(&signed).unwrap(), &sb[..]);
        let thin = Thin::parse(&signed, signed.len() as u64).unwrap();
        let (_, dataoff, datasize) = thin.signature.unwrap();
        assert_eq!(dataoff as usize, macho.len());
        assert_eq!(dataoff as usize + datasize as usize, signed.len());
        assert_eq!(thin.linkedit.fileoff + thin.linkedit.filesize, signed.len() as u64);
        assert_signed(&signed, "test");
        for (slot, hash) in CD_SLOTS.iter().zip(HASHES) {
            let cd = blob_at(&signed, *slot).unwrap();
            assert_eq!(special_slot(&cd, 1).unwrap(), &hash.digest(b"info")[..]);
            assert_eq!(special_slot(&cd, 3).unwrap(), &hash.digest(b"resources")[..]);
            let xml = blob_at(&signed, SLOT_ENTITLEMENTS).unwrap();
            assert_eq!(special_slot(&cd, 5).unwrap(), &hash.digest(&xml)[..]);
            // Main binary, get-task-allow: allow unsigned pages.
            assert_eq!(u64::from_be_bytes(cd[0x50..0x58].try_into().unwrap()), 0x11);
            assert_eq!(&cd[0x58..0x58 + 17], b"com.example.test\0");
        }
        assert!(entitlements_xml(&sb).unwrap().contains("get-task-allow"));
        // Signed again: same size, the old signature replaced.
        let (again, _) = sign_macho(&signed, &target, &id, &mut |_| {}).unwrap();
        assert_eq!(again.len(), signed.len());
        assert_signed(&again, "again");
        // Read back as a stream, as inspect_ipa does.
        assert_eq!(read_signature(&mut &signed[..], signed.len() as u64).unwrap().signature.unwrap(), sb);
        assert_eq!(read_signature(&mut &macho[..], macho.len() as u64).unwrap().signature, None);
    }

    /// A fat binary of a 32-bit and a 64-bit slice: both signed, each
    /// where its fat header says.
    #[test]
    fn fat_binaries_sign_every_slice() {
        let id = identity();
        let target = Target { identifier: "libx", entitlements: None, info_plist: None, code_resources: None };
        let (a, b) = (macho32(0x3000), macho(0x8000));
        let mut fat = Vec::new();
        for v in [0xCAFE_BABEu32, 2, 12, 9, 0x4000, a.len() as u32, 14, 0x0100_000C, 0, 0x8000, b.len() as u32, 14] {
            fat.extend_from_slice(&v.to_be_bytes());
        }
        fat.resize(0x4000, 0);
        fat.extend(&a);
        fat.resize(0x8000, 0);
        fat.extend(&b);
        assert!(signable_fat(&fat));
        let (signed, sb) = sign_macho(&fat, &target, &id, &mut |_| {}).unwrap();
        let slices = fat_slices(&signed).unwrap();
        assert_eq!(slices.len(), 2);
        for (i, (_, _, off, size, align)) in slices.iter().enumerate() {
            assert_eq!(off % (1 << align), 0);
            assert_signed(&signed[*off..off + size], &format!("slice {i}"));
        }
        let arm64 = preferred_slice(&signed).unwrap();
        assert_eq!(signature_of(arm64).unwrap(), &sb[..]);
        // The executable slice has the main-binary flag, the dylib none.
        let flags = |sb: &[u8]| u64::from_be_bytes(blob_in(sb, 0).unwrap()[0x50..0x58].try_into().unwrap());
        assert_eq!(flags(&sb), 1);
        let (_, _, off, size, _) = slices[0];
        assert_eq!(flags(signature_of(&signed[off..off + size]).unwrap()), 0);
        assert_eq!(read_signature(&mut &signed[..], signed.len() as u64).unwrap().signature.unwrap(), sb);
    }

    #[test]
    fn encrypted_binaries_are_refused() {
        let id = identity();
        let target = Target { identifier: "x", entitlements: None, info_plist: None, code_resources: None };
        let m = encrypted_macho();
        assert!(is_encrypted(&m));
        assert!(!is_encrypted(&macho(0x8000)));
        assert!(sign_macho(&m, &target, &id, &mut |_| {}).unwrap_err().contains("encrypted"));
    }

    #[test]
    fn der_entitlements_layout() {
        let mut ent = Dictionary::new();
        ent.insert("get-task-allow".into(), Value::Boolean(true));
        ent.insert("application-identifier".into(), Value::String("T.a".into()));
        let d = der_entitlements(&ent).unwrap();
        // [APPLICATION 16] { 1, [16] { {"application-identifier", "T.a"}, {"get-task-allow", true} } }
        assert_eq!(d[0], 0x70);
        let s = String::from_utf8_lossy(&d);
        assert!(s.find("application-identifier").unwrap() < s.find("get-task-allow").unwrap());
    }
}
