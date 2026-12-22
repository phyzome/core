//! Stem cache: `layer_audio` memoized on disk. A layer's pre-trim audio is a
//! pure function of the layer, the frame count, the beat length, the project
//! seed and the engine (this build and the math library it runs with). The
//! common trim, quantization and sum still run on every print, so a cached
//! print is the same bytes as a clean one.
//!
//! A listener must never hear audio that no longer matches the score. So every
//! byte used from an entry is checked against hashes in its header, anything
//! missing, short, damaged or mismatched is synthesized again and replaced,
//! and verify mode re-synthesizes every hit and fails on any difference.
use super::{Layer, Stereo, ahead::Ahead, effects::Meters, layer_audio, silent};
use crate::store::{self, MANIFEST};
use blake3::Hash;
use serde_json::{Value, json};
use std::{
    collections::{BTreeSet, HashSet},
    env,
    ffi::OsString,
    fs::{self, File},
    io::{self, Read, Seek, SeekFrom, Write},
    os::unix::fs::{DirBuilderExt, FileExt, MetadataExt, OpenOptionsExt},
    path::{Component, Path, PathBuf},
    sync::Arc,
    time::{Instant, SystemTime},
};

const FORMAT: u32 = 1;
const MAGIC: &[u8; 8] = b"PHYZSTEM";
/// Frames per hashed chunk (1 MiB of payload). A range read only needs to
/// read and check the chunks it touches.
const CHUNK: usize = 1 << 17;
/// Magic, format, chunk size, frames, key, meters, reserved.
const FIXED: usize = 72;
const DEFAULT_MAX_BYTES: u64 = 1_000_000_000;
const SUFFIX: &str = ".stem";
const TEMP: &str = ".phyzome-tmp-";
const LOCK: &str = "lock";
const TAG: &str = "CACHEDIR.TAG";
/// Marks a directory as ours. Backup tools that honour cache tags skip it, so
/// it must never be written into a directory holding anything else.
const TAG_TEXT: &str =
    "Signature: 8a477f597d28d172789f06886806bc55\n# PHYZOME stem cache. Safe to delete.\n";
/// Free space a store must leave on the cache's filesystem, so the cache never
/// takes room an export needs. A larger print raises it (`leave_room`).
const RESERVE: u64 = 1 << 30;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Mode {
    Off,
    On,
    Verify,
}

#[derive(Debug)]
struct Settings {
    mode: Mode,
    dir: Option<PathBuf>,
    max_bytes: u64,
    log: bool,
}

impl Settings {
    fn from_env() -> Result<Self, String> {
        Self::read(|name| env::var_os(name))
    }

    /// Unknown values are refused rather than guessed at.
    fn read(var: impl Fn(&str) -> Option<OsString>) -> Result<Self, String> {
        let text = |name: &str| {
            var(name)
                .map(|v| v.into_string().map_err(|_| format!("{name} must be UTF-8")))
                .transpose()
        };
        let mode = match text("PHYZOME_CACHE")?.as_deref() {
            None | Some("on") => Mode::On,
            Some("off") => Mode::Off,
            Some("verify") => Mode::Verify,
            Some(other) => {
                return Err(format!(
                    "PHYZOME_CACHE must be on, off or verify, not {other:?}"
                ));
            }
        };
        let log = match text("PHYZOME_CACHE_LOG")?.as_deref() {
            None | Some("0") => false,
            Some("1") => true,
            Some(other) => return Err(format!("PHYZOME_CACHE_LOG must be 0 or 1, not {other:?}")),
        };
        let max_bytes = match text("PHYZOME_CACHE_MAX_BYTES")? {
            None => DEFAULT_MAX_BYTES,
            Some(v) => v
                .parse()
                .ok()
                .filter(|_| v.bytes().all(|b| b.is_ascii_digit()))
                .ok_or(format!(
                    "PHYZOME_CACHE_MAX_BYTES must be a whole number of bytes, not {v:?}"
                ))?,
        };
        let dir = if let Some(dir) = var("PHYZOME_CACHE_DIR") {
            let dir = PathBuf::from(dir);
            if !dir.is_absolute() || dir.components().any(|c| c == Component::ParentDir) {
                return Err("PHYZOME_CACHE_DIR must be an absolute path without '..'".into());
            }
            Some(dir)
        } else {
            // As the XDG spec says, ignore an empty or relative XDG_CACHE_HOME.
            let base = |name| var(name).map(PathBuf::from).filter(|p| p.is_absolute());
            base("XDG_CACHE_HOME")
                .map(|p| p.join("phyzome"))
                .or_else(|| base("HOME").map(|p| p.join(".cache/phyzome")))
        };
        Ok(Self {
            mode,
            dir,
            max_bytes,
            log,
        })
    }
}

/// The real path `path` would have, resolving the part that exists.
fn resolve(path: &Path) -> io::Result<PathBuf> {
    let mut rest = vec![];
    let mut base = path;
    loop {
        match base.canonicalize() {
            Ok(real) => return Ok(rest.iter().rev().fold(real, |p, name| p.join(name))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                rest.push(base.file_name().ok_or(e)?);
                base = base.parent().ok_or(io::ErrorKind::NotFound)?;
            }
            Err(e) => return Err(e),
        }
    }
}

/// Nothing from the cache may appear in an export or beside a project file,
/// and eviction must never run in a directory that holds either.
fn overlap(dir: &Path, disjoint: &[&Path]) -> Result<Option<String>, String> {
    for path in disjoint {
        if path.starts_with(dir) || dir.starts_with(path) {
            return Err(format!(
                "cache directory {} overlaps {}; set PHYZOME_CACHE_DIR to a separate directory",
                dir.display(),
                path.display()
            ));
        }
    }
    for ancestor in dir.ancestors() {
        match store::exists(&ancestor.join(MANIFEST)) {
            Ok(false) => {}
            Ok(true) => {
                return Err(format!(
                    "refusing a cache directory inside an export: {}",
                    dir.display()
                ));
            }
            // Can't prove it is outside an export: don't use it at all.
            Err(e) => return Ok(Some(format!("cannot check {}: {e}", ancestor.display()))),
        }
    }
    Ok(None)
}

fn is_entry(name: &str) -> bool {
    name.strip_suffix(SUFFIX).is_some_and(|hex| {
        hex.len() == 64
            && hex
                .bytes()
                .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    })
}

fn name(key: &Hash) -> String {
    format!("{}{SUFFIX}", key.to_hex())
}

fn header_len(frames: usize) -> usize {
    FIXED + 32 * frames.div_ceil(CHUNK) + 32
}

fn entry_len(frames: usize) -> u64 {
    (header_len(frames) + frames * 8) as u64
}

/// Everything that identifies one layer's pre-trim audio. Other layers, the
/// title, sections and locks are deliberately absent.
fn key(engine: &[u8; 32], layer: &Layer, frames: usize, beat: f64, seed: u64) -> Hash {
    // Debug lists every field, including defaults the JSON form omits, and
    // tells `None` from `Some(default)` and -0.0 from 0.0. It prints floats with
    // the shortest digits that read back to the same bits. Its format may change
    // with the compiler, whose version is part of the engine.
    // The verified conversion hash already identifies every sample. Never
    // expand the shared PCM buffers as decimal text. The group comes after this.
    let mut key_layer = layer.clone();
    key_layer.group = None;
    for clip in &mut key_layer.clips {
        clip.samples = Default::default();
    }
    let layer = format!("{key_layer:?}");
    let mut hash = blake3::Hasher::new();
    hash.update(b"phyzome stem key\0");
    hash.update(&FORMAT.to_le_bytes());
    hash.update(engine);
    hash.update(&(layer.len() as u64).to_le_bytes());
    hash.update(layer.as_bytes());
    hash.update(&(frames as u64).to_le_bytes());
    hash.update(&beat.to_bits().to_le_bytes());
    hash.update(&seed.to_le_bytes());
    hash.finalize()
}

/// Identifies the code that makes the samples: the build revision from
/// `build.rs`, the executable itself, and the math library it runs with,
/// because libm computes `sin`, `exp` and `powf` at run time and picks
/// CPU-specific code paths. A cache must not be shared between machines.
/// Where the runtime cannot be identified the error makes the command run
/// uncached; there is never a constant fallback.
fn engine() -> io::Result<[u8; 32]> {
    identity(false).map(|(engine, _)| engine)
}

/// The engine and, for `cache status`, its inputs by name.
fn engine_with_inputs() -> io::Result<([u8; 32], Value)> {
    identity(true).map(|(engine, inputs)| (engine, inputs.into()))
}

fn identity(record: bool) -> io::Result<([u8; 32], Vec<Value>)> {
    let mut id = Identity {
        hash: blake3::Hasher::new(),
        inputs: record.then(Vec::new),
    };
    id.feed(b"phyzome stem engine 1\0");
    let build = env!("PHYZOME_ENGINE");
    id.feed(build.as_bytes());
    id.note("build", build.as_bytes(), Some(build));
    runtime(&mut id)?;
    Ok((
        *id.hash.finalize().as_bytes(),
        id.inputs.unwrap_or_default(),
    ))
}

/// The engine hash, and optionally each named input with a short digest of
/// its value, so two `cache status` outputs show which input changed (for
/// example across a reboot or an OS update). Values are shown only where they
/// cannot be private: the build, the CPU model and the OS build.
struct Identity {
    hash: blake3::Hasher,
    inputs: Option<Vec<Value>>,
}

impl Identity {
    /// Bytes for the engine hash.
    fn feed(&mut self, bytes: &[u8]) {
        self.hash.update(bytes);
    }

    /// Length-prefixed bytes for the engine hash.
    #[cfg(target_os = "macos")]
    fn part(&mut self, bytes: &[u8]) {
        self.feed(&(bytes.len() as u64).to_le_bytes());
        self.feed(bytes);
    }

    /// Record one input for `cache status`. Never changes the engine.
    fn note(&mut self, name: &str, value: &[u8], shown: Option<&str>) {
        if let Some(inputs) = &mut self.inputs {
            let digest = blake3::hash(value).to_hex();
            let mut input = json!({"name": name, "digest": &digest[..16]});
            if let Some(shown) = shown {
                input["value"] = shown.into();
            }
            inputs.push(input);
        }
    }
}

/// Linux: the running executable, every shared library mapped into this
/// process, the CPU and glibc's tunables.
#[cfg(target_os = "linux")]
fn runtime(id: &mut Identity) -> io::Result<()> {
    let data = fs::read("/proc/self/exe")?;
    id.feed(&data);
    id.note("executable", &data, None);
    let exe = fs::read_link("/proc/self/exe")?;
    let maps = fs::read_to_string("/proc/self/maps")?;
    let mut files = BTreeSet::new();
    for line in maps.lines() {
        // The address, permission, offset, device and inode fields hold no '/'.
        let Some(path) = line.find('/').map(|i| &line[i..]) else {
            continue;
        };
        if Path::new(path) == exe {
            continue;
        }
        if path.ends_with(" (deleted)") {
            return Err(io::Error::other(format!(
                "mapped file was replaced: {path}"
            )));
        }
        files.insert(path.to_owned());
    }
    for path in files {
        let data = fs::read(&path)?;
        id.feed(&(path.len() as u64).to_le_bytes());
        id.feed(path.as_bytes());
        id.feed(&data);
        // System library paths are not private; anything else is not shown.
        let shown = ["/usr/", "/lib"].iter().any(|p| path.starts_with(p));
        id.note(
            &format!("library {}", if shown { &path } else { "(outside /usr)" }),
            &data,
            None,
        );
    }
    let info = fs::read_to_string("/proc/cpuinfo")?;
    let cpu = cpu(&info).ok_or_else(|| io::Error::other("no CPU feature list in /proc/cpuinfo"))?;
    id.feed(cpu.as_bytes());
    let model = cpu
        .lines()
        .find(|l| l.starts_with("model name"))
        .or_else(|| cpu.lines().next())
        .and_then(|l| l.split_once(':'))
        .map(|(_, v)| v.trim());
    id.note("cpu", cpu.as_bytes(), model);
    let tunables = env::var_os("GLIBC_TUNABLES").unwrap_or_default();
    id.feed(tunables.as_encoded_bytes());
    id.note("GLIBC_TUNABLES", tunables.as_encoded_bytes(), None);
    Ok(())
}

/// Where the dyld shared cache lives: since macOS 13 in the OS cryptex, before
/// that in /System/Library/dyld. Either may be missing; on recent macOS only
/// the first exists.
#[cfg(target_os = "macos")]
const SHARED_CACHE_DIRS: [&str; 2] = [
    "/System/Volumes/Preboot/Cryptexes/OS/System/Library/dyld",
    "/System/Library/dyld",
];

/// The `dyld_shared_cache_*` files of each directory, as "name inode size
/// mtime" lines: on Apple silicon the arm64e cache and the x86_64 one used
/// under Rosetta, each with its numbered subcaches and `.map` (not the
/// `aot_shared_cache.*` files, which are Rosetta's translations). A missing
/// directory is skipped; any other error is returned.
///
/// At least one file must be found: on a real Mac one exists, so its absence
/// means the layout changed, and the identity would otherwise narrow silently
/// to the version strings. Requiring it instead makes every command run
/// uncached, with this reason in the log and in `cache status`, until the new
/// location is added here. Safe either way, but visible.
///
/// Inode and mtime are kept because they change when the files are replaced.
/// They are not expected to change at boot: the files are installed with the
/// system and their dates predate a boot, so a boot does not recreate them.
/// `cache status` lists each input's digest, so a change can be traced.
#[cfg(any(target_os = "macos", test))]
fn shared_caches(dirs: &[&str]) -> io::Result<Vec<(String, Vec<String>)>> {
    let mut found = vec![];
    for dir in dirs {
        let mut caches = BTreeSet::new();
        match fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries {
                    let entry = entry?;
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with("dyld_shared_cache_") {
                        let meta = entry.metadata()?;
                        let mtime = (meta.mtime(), meta.mtime_nsec());
                        caches.insert(format!("{name} {} {} {mtime:?}", meta.ino(), meta.len()));
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {}
            Err(e) => return Err(io::Error::other(format!("{dir}: {e}"))),
        }
        found.push((dir.to_string(), caches.into_iter().collect::<Vec<_>>()));
    }
    if found.iter().all(|(_, caches)| caches.is_empty()) {
        return Err(io::Error::other(format!(
            "no dyld_shared_cache_* file in {}",
            dirs.join(" or ")
        )));
    }
    Ok(found)
}

/// macOS keeps libm (`libsystem_m`) in the dyld shared cache, not in a file
/// that can be hashed, so the system libraries are identified by what changes
/// whenever they do: the OS build and kernel version, the system version files
/// (including a security response's), and the identity of the shared cache
/// files themselves. Then the executable's bytes, the CPU, and any `DYLD_*`
/// variable, which can load other libraries. A release links only system
/// libraries (the Mac build script checks), so nothing else is mapped.
///
/// Cost: one read of the executable (as on Linux), a few `sysctl` calls, two
/// small files and one directory listing. Weak points: the executable is
/// found by path, so a binary replaced after this process started is hashed
/// instead of the running one (its build revision above still differs unless
/// it is the same source and toolchain); and a system update that changed
/// libm without changing any of these would reuse stale entries. `verify`
/// mode catches both.
#[cfg(target_os = "macos")]
fn runtime(id: &mut Identity) -> io::Result<()> {
    id.feed(b"macos\0");
    let data = fs::read(env::current_exe()?)?;
    id.feed(&data);
    id.note("executable", &data, None);
    // The OS build and the CPU must be known; the rest only narrows further.
    // Only the OS build and version, the CPU model and the machine are shown.
    for (name, required, shown) in [
        ("kern.osversion", true, true),
        ("kern.version", true, false),
        ("machdep.cpu.brand_string", true, true),
        ("hw.cpufamily", true, false),
        ("kern.osproductversion", false, true),
        ("hw.machine", false, true),
        ("hw.cputype", false, false),
        ("hw.cpusubtype", false, false),
    ] {
        id.part(name.as_bytes());
        match sysctl(name) {
            Ok(value) => {
                id.part(&value);
                let text = String::from_utf8_lossy(&value);
                let text = text.trim_end_matches('\0');
                id.note(name, &value, shown.then_some(text));
            }
            Err(e) if required => return Err(io::Error::other(format!("sysctl {name}: {e}"))),
            Err(_) => {
                id.part(b"absent");
                id.note(name, b"absent", Some("absent"));
            }
        }
    }
    for path in [
        "/System/Library/CoreServices/SystemVersion.plist",
        "/System/Cryptexes/OS/System/Library/CoreServices/SystemVersion.plist",
    ] {
        id.part(path.as_bytes());
        match fs::read(path) {
            Ok(bytes) => {
                id.part(&bytes);
                id.note(path, &bytes, None);
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                id.part(b"absent");
                id.note(path, b"absent", Some("absent"));
            }
            Err(e) => return Err(io::Error::other(format!("{path}: {e}"))),
        }
    }
    // The shared cache's files are replaced by every system update.
    for (dir, caches) in shared_caches(&SHARED_CACHE_DIRS)? {
        id.part(dir.as_bytes());
        for line in &caches {
            id.part(line.as_bytes());
        }
        let count = format!("{} files", caches.len());
        id.note(&dir, caches.join("\n").as_bytes(), Some(&count));
    }
    let mut dyld: Vec<_> = env::vars_os()
        .filter(|(k, _)| k.as_encoded_bytes().starts_with(b"DYLD_"))
        .collect();
    dyld.sort();
    let mut all = vec![];
    for (key, value) in &dyld {
        id.part(key.as_encoded_bytes());
        id.part(value.as_encoded_bytes());
        all.extend_from_slice(key.as_encoded_bytes());
        all.push(b'=');
        all.extend_from_slice(value.as_encoded_bytes());
        all.push(0);
    }
    let count = format!("{} set", dyld.len());
    id.note("DYLD_* variables", &all, Some(&count));
    Ok(())
}

/// One `sysctlbyname` value, as raw bytes.
#[cfg(target_os = "macos")]
fn sysctl(name: &str) -> io::Result<Vec<u8>> {
    use std::ffi::{CString, c_char, c_int, c_void};
    unsafe extern "C" {
        fn sysctlbyname(
            name: *const c_char,
            old: *mut c_void,
            old_len: *mut usize,
            new: *mut c_void,
            new_len: usize,
        ) -> c_int;
    }
    let name = CString::new(name)?;
    let mut len = 0;
    // SAFETY: a NUL-terminated name and a null buffer: the call only writes
    // the value's size to `len`.
    if unsafe {
        sysctlbyname(
            name.as_ptr(),
            std::ptr::null_mut(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    let mut value = vec![0u8; len];
    // SAFETY: `value` has room for `len` bytes, and the call writes at most
    // `len` bytes and stores the number written back in `len`.
    if unsafe {
        sysctlbyname(
            name.as_ptr(),
            value.as_mut_ptr().cast(),
            &mut len,
            std::ptr::null_mut(),
            0,
        )
    } != 0
    {
        return Err(io::Error::last_os_error());
    }
    value.truncate(len);
    Ok(value)
}

/// Elsewhere the math library is unknown: always run uncached.
#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn runtime(_: &mut Identity) -> io::Result<()> {
    Err(io::Error::other(
        "no engine identity for this operating system",
    ))
}

/// The CPU's identity and feature list, which decide libm's code paths. x86
/// lists "flags", Arm "Features". Without either the CPU can't be told apart.
#[cfg(any(target_os = "linux", test))]
fn cpu(info: &str) -> Option<String> {
    let field = |name: &str| {
        info.lines()
            .find(|l| l.split(':').next().is_some_and(|k| k.trim() == name))
    };
    let features = field("flags").or_else(|| field("Features"))?;
    let mut lines: Vec<&str> = [
        "vendor_id",
        "model name",
        "CPU implementer",
        "CPU architecture",
        "CPU variant",
        "CPU part",
    ]
    .into_iter()
    .filter_map(field)
    .collect();
    lines.push(features);
    Some(lines.join("\n"))
}

fn write_entry(file: &mut File, key: &Hash, audio: &[Stereo], meters: &Meters) -> io::Result<()> {
    let mut header = Vec::with_capacity(header_len(audio.len()));
    header.extend_from_slice(MAGIC);
    header.extend_from_slice(&FORMAT.to_le_bytes());
    header.extend_from_slice(&(CHUNK as u32).to_le_bytes());
    header.extend_from_slice(&(audio.len() as u64).to_le_bytes());
    header.extend_from_slice(key.as_bytes());
    for bits in meters.to_bits() {
        header.extend_from_slice(&bits.to_le_bytes());
    }
    header.extend_from_slice(&[0; 4]);
    debug_assert_eq!(header.len(), FIXED);
    file.seek(SeekFrom::Start(header_len(audio.len()) as u64))?;
    let mut buf = Vec::with_capacity(CHUNK * 8);
    for chunk in audio.chunks(CHUNK) {
        buf.clear();
        for x in chunk.iter().flatten() {
            buf.extend_from_slice(&x.to_le_bytes());
        }
        header.extend_from_slice(blake3::hash(&buf).as_bytes());
        file.write_all(&buf)?;
    }
    let digest = blake3::hash(&header);
    header.extend_from_slice(digest.as_bytes());
    file.write_all_at(&header, 0)
}

/// Read and check a whole entry. Any error means: do not use it.
fn read_entry(file: &mut File, key: &Hash, frames: usize) -> Result<(Vec<Stereo>, Meters), String> {
    let meta = file.metadata().map_err(|e| format!("stat: {e}"))?;
    if !meta.is_file() {
        return Err("not a regular file".into());
    }
    if meta.len() != entry_len(frames) {
        return Err(format!(
            "size {} bytes, expected {}",
            meta.len(),
            entry_len(frames)
        ));
    }
    let mut header = vec![0; header_len(frames)];
    file.read_exact(&mut header)
        .map_err(|e| format!("read header: {e}"))?;
    let (body, digest) = header.split_at(header.len() - 32);
    if blake3::hash(body).as_bytes()[..] != digest[..] {
        return Err("header hash mismatch".into());
    }
    let field = |at: usize, len: usize| &body[at..at + len];
    let u32_at = |at| u32::from_le_bytes(field(at, 4).try_into().unwrap());
    if field(0, 8) != MAGIC || u32_at(8) != FORMAT || u32_at(12) != CHUNK as u32 {
        return Err("unknown entry format".into());
    }
    let stored = u64::from_le_bytes(field(16, 8).try_into().unwrap());
    if stored != frames as u64 {
        return Err(format!("entry has {stored} frames, expected {frames}"));
    }
    if field(24, 32) != key.as_bytes() {
        return Err("entry key does not match its name".into());
    }
    let meters = Meters::from_bits([u32_at(56), u32_at(60), u32_at(64)]);
    let mut audio = Vec::with_capacity(frames);
    let mut buf = vec![0; CHUNK * 8];
    for (i, digest) in body[FIXED..].as_chunks::<32>().0.iter().enumerate() {
        let bytes = &mut buf[..(frames - i * CHUNK).min(CHUNK) * 8];
        file.read_exact(bytes)
            .map_err(|e| format!("read chunk {i}: {e}"))?;
        if blake3::hash(bytes).as_bytes() != digest {
            return Err(format!("payload hash mismatch in chunk {i}"));
        }
        audio.extend(
            bytes
                .as_chunks::<8>()
                .0
                .iter()
                .map(|&[a, b, c, d, e, f, g, h]| {
                    [
                        f32::from_le_bytes([a, b, c, d]),
                        f32::from_le_bytes([e, f, g, h]),
                    ]
                }),
        );
    }
    Ok((audio, meters))
}

/// Never follow a link, and never block opening a FIFO or device: the
/// regular-file check in `read_entry` then rejects it.
fn no_follow_no_block() -> i32 {
    (rustix::fs::OFlags::NOFOLLOW | rustix::fs::OFlags::NONBLOCK).bits() as i32
}

fn open_entry(path: &Path) -> io::Result<File> {
    File::options()
        .read(true)
        .custom_flags(no_follow_no_block())
        .open(path)
}

/// Where two results differ, if they do, compared bit for bit.
fn difference(a: &(Vec<Stereo>, Meters), b: &(Vec<Stereo>, Meters)) -> Option<String> {
    if a.0.len() != b.0.len() {
        return Some(format!("{} frames against {}", a.0.len(), b.0.len()));
    }
    let bits = |x: &Stereo| x.map(f32::to_bits);
    if let Some(i) = a.0.iter().zip(&b.0).position(|(x, y)| bits(x) != bits(y)) {
        return Some(format!("first difference at frame {i}"));
    }
    (a.1.to_bits() != b.1.to_bits()).then(|| "meters differ".into())
}

fn lock(dir: &Path) -> io::Result<File> {
    let file = File::options()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(no_follow_no_block())
        .open(dir.join(LOCK))?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::other("lock is not a regular file"));
    }
    file.lock()?;
    Ok(file)
}

/// The effective user ID, from the system call: macOS has no /proc.
fn euid() -> io::Result<u32> {
    Ok(rustix::process::geteuid().as_raw())
}

/// What an existing directory is to the cache.
#[derive(Debug, PartialEq)]
enum Claim {
    /// Private to this user and tagged by PHYZOME.
    Ours,
    /// Private to this user and empty: may be tagged and used.
    Empty,
    /// Must not be used or written to, for this reason.
    Refused(String),
}

/// Only a directory private to this user may hold the cache: anyone who can
/// write there could plant a consistent entry with the wrong audio. And only
/// an empty or already tagged one: a cache tag in a directory holding other
/// files would hide them from backups.
fn claim(dir: &Path, euid: u32) -> Claim {
    let refuse = |why: String| Claim::Refused(why);
    let meta = match fs::symlink_metadata(dir) {
        Ok(meta) => meta,
        Err(e) => return refuse(e.to_string()),
    };
    if !meta.is_dir() {
        return refuse("not a directory".into());
    }
    if meta.uid() != euid {
        return refuse(format!("owned by uid {}, not uid {euid}", meta.uid()));
    }
    if meta.mode() & 0o022 != 0 {
        return refuse(format!(
            "writable by group or others (mode {:o})",
            meta.mode() & 0o7777
        ));
    }
    match store::exists(&dir.join(TAG)) {
        Ok(true) => match store::read(&dir.join(TAG), 4096) {
            Ok(text) if text == TAG_TEXT.as_bytes() => Claim::Ours,
            Ok(_) => refuse("its CACHEDIR.TAG was not written by PHYZOME".into()),
            Err(e) => refuse(format!("CACHEDIR.TAG: {e}")),
        },
        Ok(false) => match fs::read_dir(dir).map(|mut entries| entries.next().is_none()) {
            Ok(true) => Claim::Empty,
            Ok(false) => refuse("not empty and not a PHYZOME cache directory".into()),
            Err(e) => refuse(e.to_string()),
        },
        Err(e) => refuse(e),
    }
}

/// Tag atomically, so another process never reads a partial tag.
fn write_tag(dir: &Path) -> io::Result<()> {
    let mut tmp = tempfile::Builder::new().prefix(TEMP).tempfile_in(dir)?;
    tmp.write_all(TAG_TEXT.as_bytes())?;
    tmp.persist(dir.join(TAG)).map_err(|e| e.error)?;
    Ok(())
}

/// Totals for the files directly in the cache directory.
#[derive(Default)]
struct Usage {
    bytes: u64,
    entries: Vec<(SystemTime, String, u64)>,
    temps: Vec<(String, u64)>,
}

fn usage(dir: &Path) -> io::Result<Usage> {
    let mut usage = Usage::default();
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        // A reader may remove a damaged entry without the lock.
        let meta = match entry.metadata() {
            Err(e) if e.kind() == io::ErrorKind::NotFound => continue,
            meta => meta?,
        };
        if !meta.is_file() {
            continue;
        }
        let name = entry.file_name().to_string_lossy().into_owned();
        usage.bytes += meta.len();
        if name.starts_with(TEMP) {
            usage.temps.push((name, meta.len()));
        } else if is_entry(&name) {
            usage.entries.push((meta.modified()?, name, meta.len()));
        }
    }
    usage.entries.sort();
    Ok(usage)
}

/// One command's use of the cache.
pub(crate) struct Stems {
    mode: Mode,
    log: bool,
    max_bytes: u64,
    dir: Option<PathBuf>,
    engine: Option<[u8; 32]>,
    /// Entries this process read or wrote. Never evicted by it.
    used: HashSet<String>,
    layers: Vec<Value>,
    notes: Vec<String>,
    evicted: usize,
    temps_removed: usize,
    engine_ms: f64,
    /// Free space each store must leave on the cache's filesystem.
    reserve: u64,
    /// Where each layer's audio came from, in every mode, for a command's
    /// own response. Kept apart from the log, which is empty when off.
    sources: Vec<(String, Source)>,
    /// Layers other threads synthesize for the print under way.
    ahead: Option<Arc<Ahead>>,
}

/// Where a layer's audio came from. A layer synthesized in this command and
/// read back in the second pass was synthesized: the larger value wins.
#[derive(Clone, Copy, PartialEq, PartialOrd)]
enum Source {
    Silent,
    Reused,
    Synthesized,
}

fn millis(since: Instant) -> f64 {
    (since.elapsed().as_secs_f64() * 1e4).round() / 10.
}

fn window_peak(chunk: &[Stereo]) -> io::Result<Stereo> {
    let mut peak = [0f32; 2];
    for frame in chunk {
        for c in 0..2 {
            if !frame[c].is_finite() {
                return Err(io::Error::other("non-finite layer level"));
            }
            peak[c] = peak[c].max(frame[c].abs());
        }
    }
    Ok(peak)
}

impl Stems {
    /// The exact v0.3 path: no cache, no environment.
    pub(crate) fn off() -> Self {
        Self {
            mode: Mode::Off,
            log: false,
            max_bytes: 0,
            dir: None,
            engine: None,
            used: HashSet::new(),
            layers: vec![],
            notes: vec![],
            evicted: 0,
            temps_removed: 0,
            engine_ms: 0.,
            reserve: RESERVE,
            sources: vec![],
            ahead: None,
        }
    }

    /// Before a print of this many bytes.
    pub(super) fn leave_room(&mut self, bytes: u64) {
        if bytes > RESERVE {
            self.reserve = self.reserve.max(bytes);
        }
    }

    fn source(&mut self, layer: &Layer, source: Source) {
        match self.sources.iter_mut().find(|(id, _)| *id == layer.id) {
            Some((_, seen)) if *seen < source => *seen = source,
            Some(_) => {}
            None => self.sources.push((layer.id.clone(), source)),
        }
    }

    /// Layer ids by where their audio came from in this command, in the
    /// order first asked for: `synthesized`, `reused` (read from the cache and
    /// checked) and `silent` (nothing to synthesize).
    pub(crate) fn sources(&self) -> Value {
        let ids = |kind| {
            self.sources
                .iter()
                .filter(|(_, s)| *s == kind)
                .map(|(id, _)| id.as_str())
                .collect::<Vec<_>>()
        };
        json!({
            "synthesized": ids(Source::Synthesized),
            "reused": ids(Source::Reused),
            "silent": ids(Source::Silent),
        })
    }

    /// `sources`, then forget them: an A/B audition reports each version's.
    pub(crate) fn take_sources(&mut self) -> Value {
        let sources = self.sources();
        self.sources.clear();
        sources
    }

    /// Open the cache configured by the environment. `disjoint` lists the real
    /// paths of the project and the output, which the cache must not overlap.
    pub(crate) fn open(disjoint: &[&Path]) -> Result<Self, String> {
        Self::with(Settings::from_env()?, disjoint)
    }

    fn with(settings: Settings, disjoint: &[&Path]) -> Result<Self, String> {
        let mut stems = Self {
            mode: settings.mode,
            log: settings.log,
            max_bytes: settings.max_bytes,
            ..Self::off()
        };
        if stems.mode == Mode::Off {
            return Ok(stems);
        }
        let Some(dir) = settings.dir else {
            stems.notes.push(
                "no cache location (PHYZOME_CACHE_DIR, XDG_CACHE_HOME and HOME unset); uncached"
                    .into(),
            );
            return Ok(stems);
        };
        match prepare(&dir, disjoint)? {
            Ok(dir) => stems.dir = Some(dir),
            Err(e) => stems.notes.push(format!(
                "cache directory {} unavailable ({e}); uncached",
                dir.display()
            )),
        }
        Ok(stems)
    }

    fn engine(&mut self) -> Option<[u8; 32]> {
        if self.engine.is_none() {
            let started = Instant::now();
            let engine = engine();
            self.engine_ms = millis(started);
            match engine {
                Ok(engine) => self.engine = Some(engine),
                Err(e) => {
                    self.notes
                        .push(format!("cannot identify the engine ({e}); uncached"));
                    self.dir = None;
                }
            }
        }
        self.engine
    }

    fn record(&mut self, mut event: Value, result: &str, started: Instant) {
        event["result"] = result.into();
        event["ms"] = millis(started).into();
        self.layers.push(event);
    }

    /// Of these layers, asked for in this order, those that `layer_audio` will
    /// have to synthesize, as far as the names in the directory tell. A layer
    /// asked for twice is read back the second time where there is a cache. An
    /// entry that turns out damaged is not in the list, and is made when asked.
    pub(super) fn missing<'a>(
        &mut self,
        asked: impl Iterator<Item = &'a Layer>,
        frames: usize,
        beat: f64,
        seed: u64,
    ) -> Vec<&'a Layer> {
        let mut asked: Vec<_> = asked.filter(|l| !silent(l, beat)).collect();
        if asked.is_empty() || self.mode != Mode::On || self.dir.is_none() {
            return asked;
        }
        let Some((engine, dir)) = self.engine().zip(self.dir.clone()) else {
            return asked;
        };
        let mut seen = HashSet::new();
        asked.retain(|l| {
            seen.insert(l.id.as_str())
                && !dir
                    .join(name(&key(&engine, l, frames, beat, seed)))
                    .exists()
        });
        asked
    }

    /// Until this is called with None, layers come from `ahead` where it has them.
    pub(super) fn make_ahead(&mut self, ahead: Option<Arc<Ahead>>) {
        self.ahead = ahead;
    }

    /// `layer_audio`, from the cache when a checked entry exists.
    pub(super) fn layer_audio(
        &mut self,
        layer: &Layer,
        frames: usize,
        beat: f64,
        seed: u64,
        pass: usize,
    ) -> io::Result<(Vec<Stereo>, Meters)> {
        self.cached(layer, frames, beat, seed, Some(pass))
    }

    /// A distinct key domain lets compact stereo peaks share the checked
    /// entry format, size cap, locks, verification and eviction policy.
    pub(super) fn outline(
        &mut self,
        layer: &Layer,
        frames: usize,
        beat: f64,
        seed: u64,
    ) -> io::Result<Vec<Stereo>> {
        self.cached(layer, frames, beat, seed, None).map(|x| x.0)
    }

    fn cached(
        &mut self,
        layer: &Layer,
        frames: usize,
        beat: f64,
        seed: u64,
        pass: Option<usize>,
    ) -> io::Result<(Vec<Stereo>, Meters)> {
        // Muted, empty or zero-gain layers cost nothing and would waste an entry.
        let quiet = silent(layer, beat);
        let windows = frames.div_ceil(super::RATE);
        let ahead = self.ahead.clone();
        let generate = || {
            if pass.is_none() && quiet {
                return Ok((vec![[0.; 2]; windows], Meters::default()));
            }
            let made = ahead.as_ref().and_then(|a| a.take(&layer.id));
            let (audio, meters) = made.unwrap_or_else(|| layer_audio(layer, frames, beat, seed));
            if pass.is_some() {
                return Ok((audio, meters));
            }
            let peaks = audio
                .chunks(super::RATE)
                .map(window_peak)
                .collect::<io::Result<_>>()?;
            Ok((peaks, meters))
        };
        if self.mode == Mode::Off {
            let source = if quiet {
                Source::Silent
            } else {
                Source::Synthesized
            };
            self.source(layer, source);
            return generate();
        }
        // Engine identity is a command cost, not part of the first layer.
        let engine = if !quiet && self.dir.is_some() {
            self.engine()
        } else {
            None
        };
        let started = Instant::now();
        let mut event = match pass {
            Some(pass) => json!({"layer": layer.id, "pass": pass}),
            None => json!({"layer": layer.id, "kind":"outline"}),
        };
        if quiet {
            self.source(layer, Source::Silent);
            self.record(event, "silent", started);
            return generate();
        }
        let Some((dir, engine)) = self.dir.clone().zip(engine) else {
            let fresh = generate()?;
            self.source(layer, Source::Synthesized);
            self.record(event, "uncached", started);
            return Ok(fresh);
        };
        let key = key(&engine, layer, frames, beat, seed);
        let (key, count) = if pass.is_none() {
            (
                Hash::from_bytes(blake3::derive_key(
                    "phyzome isolated stereo peaks v1",
                    key.as_bytes(),
                )),
                windows,
            )
        } else {
            (key, frames)
        };
        let name = name(&key);
        let path = dir.join(&name);
        event["key"] = key.to_hex().as_str().into();
        let found = match open_entry(&path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(format!("open: {e}"))),
            Ok(mut file) => {
                let found = read_entry(&mut file, &key, count);
                if found.is_ok() {
                    self.used.insert(name.clone());
                    if let Err(e) = file.set_modified(SystemTime::now()) {
                        self.notes.push(format!("cannot mark {name} as used: {e}"));
                    }
                }
                Some(found)
            }
        };
        match found {
            Some(Ok(cached)) => {
                if self.mode == Mode::Verify {
                    let fresh = generate()?;
                    if let Some(diff) = difference(&cached, &fresh) {
                        return Err(io::Error::other(format!(
                            "cache verify failed: layer {} entry {} differs from a fresh synthesis ({diff}) in {}",
                            layer.id,
                            key.to_hex(),
                            dir.display()
                        )));
                    }
                    event["verified"] = true.into();
                }
                self.source(layer, Source::Reused);
                self.record(event, "hit", started);
                return Ok(cached);
            }
            None => {}
            Some(Err(reason)) => {
                event["reason"] = reason.into();
                // Never leave a damaged entry for the next reader.
                let _ = fs::remove_file(&path);
            }
        }
        let fresh = generate()?;
        let stored = match self.store(&dir, &key, &name, &fresh) {
            Ok(stored) => stored,
            Err(e) => {
                self.notes
                    .push(format!("could not store {} ({e}); continuing", layer.id));
                false
            }
        };
        event["stored"] = stored.into();
        self.source(layer, Source::Synthesized);
        let result = if event.get("reason").is_some() {
            "rejected"
        } else {
            "miss"
        };
        self.record(event, result, started);
        Ok(fresh)
    }

    /// Write one entry atomically. False when it cannot fit under the cap
    /// without evicting an entry this process has used.
    fn store(
        &mut self,
        dir: &Path,
        key: &Hash,
        name: &str,
        (audio, meters): &(Vec<Stereo>, Meters),
    ) -> io::Result<bool> {
        // Writers hold the lock, so a temp file seen under it was abandoned.
        let _lock = lock(dir)?;
        let size = entry_len(audio.len());
        // An export written after this entry must not run out of room.
        match rustix::fs::statvfs(dir) {
            Ok(fs) if fs.f_bavail.saturating_mul(fs.f_frsize) >= size + self.reserve => {}
            Ok(fs) => {
                self.notes.push(format!(
                    "not stored: {} bytes free, keeping {} for exports",
                    fs.f_bavail.saturating_mul(fs.f_frsize),
                    self.reserve
                ));
                return Ok(false);
            }
            Err(e) => {
                self.notes
                    .push(format!("not stored: cannot check free space ({e})"));
                return Ok(false);
            }
        }
        if !self.trim(dir, size)? {
            return Ok(false);
        }
        let mut tmp = tempfile::Builder::new().prefix(TEMP).tempfile_in(dir)?;
        write_entry(tmp.as_file_mut(), key, audio, meters)?;
        tmp.persist(dir.join(name)).map_err(|e| e.error)?;
        self.used.insert(name.to_owned());
        Ok(true)
    }

    /// Evict least recently used entries until `incoming` more bytes fit.
    /// Call with the lock held.
    fn trim(&mut self, dir: &Path, incoming: u64) -> io::Result<bool> {
        let usage = usage(dir)?;
        let mut total = usage.bytes;
        for (temp, len) in usage.temps {
            if fs::remove_file(dir.join(temp)).is_ok() {
                total -= len;
                self.temps_removed += 1;
            }
        }
        // Evict nothing unless that is enough: entries this run uses stay.
        let excess = (total + incoming).saturating_sub(self.max_bytes);
        let evictable: u64 = usage
            .entries
            .iter()
            .filter(|(_, name, _)| !self.used.contains(name))
            .map(|e| e.2)
            .sum();
        if evictable < excess {
            return Ok(false);
        }
        for (_, name, len) in usage.entries {
            if total + incoming <= self.max_bytes {
                break;
            }
            if self.used.contains(&name) {
                continue;
            }
            match fs::remove_file(dir.join(&name)) {
                Ok(()) => self.evicted += 1,
                Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                Err(e) => return Err(e),
            }
            total -= len;
        }
        Ok(total + incoming <= self.max_bytes)
    }

    /// Keep the directory under the cap and return the log line, if asked for.
    pub(crate) fn finish(mut self) -> Option<String> {
        if let Some(dir) = self.dir.clone()
            && let Err(e) = lock(&dir).and_then(|_lock| self.trim(&dir, 0))
        {
            self.notes.push(format!("could not trim the cache: {e}"));
        }
        if !self.log {
            return None;
        }
        let mut synthesized: Vec<&str> = vec![];
        for event in &self.layers {
            if matches!(
                event["result"].as_str(),
                Some("miss" | "rejected" | "uncached")
            ) {
                let id = event["layer"].as_str().unwrap();
                if !synthesized.contains(&id) {
                    synthesized.push(id);
                }
            }
        }
        let hits = self.layers.iter().filter(|e| e["result"] == "hit").count();
        Some(
            json!({"phyzome_cache": {
                "mode": format!("{:?}", self.mode).to_lowercase(),
                "dir": self.dir.as_ref().map(|d| d.display().to_string()),
                "max_bytes": self.max_bytes,
                "engine": self.engine.map(|e| Hash::from_bytes(e).to_hex().to_string()),
                "engine_ms": self.engine_ms,
                "layers": self.layers,
                "hits": hits,
                "synthesized": synthesized,
                "evicted": self.evicted,
                "temp_files_removed": self.temps_removed,
                "notes": self.notes,
            }, "version": env!("CARGO_PKG_VERSION")})
            .to_string(),
        )
    }
}

/// Check, create and resolve the directory. The outer error refuses the
/// command; the inner one only means "run uncached". The checks apply to the
/// real directory, so a symlinked cache location works.
fn prepare(dir: &Path, disjoint: &[&Path]) -> Result<Result<PathBuf, String>, String> {
    let planned = match resolve(dir) {
        Ok(path) => path,
        Err(e) => return Ok(Err(e.to_string())),
    };
    if let Some(problem) = overlap(&planned, disjoint)? {
        return Ok(Err(problem));
    }
    let euid = match euid() {
        Ok(euid) => euid,
        Err(e) => return Ok(Err(e.to_string())),
    };
    // Create it ourselves where we can: private from the start. Never change
    // the permissions of a directory that already exists.
    if !store::exists(&planned)? {
        let created = planned
            .parent()
            .map_or(Ok(()), fs::create_dir_all)
            .and_then(|_| fs::DirBuilder::new().mode(0o700).create(&planned));
        match created {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Ok(Err(e.to_string())),
            _ => {}
        }
    }
    let real = match planned.canonicalize() {
        Ok(real) => real,
        Err(e) => return Ok(Err(e.to_string())),
    };
    if real != planned
        && let Some(problem) = overlap(&real, disjoint)?
    {
        return Ok(Err(problem));
    }
    match claim(&real, euid) {
        Claim::Ours => {}
        Claim::Empty => {
            if let Err(e) = write_tag(&real) {
                return Ok(Err(e.to_string()));
            }
        }
        Claim::Refused(why) => return Ok(Err(why)),
    }
    Ok(Ok(real))
}

/// `phyzome cache status|clear`.
pub(crate) fn command(action: &str) -> Result<Value, String> {
    command_with(action, Settings::from_env()?, engine_with_inputs)
}

/// `engine` is a parameter so a test can make it fail.
fn command_with(
    action: &str,
    settings: Settings,
    engine: fn() -> io::Result<([u8; 32], Value)>,
) -> Result<Value, String> {
    let mode = format!("{:?}", settings.mode).to_lowercase();
    let Some(dir) = settings.dir else {
        return match action {
            "status" => Ok(json!({"mode": mode, "dir": null, "max_bytes": settings.max_bytes})),
            _ => Err("no cache location: set PHYZOME_CACHE_DIR".into()),
        };
    };
    let dir = resolve(&dir).map_err(|e| format!("cache directory {}: {e}", dir.display()))?;
    if let Some(problem) = overlap(&dir, &[])? {
        return Err(problem);
    }
    let exists = store::exists(&dir)?;
    let real = dir.canonicalize().unwrap_or(dir.clone());
    let claim = if exists {
        euid().map_or_else(|e| Claim::Refused(e.to_string()), |id| claim(&real, id))
    } else {
        Claim::Empty
    };
    let refused = match &claim {
        Claim::Refused(why) => Some(why.clone()),
        _ => None,
    };
    match action {
        "status" => {
            let usage = if claim == Claim::Ours {
                usage(&real).map_err(|e| e.to_string())?
            } else {
                Usage::default()
            };
            // Without an engine identity nothing is cached, whatever the
            // directory: say so rather than report a usable cache.
            let engine = engine();
            let unknown = engine
                .as_ref()
                .err()
                .map(|e| format!("cannot identify the engine ({e}); every command runs uncached"));
            Ok(json!({
                "mode": mode,
                "dir": dir.display().to_string(),
                "real_dir": real.display().to_string(),
                "exists": exists,
                // Not adopted: renders run uncached and write nothing there.
                "usable": refused.is_none() && unknown.is_none(),
                "reason": refused.or(unknown),
                "entries": usage.entries.len(),
                "entry_bytes": usage.entries.iter().map(|e| e.2).sum::<u64>(),
                "bytes": usage.bytes,
                "max_bytes": settings.max_bytes,
                "temp_files": usage.temps.len(),
                "engine_build": env!("PHYZOME_ENGINE"),
                "engine": engine.as_ref().ok().map(|(e, _)| Hash::from_bytes(*e).to_hex().to_string()),
                // Compare two of these to see which input changed.
                "engine_inputs": engine.ok().map(|(_, inputs)| inputs),
            }))
        }
        "clear" => {
            let (mut removed, mut freed) = (0, 0);
            if exists {
                if claim != Claim::Ours {
                    return Err(format!(
                        "refusing to clear {}: not a PHYZOME cache directory ({})",
                        real.display(),
                        refused.as_deref().unwrap_or("no PHYZOME CACHEDIR.TAG")
                    ));
                }
                let _lock = lock(&real).map_err(|e| e.to_string())?;
                let usage = usage(&real).map_err(|e| e.to_string())?;
                for (_, name, len) in usage.entries {
                    fs::remove_file(real.join(name)).map_err(|e| e.to_string())?;
                    removed += 1;
                    freed += len;
                }
                for (name, _) in usage.temps {
                    fs::remove_file(real.join(name)).map_err(|e| e.to_string())?;
                }
            }
            Ok(
                json!({"ok": true, "command": "cache clear", "dir": dir.display().to_string(),
                      "removed": removed, "bytes_freed": freed}),
            )
        }
        _ => Err("expected cache status or cache clear".into()),
    }
}

/// For the `musician` discovery output.
pub(crate) fn catalog() -> Value {
    json!({
        "usage": "cache status|clear",
        "stores": "each layer's pre-trim audio, keyed by the layer, tempo, length, seed and engine",
        "env": {
            "PHYZOME_CACHE": "on (default), off, or verify (re-synthesize every hit and fail on any difference)",
            "PHYZOME_CACHE_DIR": "absolute directory; default $XDG_CACHE_HOME/phyzome or ~/.cache/phyzome",
            "PHYZOME_CACHE_MAX_BYTES": DEFAULT_MAX_BYTES,
            "PHYZOME_CACHE_LOG": "1: one JSON line on stderr after render, preview or audition, per layer hit/miss/rejected"
        }
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{
        audio::{grid, print_words},
        control::{Curve, Gesture, Lane, Link, Param, Performance, Point},
        model::{Note, Project},
    };
    use std::collections::HashMap;
    use std::time::Duration;

    const ENGINE: [u8; 32] = [7; 32];

    /// The test ensemble's seven layers, three notes each in two beats: about
    /// 200,000 frames, so two chunks.
    fn short() -> Project {
        let mut p = crate::testing::ensemble();
        p.beats = 2.;
        for layer in &mut p.layers {
            layer.notes.truncate(3);
            for (i, note) in layer.notes.iter_mut().enumerate() {
                note.beat = i as f64 * 0.5;
                note.len = 0.4;
            }
            layer.automation.clear();
        }
        p
    }

    fn settings(dir: &Path, mode: Mode, max_bytes: u64) -> Settings {
        Settings {
            mode,
            dir: Some(dir.to_owned()),
            max_bytes,
            log: true,
        }
    }

    /// Independent of this machine's free space; one test checks the reserve.
    fn stems(dir: &Path, mode: Mode, max_bytes: u64) -> Stems {
        let mut stems = Stems::with(settings(dir, mode, max_bytes), &[]).unwrap();
        stems.reserve = 0;
        stems
    }

    /// The cache refuses group-writable directories, and this umask may
    /// give new temporary directories mode 0775.
    fn private_temp() -> tempfile::TempDir {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap()
    }

    fn names(dir: &Path) -> Vec<String> {
        let mut names: Vec<String> = fs::read_dir(dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    fn private_dir(path: &Path, mode: u32) {
        fs::create_dir(path).unwrap();
        fs::set_permissions(path, std::os::unix::fs::PermissionsExt::from_mode(mode)).unwrap();
    }

    fn bits(result: &(Vec<Stereo>, Meters)) -> (Vec<[u32; 2]>, [u32; 3]) {
        (
            result.0.iter().map(|x| x.map(f32::to_bits)).collect(),
            result.1.to_bits(),
        )
    }

    /// One layer through the cache: its result and the logged event.
    fn get(stems: &mut Stems, p: &Project, layer: usize) -> (Vec<[u32; 2]>, [u32; 3], Value) {
        let (beat, frames) = grid(p);
        let got = stems
            .layer_audio(&p.layers[layer], frames, beat, p.seed, 1)
            .unwrap();
        let fresh = layer_audio(&p.layers[layer], frames, beat, p.seed);
        assert_eq!(bits(&got), bits(&fresh), "cache must return layer_audio");
        let (audio, meters) = bits(&got);
        (audio, meters, stems.layers.last().unwrap().clone())
    }

    fn path_of(dir: &Path, event: &Value) -> PathBuf {
        dir.join(format!("{}{SUFFIX}", event["key"].as_str().unwrap()))
    }

    #[test]
    fn key_covers_every_layer_and_nested_field_and_nothing_else() {
        // A test score (layers with synth patches first, as the edits below
        // need), given sections, a motif and every kind of lock, so the key
        // is shown to ignore memory. Written and read back as a project file,
        // as a score with memory is.
        let mut p = crate::testing::score("analog");
        p.memory = Some(
            serde_json::from_value(serde_json::json!({
                "sections": [{"id": "open", "start": 0.0, "end": 4.0},
                             {"id": "rest", "start": 4.0, "end": 16.0}],
                "motifs": [{"id": "cell", "beats": 4.0,
                            "notes": [{"beat": 0.5, "len": 0.375, "key": 60, "vel": 83}]}],
                "locks": [{"id": "pedal", "kind": "layer", "layer": "round"},
                          {"id": "tones", "kind": "harmony", "layer": "velvet"},
                          {"id": "still", "kind": "notes", "layer": "poly", "start": 8.0, "end": 12.0}]
            }))
            .unwrap(),
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("memory.json");
        std::fs::write(&path, store::serialize(&p).unwrap()).unwrap();
        let p = store::load(&path).unwrap();
        assert!(
            p.memory.as_ref().is_some_and(|m| m.locks.len() == 3),
            "the score carries locks"
        );
        let (beat, frames) = grid(&p);
        let keys = |p: &Project| -> Vec<Hash> {
            let (beat, frames) = grid(p);
            p.layers
                .iter()
                .map(|l| key(&ENGINE, l, frames, beat, p.seed))
                .collect()
        };
        let base = keys(&p);
        let mut other = p.clone();
        other.title = "Another title".into();
        other.memory = None;
        assert_eq!(keys(&other), base);
        other.layers[1].gain = other.layers[1].gain.next_up();
        other.layers[2].notes.clear();
        let changed = keys(&other);
        assert_eq!(changed[0], base[0]);
        assert_ne!(changed[1], base[1]);

        // A layer with every optional part present, so each nested field can
        // be changed on its own. It need not be valid: keys don't validate.
        let point = Point {
            beat: 0.,
            value: 0.5,
            curve: Curve::Linear,
            c1: None,
            c2: None,
        };
        let mut layer = p
            .layers
            .iter()
            .find(|l| l.voice == "velvet")
            .unwrap()
            .clone();
        // The edits below change these two from their defaults.
        let patch = layer.synth.as_mut().unwrap();
        patch.lfo_target = crate::model::Target::Filter;
        patch.lfo_wave = crate::model::Wave::Sine;
        layer.drum = crate::model::Drum::for_voice("rim");
        layer.performance = Some(Performance::default());
        layer.lanes = vec![Lane {
            param: Param::Pan,
            points: vec![point],
        }];
        layer.gestures = vec![Gesture {
            id: "g".into(),
            points: vec![point],
            links: vec![Link {
                param: Param::Width,
                from: 0.,
                to: 1.,
            }],
        }];
        layer.automation = vec![crate::model::Point {
            beat: 1.,
            value: 0.5,
        }];
        type Edit = Box<dyn Fn(&mut Layer)>;
        fn up(x: &mut f64) {
            *x = x.next_up();
        }
        fn synth(f: fn(&mut crate::model::Synth)) -> Edit {
            Box::new(move |l| f(l.synth.as_mut().unwrap()))
        }
        fn drum(f: fn(&mut crate::model::Drum)) -> Edit {
            Box::new(move |l| f(l.drum.as_mut().unwrap()))
        }
        fn perf(f: fn(&mut Performance)) -> Edit {
            Box::new(move |l| f(l.performance.as_mut().unwrap()))
        }
        fn lane(f: fn(&mut Lane)) -> Edit {
            Box::new(move |l| f(&mut l.lanes[0]))
        }
        fn gesture(f: fn(&mut Gesture)) -> Edit {
            Box::new(move |l| f(&mut l.gestures[0]))
        }
        fn note(f: fn(&mut Note)) -> Edit {
            Box::new(move |l| f(&mut l.notes[0]))
        }
        fn cc1(f: fn(&mut crate::model::Point)) -> Edit {
            Box::new(move |l| f(&mut l.automation[0]))
        }
        let edits: Vec<Edit> = vec![
            // Layer
            Box::new(|l| l.id.push('x')),
            Box::new(|l| l.voice = "poly".into()),
            Box::new(|l| up(&mut l.gain)),
            Box::new(|l| up(&mut l.pan)),
            Box::new(|l| up(&mut l.width)),
            Box::new(|l| up(&mut l.bass_mono_hz)),
            Box::new(|l| up(&mut l.tone)),
            Box::new(|l| up(&mut l.space)),
            Box::new(|l| l.mute = !l.mute),
            Box::new(|l| l.synth = None),
            Box::new(|l| l.drum = None),
            // JSON writes these two alike, but the renderer takes another path.
            Box::new(|l| l.performance = None),
            Box::new(|l| l.lanes.clear()),
            Box::new(|l| l.gestures.clear()),
            Box::new(|l| l.notes.reverse()),
            Box::new(|l| l.automation.clear()),
            // Synth
            synth(|s| up(&mut s.lfo_hz)),
            synth(|s| up(&mut s.lfo_depth)),
            synth(|s| s.lfo_target = crate::model::Target::Pitch),
            synth(|s| s.lfo_wave = crate::model::Wave::Triangle),
            synth(|s| up(&mut s.detune_cents)),
            synth(|s| up(&mut s.drive)),
            synth(|s| up(&mut s.attack_ms)),
            synth(|s| up(&mut s.release_ms)),
            synth(|s| s.thickness = Some(0.5)),
            synth(|s| s.pwm = Some(0.5)),
            synth(|s| s.cutoff_hz = Some(500.)),
            synth(|s| s.resonance = Some(0.5)),
            synth(|s| s.pulse_width = Some(0.5)),
            synth(|s| s.filter_mode = crate::model::FilterMode::Band),
            synth(|s| s.osc_wave = crate::model::OscWave::Saw),
            synth(|s| up(&mut s.lfo2_hz)),
            synth(|s| up(&mut s.lfo2_depth)),
            synth(|s| s.lfo2_wave = crate::model::Wave::Square),
            synth(|s| s.lfo2_target = crate::model::Target::Pan),
            // Drum
            drum(|d| up(&mut d.noise)),
            drum(|d| up(&mut d.strike)),
            drum(|d| up(&mut d.damping)),
            drum(|d| up(&mut d.decay_ms)),
            drum(|d| up(&mut d.tune_semitones)),
            drum(|d| up(&mut d.body)),
            drum(|d| up(&mut d.sweep_semitones)),
            drum(|d| up(&mut d.sweep_ms)),
            Box::new(|l| l.resonator_key = Some(60.)),
            // Performance
            perf(|p| p.stable = true),
            perf(|p| p.legato = true),
            perf(|p| up(&mut p.glide_ms)),
            perf(|p| up(&mut p.decay_ms)),
            perf(|p| up(&mut p.sustain)),
            perf(|p| up(&mut p.filter_attack_ms)),
            perf(|p| up(&mut p.filter_decay_ms)),
            perf(|p| up(&mut p.filter_sustain)),
            perf(|p| up(&mut p.filter_release_ms)),
            perf(|p| up(&mut p.filter_octaves)),
            perf(|p| up(&mut p.drift)),
            perf(|p| up(&mut p.scoop)),
            perf(|p| up(&mut p.stack)),
            perf(|p| p.gear_num = 7),
            perf(|p| p.gear_den = 3),
            perf(|p| p.gear_phase = 0.25),
            perf(|p| p.gear_mix = 0.5),
            perf(|p| up(&mut p.mod_attack_ms)),
            perf(|p| up(&mut p.mod_decay_ms)),
            perf(|p| up(&mut p.mod_sustain)),
            perf(|p| up(&mut p.mod_release_ms)),
            perf(|p| up(&mut p.mod_pitch_semitones)),
            perf(|p| up(&mut p.mod_cutoff_octaves)),
            perf(|p| up(&mut p.mod_resonance)),
            perf(|p| up(&mut p.mod_fm_index)),
            perf(|p| up(&mut p.mod_level_db)),
            perf(|p| up(&mut p.fm_index)),
            perf(|p| up(&mut p.mod_filter)),
            perf(|p| up(&mut p.cutoff_tracking)),
            perf(|p| up(&mut p.vel_cutoff_octaves)),
            perf(|p| up(&mut p.vel_fm_index)),
            perf(|p| up(&mut p.vel_mod_amount)),
            perf(|p| up(&mut p.noise_level)),
            perf(|p| up(&mut p.noise_attack_ms)),
            perf(|p| up(&mut p.noise_decay_ms)),
            // Lane and its point (gestures use the same point type)
            lane(|l| l.param = Param::Width),
            lane(|l| up(&mut l.points[0].beat)),
            lane(|l| up(&mut l.points[0].value)),
            lane(|l| l.points[0].curve = Curve::Hold),
            lane(|l| l.points[0].c1 = Some(0.25)),
            lane(|l| l.points[0].c2 = Some(0.25)),
            // Gesture and its link
            gesture(|g| g.id.push('x')),
            gesture(|g| up(&mut g.points[0].value)),
            gesture(|g| g.links[0].param = Param::Pan),
            gesture(|g| up(&mut g.links[0].from)),
            gesture(|g| up(&mut g.links[0].to)),
            // Note and CC1 automation point
            note(|n| up(&mut n.beat)),
            note(|n| up(&mut n.len)),
            note(|n| n.key += 1),
            note(|n| n.vel -= 1),
            cc1(|a| up(&mut a.beat)),
            cc1(|a| up(&mut a.value)),
        ];
        let reference = key(&ENGINE, &layer, frames, beat, p.seed);
        let mut seen = HashSet::from([reference]);
        for (i, edit) in edits.iter().enumerate() {
            let mut changed = layer.clone();
            edit(&mut changed);
            assert_ne!(changed, layer, "edit {i} changed nothing");
            assert!(
                seen.insert(key(&ENGINE, &changed, frames, beat, p.seed)),
                "edit {i} kept the key"
            );
        }
        // -0.0 and 0.0 compare equal but are different inputs.
        let mut zero = layer.clone();
        zero.pan = 0.;
        let mut negative = layer.clone();
        negative.pan = -0.;
        assert_ne!(
            key(&ENGINE, &zero, frames, beat, p.seed),
            key(&ENGINE, &negative, frames, beat, p.seed)
        );
        for other in [
            key(&[8; 32], &layer, frames, beat, p.seed),
            key(&ENGINE, &layer, frames + 1, beat, p.seed),
            key(&ENGINE, &layer, frames, beat.next_up(), p.seed),
            key(&ENGINE, &layer, frames, beat, p.seed + 1),
        ] {
            assert!(seen.insert(other));
        }
        assert_eq!(key(&ENGINE, &layer, frames, beat, p.seed), reference);
    }

    #[test]
    fn entries_round_trip_bit_exactly_across_chunks() {
        let dir = private_temp();
        let audio: Vec<Stereo> = (0..CHUNK + 5)
            .map(|i| {
                let x = f32::from_bits((i as u32).wrapping_mul(2654435761));
                [x, -0.]
            })
            .chain([[f32::MIN_POSITIVE / 2., f32::MAX]])
            .collect();
        let meters = Meters::from_bits([1, 0x8000_0000, 0x7fc0_0001]);
        let key = blake3::hash(b"k");
        let path = dir.path().join(name(&key));
        write_entry(&mut File::create(&path).unwrap(), &key, &audio, &meters).unwrap();
        assert_eq!(fs::metadata(&path).unwrap().len(), entry_len(audio.len()));
        let back = read_entry(&mut File::open(&path).unwrap(), &key, audio.len()).unwrap();
        assert_eq!(bits(&back), bits(&(audio.clone(), meters)));
        let err = read_entry(&mut File::open(&path).unwrap(), &key, audio.len() - 1);
        assert!(err.err().unwrap().starts_with("size"));
    }

    #[test]
    fn damaged_or_mismatched_entries_are_rejected_and_replaced() {
        let dir = private_temp();
        let p = short();
        let first = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
        assert_eq!(first.2["result"], "miss");
        assert_eq!(first.2["stored"], true);
        let path = path_of(dir.path(), &first.2);
        let other = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 1);
        let good = fs::read(&path).unwrap();
        let header = header_len(grid(&p).1);
        type Damage = Box<dyn Fn(&mut Vec<u8>)>;
        let damage: Vec<(&str, Damage)> = vec![
            (
                "payload hash mismatch in chunk 1",
                Box::new(|d| *d.last_mut().unwrap() ^= 1),
            ),
            (
                "payload hash mismatch in chunk 0",
                Box::new(move |d| d[header + 3] ^= 0x10),
            ),
            ("header hash mismatch", Box::new(|d| d[60] ^= 1)),
            ("header hash mismatch", Box::new(|d| d[FIXED + 5] ^= 1)),
            ("size", Box::new(|d| d.truncate(d.len() - 8))),
            ("size", Box::new(|d| d.truncate(100))),
            ("size", Box::new(|d| d.clear())),
            ("size", Box::new(|d| d.push(0))),
        ];
        for (reason, damage) in damage {
            let mut bytes = good.clone();
            damage(&mut bytes);
            fs::write(&path, bytes).unwrap();
            let again = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
            assert_eq!(again.2["result"], "rejected");
            assert!(
                again.2["reason"].as_str().unwrap().starts_with(reason),
                "{reason}: {}",
                again.2
            );
            assert_eq!(again.0, first.0);
            assert_eq!(fs::read(&path).unwrap(), good, "entry replaced");
        }
        // Another layer's intact entry under this name.
        fs::copy(path_of(dir.path(), &other.2), &path).unwrap();
        let swapped = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
        assert_eq!(swapped.2["reason"], "entry key does not match its name");
        // A symlink is not followed.
        fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(path_of(dir.path(), &other.2), &path).unwrap();
        let link = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
        assert_eq!(link.2["result"], "rejected");
        assert_eq!(fs::read(&path).unwrap(), good);
        let hit = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
        assert_eq!(hit.2["result"], "hit");
    }

    #[test]
    fn outline_rejects_nonfinite_samples_in_either_channel() {
        for bad in [f32::NAN, f32::INFINITY, f32::NEG_INFINITY] {
            for frame in [[bad, 0.], [0., bad]] {
                assert_eq!(
                    window_peak(&[[1., -1.], frame]).unwrap_err().to_string(),
                    "non-finite layer level"
                );
            }
        }
    }

    #[test]
    fn outline_hits_exclude_engine_time_and_check_size_and_content() {
        let dir = private_temp();
        let p = short();
        let (beat, frames) = grid(&p);
        let open = |mode| stems(dir.path(), mode, u64::MAX);
        let read = |s: &mut Stems| s.outline(&p.layers[0], frames, beat, p.seed);
        let mut cold = open(Mode::On);
        let peaks = read(&mut cold).unwrap();
        let event = &cold.layers[0];
        let path = path_of(dir.path(), event);
        let key = Hash::from_hex(event["key"].as_str().unwrap()).unwrap();
        let mut warm = open(Mode::On);
        let start = Instant::now();
        let hit = read(&mut warm).unwrap();
        let elapsed = start.elapsed().as_secs_f64() * 1000.;
        assert_eq!(hit, peaks);
        assert_eq!(warm.layers[0]["result"], "hit");
        let ms = warm.layers[0]["ms"].as_f64().unwrap();
        // Both reported intervals round independently to the nearest 0.1 ms.
        assert!(
            warm.engine_ms + ms <= elapsed + 0.1,
            "engine={} hit={ms} wall={elapsed}",
            warm.engine_ms
        );

        let plant = |samples: &[Stereo]| {
            write_entry(
                &mut File::create(&path).unwrap(),
                &key,
                samples,
                &Meters::default(),
            )
            .unwrap();
        };
        plant(&peaks[1..]);
        let mut repair = open(Mode::On);
        assert_eq!(read(&mut repair).unwrap(), peaks);
        assert_eq!(repair.layers[0]["result"], "rejected");
        assert!(
            repair.layers[0]["reason"]
                .as_str()
                .unwrap()
                .starts_with("size ")
        );
        assert_eq!(read(&mut open(Mode::Verify)).unwrap(), peaks);
        let mut wrong = peaks;
        wrong[0][0] += 1.;
        plant(&wrong);
        assert_eq!(read(&mut open(Mode::On)).unwrap(), wrong);
        let err = read(&mut open(Mode::Verify)).unwrap_err().to_string();
        assert!(err.contains("cache verify failed"), "{err}");
    }

    #[test]
    fn verify_mode_fails_on_a_consistent_but_wrong_entry() {
        let dir = private_temp();
        let p = short();
        let (beat, frames) = grid(&p);
        let a = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0);
        let b = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 1);
        assert_ne!(a.0, b.0);
        let verified = get(&mut stems(dir.path(), Mode::Verify, u64::MAX), &p, 1);
        assert_eq!(verified.2["result"], "hit");
        assert_eq!(verified.2["verified"], true);
        // Plant layer 0's audio under layer 1's key, with valid hashes.
        let wrong = layer_audio(&p.layers[0], frames, beat, p.seed);
        let key = key(&engine().unwrap(), &p.layers[1], frames, beat, p.seed);
        let path = dir.path().join(name(&key));
        assert!(path.exists());
        write_entry(&mut File::create(&path).unwrap(), &key, &wrong.0, &wrong.1).unwrap();
        // Integrity checks cannot see this: that is what verify mode is for.
        let mut on = stems(dir.path(), Mode::On, u64::MAX);
        let used = on
            .layer_audio(&p.layers[1], frames, beat, p.seed, 1)
            .unwrap();
        assert_eq!(bits(&used).0, a.0);
        let err = stems(dir.path(), Mode::Verify, u64::MAX)
            .layer_audio(&p.layers[1], frames, beat, p.seed, 1)
            .err()
            .unwrap()
            .to_string();
        assert!(err.contains("cache verify failed"), "{err}");
        assert!(err.contains(&format!("layer {}", p.layers[1].id)));
        assert!(err.contains(key.to_hex().as_str()));
        assert!(path.exists(), "a verify failure is reported, not repaired");
    }

    #[test]
    fn eviction_is_least_recently_used_and_spares_this_run() {
        let dir = private_temp();
        let p = short();
        let size = entry_len(grid(&p).1);
        let cap = 2 * size + 4096;
        let mut variants = vec![];
        for gain in [0.3, 0.4, 0.5, 0.6] {
            let mut v = p.clone();
            v.layers.truncate(1);
            v.layers[0].gain = gain;
            variants.push(v);
        }
        let total = || usage(dir.path()).unwrap().bytes;
        let run = |v: &Project| {
            let mut s = stems(dir.path(), Mode::On, cap);
            let event = get(&mut s, v, 0).2;
            s.finish();
            assert!(total() <= cap);
            event
        };
        let a = run(&variants[0]);
        let b = run(&variants[1]);
        let age = |event: &Value, secs| {
            File::options()
                .append(true)
                .open(path_of(dir.path(), event))
                .unwrap()
                .set_modified(SystemTime::now() - Duration::from_secs(secs))
                .unwrap()
        };
        age(&a, 100);
        age(&b, 50);
        assert_eq!(run(&variants[0])["result"], "hit"); // touches A
        let c = run(&variants[2]);
        assert_eq!(c["stored"], true);
        assert!(path_of(dir.path(), &a).exists());
        assert!(!path_of(dir.path(), &b).exists(), "B was least recent");
        // A and C are both used in this run: B and D must not evict either.
        let mut s = stems(dir.path(), Mode::On, cap);
        for v in [&variants[0], &variants[2]] {
            assert_eq!(get(&mut s, v, 0).2["result"], "hit");
        }
        for v in [&variants[1], &variants[3]] {
            assert_eq!(get(&mut s, v, 0).2["stored"], false);
        }
        assert_eq!(s.evicted, 0);
        s.finish();
        assert!(total() <= cap);
        assert!(path_of(dir.path(), &a).exists() && path_of(dir.path(), &c).exists());
    }

    #[test]
    fn abandoned_temp_files_are_removed_under_the_lock() {
        let dir = private_temp();
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        fs::write(dir.path().join(format!("{TEMP}dead")), [0; 100]).unwrap();
        get(&mut s, &short(), 0);
        assert_eq!(s.temps_removed, 1);
        assert!(!dir.path().join(format!("{TEMP}dead")).exists());
    }

    #[test]
    fn only_what_the_cache_lacks_is_made_ahead() {
        let dir = private_temp();
        let p = short();
        let (beat, frames) = crate::audio::grid(&p);
        let ids = |s: &mut Stems| -> Vec<String> {
            let twice = p.layers.iter().chain(&p.layers);
            let missing = s.missing(twice, frames, beat, p.seed);
            missing.iter().map(|l| l.id.clone()).collect()
        };
        let all: Vec<_> = p.layers.iter().filter(|l| !silent(l, beat)).collect();
        assert_eq!(ids(&mut Stems::off()).len(), 2 * all.len());
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        assert_eq!(ids(&mut s).len(), all.len());
        s.layer_audio(all[0], frames, beat, p.seed, 1).unwrap();
        let left: Vec<_> = all[1..].iter().map(|l| l.id.clone()).collect();
        assert_eq!(ids(&mut s), left);
        // Verify synthesizes everything again, every time.
        let mut s = stems(dir.path(), Mode::Verify, u64::MAX);
        assert_eq!(ids(&mut s).len(), 2 * all.len());
    }

    #[test]
    fn second_trim_pass_reads_back_the_first() {
        let dir = private_temp();
        let mut p = short();
        for layer in &mut p.layers {
            layer.gain = 2.;
        }
        let words = |s: &mut Stems| {
            let mut stems = vec![];
            let print = print_words(&p, s, |l, a, _| {
                stems.push((l.id.clone(), a.to_vec()));
                Ok(())
            })
            .unwrap();
            (print.gain, print.mix, stems)
        };
        let clean = words(&mut Stems::off());
        assert!(clean.0 < 1., "needs the common trim");
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        assert!(words(&mut s) == clean);
        let pass = |n| s.layers.iter().filter(move |e| e["pass"] == n);
        assert!(pass(1).all(|e| e["result"] == "miss" || e["result"] == "silent"));
        assert!(pass(2).all(|e| e["result"] == "hit" || e["result"] == "silent"));
        assert!(pass(2).count() == p.layers.len());
        let mut warm = stems(dir.path(), Mode::Verify, u64::MAX);
        assert!(words(&mut warm) == clean);
        assert!(warm.layers.iter().all(|e| e["result"] != "miss"));
    }

    /// The print's mix and stems as integer words, uncached.
    fn print_of(p: &Project) -> (Vec<[f64; 2]>, Vec<Vec<Stereo>>, f32) {
        let mut stems = vec![vec![]; p.layers.len()];
        let print = print_words(p, &mut Stems::off(), |l, a, _| {
            // The final pass hands every stem, replacing any earlier one.
            let i = p.layers.iter().position(|x| x.id == l.id).unwrap();
            stems[i] = a.to_vec();
            Ok(())
        })
        .unwrap();
        (print.mix, stems, print.report.common_trim_db)
    }

    #[test]
    fn a_range_is_the_print_trimmed_or_not_in_every_mode() {
        use crate::audio::print_range;
        let dir = private_temp();
        let mut hot = short();
        for layer in &mut hot.layers {
            layer.gain = 2.;
        }
        // Silent as in the print, and still selectable.
        hot.layers[3].mute = true;
        // A dark bass and a copy of it half a period later cancel in the
        // mix: leaving out the first (the selection without layer 1), the
        // copy and the rest sum past full scale. With the other layers at 0.5
        // the print needs no trim; at 1 it takes a trim of about 3 dB and
        // that selection still passes full scale, by about 17%.
        let cancelling = |others: f64| {
            let mut p = short();
            for layer in &mut p.layers {
                layer.gain = others;
            }
            p.layers[3].mute = true;
            let bass = &mut p.layers[1];
            (bass.gain, bass.tone, bass.space) = (2., 0., 0.);
            for note in &mut bass.notes {
                (note.key, note.vel) = (52, 127);
            }
            let mut copy = bass.clone();
            copy.id = "copy".into();
            // Half a period of key 52 (164.8 Hz), in beats at 120 BPM.
            let half = 0.5 / (440. * 2f64.powf((52. - 69.) / 12.)) * 120. / 60.;
            for note in &mut copy.notes {
                note.beat += half;
            }
            p.layers.push(copy);
            p
        };
        // (score, takes a trim, has a selection past full scale)
        for (p, trimmed, refuses) in [
            (short(), false, false),
            (hot, true, false),
            (cancelling(0.5), false, true),
            (cancelling(1.), true, true),
        ] {
            let mut refused = 0;
            let (mix, printed, trim) = print_of(&p);
            assert_eq!(trim < 0., trimmed);
            let frames = mix.len();
            let n = p.layers.len();
            let selections: Vec<Vec<bool>> = vec![
                vec![true; n],
                (0..n).map(|i| i == 1).collect(),
                (0..n).map(|i| i != 1).collect(),
                (0..n).map(|i| i % 2 == 0).collect(),
                (0..n).map(|i| i == 3).collect(),
            ];
            // All, one frame, across the chunk boundary at 131,072, the end.
            let ranges = [0..frames, 1..2, 100_000..170_001, frames - 7..frames];
            let combos: Vec<_> = selections
                .iter()
                .flat_map(|s| ranges.iter().map(move |r| (s, r.clone())))
                .collect();
            // Cold then warm; synthesizing modes on a few combinations only.
            for (mode, step) in [(Mode::On, 1), (Mode::Off, 10), (Mode::Verify, 10)] {
                for (selection, range) in combos.iter().step_by(step) {
                    let mut s = stems(dir.path(), mode, u64::MAX);
                    let got = print_range(&p, &mut s, selection, range.clone(), false);
                    let want: Vec<[i64; 2]> = range
                        .clone()
                        .map(|f| {
                            let mut sum = [0i64; 2];
                            for (stem, _) in printed.iter().zip(*selection).filter(|x| *x.1) {
                                for (total, x) in sum.iter_mut().zip(stem[f]) {
                                    *total += x as i64;
                                }
                            }
                            sum
                        })
                        .collect();
                    // Some subsets really do sum past full scale (in the
                    // cancelling score): refused at the first such frame.
                    let over = want
                        .iter()
                        .position(|w| w.iter().any(|x| !(-(1 << 23)..1 << 23).contains(x)));
                    if let Some(at) = over {
                        refused += 1;
                        let err = got.err().unwrap();
                        let frame = format!("at frame {},", range.start + at);
                        assert!(err.contains(&frame), "{err}");
                        continue;
                    }
                    let got = got.unwrap();
                    assert_eq!(got.common_trim_db, trim);
                    let want: Vec<[i32; 2]> = want.iter().map(|w| w.map(|x| x as i32)).collect();
                    assert_eq!(got.words, want, "{selection:?} {range:?} {mode:?}");
                    if selection.iter().all(|&x| x) {
                        let printed: Vec<[i32; 2]> = mix[range.clone()]
                            .iter()
                            .map(|f| f.map(|x| x as i32))
                            .collect();
                        assert_eq!(got.words, printed);
                    }
                }
            }
            // The refusal path runs on real audio, trimmed and untrimmed.
            assert_eq!(
                refused > 0,
                refuses,
                "trimmed {trimmed}: {refused} refusals"
            );
        }
    }

    #[test]
    fn a_selection_beyond_full_scale_is_refused() {
        use crate::audio::print_range;
        let dir = private_temp();
        let mut p = short();
        p.layers.truncate(3);
        let (beat, frames) = grid(&p);
        // Two layers at +0.6 and one at -0.9: the mix is +0.3, so no trim, but
        // the first two alone sum to +1.2. Planted, as no score is this tidy.
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        let engine = engine().unwrap();
        for (layer, level) in p.layers.iter().zip([0.6f32, 0.6, -0.9]) {
            let key = key(&engine, layer, frames, beat, p.seed);
            let audio = vec![[level, level]; frames];
            let mut file = File::create(dir.path().join(name(&key))).unwrap();
            write_entry(&mut file, &key, &audio, &Meters::default()).unwrap();
        }
        let mut range = |selection: [bool; 3]| print_range(&p, &mut s, &selection, 10..20, false);
        let word = |x: f32| (x * crate::audio::PCM).round() as i32;
        let mix = range([true; 3]).unwrap();
        assert_eq!(mix.common_trim_db, 0.);
        assert_eq!(mix.words[0], [word(0.6) * 2 + word(-0.9); 2]);
        assert_eq!(
            range([true, false, false]).unwrap().words[0],
            [word(0.6); 2]
        );
        assert_eq!(
            range([false, true, true]).unwrap().words[9],
            [word(0.6) + word(-0.9); 2]
        );
        let err = range([true, true, false]).err().unwrap();
        assert!(err.contains("beyond 24-bit full scale"), "{err}");
        assert!(err.contains("+1.58 dBFS at frame 10"), "{err}");
        assert_eq!(s.sources()["reused"].as_array().unwrap().len(), 3);
    }

    #[test]
    fn silent_layers_and_the_off_mode_never_touch_the_disk() {
        let dir = private_temp();
        let mut p = short();
        p.layers[0].mute = true;
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        assert_eq!(get(&mut s, &p, 0).2["result"], "silent");
        assert_eq!(usage(dir.path()).unwrap().entries.len(), 0);
        let unused = dir.path().join("off");
        let mut off = Stems::with(settings(&unused, Mode::Off, 0), &[]).unwrap();
        let (beat, frames) = grid(&p);
        let got = off.layer_audio(&p.layers[1], frames, beat, p.seed, 1);
        let fresh = layer_audio(&p.layers[1], frames, beat, p.seed);
        assert_eq!(bits(&got.unwrap()), bits(&fresh));
        assert!(off.layers.is_empty());
        assert!(off.finish().unwrap().contains(r#""mode":"off""#));
        assert!(!unused.exists());
    }

    #[test]
    fn settings_refuse_unknown_values() {
        let read = |pairs: &[(&str, &str)]| {
            let map: HashMap<String, OsString> = pairs
                .iter()
                .map(|(k, v)| (k.to_string(), OsString::from(v)))
                .collect();
            Settings::read(|name| map.get(name).cloned())
        };
        let ok = read(&[("HOME", "/h")]).unwrap();
        assert_eq!(ok.mode, Mode::On);
        assert_eq!(ok.dir.unwrap(), Path::new("/h/.cache/phyzome"));
        assert_eq!(ok.max_bytes, 1_000_000_000);
        let xdg = read(&[("HOME", "/h"), ("XDG_CACHE_HOME", "/x")]).unwrap();
        assert_eq!(xdg.dir.unwrap(), Path::new("/x/phyzome"));
        let relative = read(&[("HOME", "/h"), ("XDG_CACHE_HOME", "x")]).unwrap();
        assert_eq!(relative.dir.unwrap(), Path::new("/h/.cache/phyzome"));
        assert!(read(&[]).unwrap().dir.is_none());
        let full = read(&[
            ("PHYZOME_CACHE", "verify"),
            ("PHYZOME_CACHE_DIR", "/c"),
            ("PHYZOME_CACHE_MAX_BYTES", "123"),
            ("PHYZOME_CACHE_LOG", "1"),
        ])
        .unwrap();
        assert_eq!(full.mode, Mode::Verify);
        assert_eq!((full.max_bytes, full.log), (123, true));
        assert_eq!(read(&[("PHYZOME_CACHE", "off")]).unwrap().mode, Mode::Off);
        for bad in [
            ("PHYZOME_CACHE", "1"),
            ("PHYZOME_CACHE", ""),
            ("PHYZOME_CACHE", "OFF"),
            ("PHYZOME_CACHE_LOG", "yes"),
            ("PHYZOME_CACHE_MAX_BYTES", "1GB"),
            ("PHYZOME_CACHE_MAX_BYTES", "-1"),
            ("PHYZOME_CACHE_MAX_BYTES", "+1"),
            ("PHYZOME_CACHE_MAX_BYTES", ""),
            ("PHYZOME_CACHE_DIR", "relative"),
            ("PHYZOME_CACHE_DIR", ""),
            ("PHYZOME_CACHE_DIR", "/a/../b"),
        ] {
            assert!(read(&[bad]).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn location_never_overlaps_exports_or_projects() {
        let temp = private_temp();
        let root = temp.path().canonicalize().unwrap();
        let export = root.join("export");
        fs::create_dir(&export).unwrap();
        fs::write(export.join(MANIFEST), b"{}").unwrap();
        let open = |dir: &Path, disjoint: &[&Path]| {
            Stems::with(settings(dir, Mode::On, u64::MAX), disjoint)
        };
        let inside = export.join("stems/cache");
        assert!(
            open(&inside, &[])
                .err()
                .unwrap()
                .contains("inside an export")
        );
        assert!(!inside.exists());
        let out = root.join("out");
        let project = root.join("song.json");
        for (dir, what) in [
            (out.clone(), &out),
            (out.join("cache"), &out),
            (root.clone(), &out),
            (root.clone(), &project),
        ] {
            assert!(open(&dir, &[&project, what]).is_err(), "{dir:?}");
        }
        let fine = open(&root.join("cache"), &[&project, &out]).unwrap();
        assert_eq!(fine.dir, Some(root.join("cache")));
        assert!(root.join("cache").join(TAG).exists());
        // Not creatable: run uncached, never fail the render.
        fs::write(root.join("file"), b"").unwrap();
        let mut blocked = open(&root.join("file/cache"), &[]).unwrap();
        assert!(blocked.dir.is_none());
        assert_eq!(get(&mut blocked, &short(), 0).2["result"], "uncached");
        assert!(blocked.finish().unwrap().contains("unavailable"));
    }

    #[test]
    fn a_failed_store_still_returns_fresh_audio() {
        use std::os::unix::fs::PermissionsExt;
        let dir = private_temp();
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o555)).unwrap();
        let event = get(&mut s, &short(), 0).2;
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
        // Root may write anyway; otherwise the failure is reported.
        if event["stored"] == false {
            assert!(s.notes.iter().any(|n| n.contains("could not store")));
        }
    }

    #[test]
    fn only_a_private_empty_or_tagged_directory_is_adopted() {
        let temp = private_temp();
        let root = temp.path().canonicalize().unwrap();
        let open = |dir: &Path| Stems::with(settings(dir, Mode::On, u64::MAX), &[]).unwrap();
        // Created by us: private and tagged, then recognized.
        let fresh = root.join("new/cache");
        assert_eq!(open(&fresh).dir.as_deref(), Some(fresh.as_path()));
        assert_eq!(fs::metadata(&fresh).unwrap().mode() & 0o7777, 0o700);
        assert_eq!(fs::read(fresh.join(TAG)).unwrap(), TAG_TEXT.as_bytes());
        assert_eq!(open(&fresh).dir.as_deref(), Some(fresh.as_path()));
        // Someone's documents: run uncached and write nothing there.
        let docs = root.join("docs");
        private_dir(&docs, 0o755);
        fs::write(docs.join("letter.txt"), b"keep").unwrap();
        let mut s = open(&docs);
        assert!(s.dir.is_none());
        assert_eq!(get(&mut s, &short(), 0).2["result"], "uncached");
        assert!(s.finish().unwrap().contains("not empty"));
        assert_eq!(names(&docs), ["letter.txt"]);
        // Another tool's cache tag is not ours.
        let other = root.join("other");
        private_dir(&other, 0o700);
        fs::write(
            other.join(TAG),
            "Signature: 8a477f597d28d172789f06886806bc55\n",
        )
        .unwrap();
        assert!(open(&other).dir.is_none());
        assert_eq!(names(&other), [TAG]);
        // An empty private directory is tagged and used.
        let empty = root.join("empty");
        private_dir(&empty, 0o755);
        assert_eq!(open(&empty).dir.as_deref(), Some(empty.as_path()));
        assert_eq!(names(&empty), [TAG]);
        // Writable by others: refused, and its mode is left alone.
        let shared = root.join("shared");
        private_dir(&shared, 0o770);
        let s = open(&shared);
        assert!(s.dir.is_none());
        assert!(s.finish().unwrap().contains("writable by group or others"));
        assert_eq!(fs::metadata(&shared).unwrap().mode() & 0o7777, 0o770);
        assert!(names(&shared).is_empty());
        // Owned by someone else (simulated: only root could create one).
        let id = euid().unwrap();
        assert_eq!(claim(&fresh, id), Claim::Ours);
        assert!(matches!(claim(&fresh, id + 1), Claim::Refused(why) if why.contains("owned by")));
    }

    #[test]
    fn a_symlinked_location_is_checked_at_its_real_directory() {
        let temp = private_temp();
        let root = temp.path().canonicalize().unwrap();
        let open = |dir: &Path| Stems::with(settings(dir, Mode::On, u64::MAX), &[]);
        fs::create_dir_all(root.join("home/.cache")).unwrap();
        fs::create_dir(root.join("work")).unwrap();
        let link = root.join("home/.cache/phyzome");
        let real = root.join("work/phyzome-cache");
        std::os::unix::fs::symlink(&real, &link).unwrap();
        // A dangling link is not followed or created through.
        assert!(open(&link).unwrap().dir.is_none());
        assert!(!real.exists());
        private_dir(&real, 0o700);
        let mut s = open(&link).unwrap();
        s.reserve = 0;
        assert_eq!(s.dir.as_deref(), Some(real.as_path()));
        assert_eq!(get(&mut s, &short(), 0).2["result"], "miss");
        let mut again = open(&link).unwrap();
        assert_eq!(get(&mut again, &short(), 0).2["result"], "hit");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert!(real.join(TAG).exists() && names(&real).len() == 3);
        // Through a link, a foreign or unsafe target is refused untouched.
        let foreign = root.join("foreign");
        private_dir(&foreign, 0o755);
        fs::write(foreign.join("photo.jpg"), b"keep").unwrap();
        let shared = root.join("shared");
        private_dir(&shared, 0o777);
        for target in [&foreign, &shared] {
            let to = root.join(format!("to-{}", target.file_name().unwrap().display()));
            std::os::unix::fs::symlink(target, &to).unwrap();
            assert!(open(&to).unwrap().dir.is_none());
        }
        assert_eq!(names(&foreign), ["photo.jpg"]);
        assert!(names(&shared).is_empty());
        // A link into an export is refused outright.
        let export = root.join("export");
        fs::create_dir(&export).unwrap();
        fs::write(export.join(MANIFEST), b"{}").unwrap();
        std::os::unix::fs::symlink(&export, root.join("to-export")).unwrap();
        assert!(open(&root.join("to-export")).is_err());
        assert!(open(&root.join("to-export/cache")).is_err());
        assert_eq!(names(&export), [MANIFEST]);
    }

    #[test]
    fn a_fifo_in_the_cache_never_blocks() {
        use std::sync::mpsc;
        let dir = private_temp();
        let p = short();
        let first = get(&mut stems(dir.path(), Mode::On, u64::MAX), &p, 0).2;
        let entry = path_of(dir.path(), &first);
        let fifo = |path: &Path| {
            fs::remove_file(path).unwrap();
            // macOS has no mknodat; both systems have mkfifo.
            let made = std::process::Command::new("mkfifo")
                .args(["-m", "600"])
                .arg(path)
                .status()
                .unwrap();
            assert!(made.success());
        };
        let run = |p: Project| {
            let (tx, rx) = mpsc::channel();
            let dir = dir.path().to_owned();
            std::thread::spawn(move || {
                let mut s = stems(&dir, Mode::On, u64::MAX);
                let event = get(&mut s, &p, 0).2;
                tx.send((event, s.notes)).unwrap();
            });
            rx.recv_timeout(Duration::from_secs(120))
                .expect("blocked on a FIFO")
        };
        fifo(&entry);
        let (event, _) = run(p.clone());
        assert_eq!(event["result"], "rejected");
        assert_eq!(event["reason"], "not a regular file");
        assert!(
            fs::metadata(&entry).unwrap().is_file(),
            "replaced by an entry"
        );
        // A FIFO in place of the lock file: the store fails, the print doesn't.
        fs::write(dir.path().join(LOCK), b"").unwrap();
        fifo(&dir.path().join(LOCK));
        fs::remove_file(&entry).unwrap();
        let (event, notes) = run(p);
        assert_eq!(
            (&event["result"], &event["stored"]),
            (&"miss".into(), &false.into())
        );
        assert!(
            notes.iter().any(|n| n.contains("could not store")),
            "{notes:?}"
        );
    }

    #[test]
    fn a_store_leaves_room_for_an_export() {
        let dir = private_temp();
        let mut s = stems(dir.path(), Mode::On, u64::MAX);
        s.reserve = u64::MAX / 2;
        let event = get(&mut s, &short(), 0).2;
        assert_eq!(
            (&event["result"], &event["stored"]),
            (&"miss".into(), &false.into())
        );
        assert!(
            s.notes.iter().any(|n| n.contains("keeping")),
            "{:?}",
            s.notes
        );
        assert!(usage(dir.path()).unwrap().entries.is_empty());
    }

    #[test]
    fn status_is_unusable_when_the_engine_is_unknown() {
        let temp = private_temp();
        let dir = temp.path().join("cache");
        // Adopted and tagged: only the engine can make it unusable.
        Stems::with(settings(&dir, Mode::On, u64::MAX), &[]).unwrap();
        let known = command_with(
            "status",
            settings(&dir, Mode::On, u64::MAX),
            engine_with_inputs,
        )
        .unwrap();
        assert_eq!(known["usable"], true, "{known}");
        assert!(known["reason"].is_null() && known["engine"].is_string());
        // The listed inputs are those of the engine itself.
        let (engine, inputs) = engine_with_inputs().unwrap();
        assert_eq!(engine, super::engine().unwrap());
        assert_eq!(known["engine"], Hash::from_bytes(engine).to_hex().as_str());
        let names: Vec<&str> = inputs
            .as_array()
            .unwrap()
            .iter()
            .map(|i| i["name"].as_str().unwrap())
            .collect();
        assert_eq!(names[..2], ["build", "executable"]);
        #[cfg(target_os = "linux")]
        assert!(names.contains(&"cpu") && names.iter().any(|n| n.contains("libm")));
        assert!(
            inputs
                .as_array()
                .unwrap()
                .iter()
                .all(|i| i["digest"].as_str().unwrap().len() == 16)
        );
        let unknown = command_with("status", settings(&dir, Mode::On, u64::MAX), || {
            Err(io::Error::other("no /proc"))
        })
        .unwrap();
        assert_eq!(unknown["usable"], false);
        assert!(unknown["engine"].is_null() && unknown["engine_inputs"].is_null());
        assert_eq!(
            unknown["reason"],
            "cannot identify the engine (no /proc); every command runs uncached"
        );
    }

    #[test]
    fn the_shared_cache_must_be_found() {
        use std::os::unix::fs::PermissionsExt;
        let temp = private_temp();
        let root = temp.path().to_str().unwrap().to_owned();
        let (new, old) = (format!("{root}/cryptex/dyld"), format!("{root}/dyld"));
        let dirs = [new.as_str(), old.as_str()];
        // Neither directory, then an empty one: no identity.
        let missing = shared_caches(&dirs).unwrap_err().to_string();
        assert!(missing.contains("no dyld_shared_cache_* file"), "{missing}");
        fs::create_dir_all(&new).unwrap();
        fs::write(format!("{new}/unrelated"), b"x").unwrap();
        assert!(shared_caches(&dirs).is_err());
        // One cache file is enough; other names are ignored.
        fs::write(format!("{new}/dyld_shared_cache_arm64e"), b"cache").unwrap();
        let found = shared_caches(&dirs).unwrap();
        assert_eq!(found.len(), 2);
        assert_eq!(found[0].1.len(), 1);
        assert!(found[0].1[0].starts_with("dyld_shared_cache_arm64e "));
        assert!(found[1].1.is_empty());
        // An unreadable directory is an error, not a narrower identity.
        fs::create_dir(&old).unwrap();
        fs::set_permissions(&old, fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = fs::read_dir(&old).is_err();
        let result = shared_caches(&dirs);
        fs::set_permissions(&old, fs::Permissions::from_mode(0o700)).unwrap();
        if unreadable {
            assert!(result.unwrap_err().to_string().contains(&old));
        }
    }

    #[test]
    fn the_cpu_must_be_identified() {
        let x86 = "processor\t: 0\nvendor_id\t: GenuineIntel\nmodel name\t: Intel(R) Core(TM) i5-5300U\nflags\t\t: fpu sse2 avx2\n";
        assert!(cpu(x86).unwrap().contains("avx2") && cpu(x86).unwrap().contains("i5-5300U"));
        let arm = "processor\t: 0\nBogoMIPS\t: 108.00\nFeatures\t: fp asimd\nCPU implementer\t: 0x41\nCPU part\t: 0xd08\n";
        assert!(cpu(arm).unwrap().contains("asimd") && cpu(arm).unwrap().contains("0xd08"));
        assert_eq!(
            cpu("processor\t: 0\nBogoMIPS\t: 1\nmodel name\t: x\n"),
            None
        );
        assert_eq!(cpu("flagsx\t: avx\n"), None);
        assert_eq!(cpu(""), None);
        #[cfg(target_os = "linux")]
        assert!(cpu(&fs::read_to_string("/proc/cpuinfo").unwrap()).is_some());
    }

    #[test]
    fn eviction_that_cannot_make_room_evicts_nothing() {
        let dir = private_temp();
        let p = short();
        let size = entry_len(grid(&p).1);
        let cap = 2 * size + 4096;
        let variants: Vec<Project> = [0.3, 0.4, 0.5, 0.6]
            .into_iter()
            .map(|gain| {
                let mut v = p.clone();
                v.layers.truncate(1);
                v.layers[0].gain = gain;
                v
            })
            .collect();
        // Three entries from earlier runs with a larger cap.
        let events: Vec<Value> = variants[..3]
            .iter()
            .map(|v| get(&mut stems(dir.path(), Mode::On, u64::MAX), v, 0).2)
            .collect();
        // This run uses two of them: evicting the third can't make room.
        let mut s = stems(dir.path(), Mode::On, cap);
        for v in &variants[..2] {
            assert_eq!(get(&mut s, v, 0).2["result"], "hit");
        }
        assert_eq!(get(&mut s, &variants[3], 0).2["stored"], false);
        assert_eq!(s.evicted, 0);
        assert!(events.iter().all(|e| path_of(dir.path(), e).exists()));
        // Getting back under the cap at the end is possible, and done.
        s.finish();
        assert!(usage(dir.path()).unwrap().bytes <= cap);
        assert!(!path_of(dir.path(), &events[2]).exists());
    }
}
