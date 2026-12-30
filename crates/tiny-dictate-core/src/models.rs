#[cfg(feature = "download")]
use flate2::read::GzDecoder;
use std::collections::BTreeMap;
#[cfg(feature = "download")]
use std::collections::BTreeSet;
use std::fs;
#[cfg(feature = "download")]
use std::fs::File;
#[cfg(feature = "download")]
use std::io::{self, Read, Write};
use std::path::Path;
#[cfg(feature = "download")]
use std::path::PathBuf;

/// Pinned Hugging Face commit revision of `TelegramMessenger/TinyASR` (Apache-2.0).
/// IMPORTANT: `HF_BASE_URL` and `PINNED_DOWNLOAD_SHA256` must always be updated together.
/// Do not roll back to an older revision: the upstream repository was GPL-3 before 2026-12-29.
pub const HF_REVISION: &str = "0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239";

pub const HF_BASE_URL: &str =
    "https://huggingface.co/TelegramMessenger/TinyASR/resolve/0b8ad96c026b90e3d47e20fa2b3d7b0c87a68239/models";

pub const VAD_FILE: &str = "silero_vad.onnx";
pub const LID_FILE: &str = "tinylid.bin";
pub const PARA_FILE: &str = "tinypar.tpar";

/// Pinned SHA-256 digests (lowercase hex) of verified upstream download artifacts.
///
/// For TinyASR files hosted on Hugging Face (`TelegramMessenger/TinyASR`), each digest is the
/// exact Git-LFS SHA-256 of the downloaded `.gz` wire archive (`<filename>.gz`) so tampered or
/// truncated streams are rejected before the decompressed file is finalized. For uncompressed
/// artifacts (`speaker_wespeaker.onnx`), the digest is the SHA-256 of the downloaded file itself.
///
/// Both Linux and Android share this table (Android receives the pin via `MeetingSnapshot`).
/// Downloads without a pinned SHA-256 are rejected.
pub const PINNED_DOWNLOAD_SHA256: &[(&str, &str)] = &[
    // Core TinyASR + VAD + LID + Punctuation/Paragraphing (.gz wire digests)
    ("silero_vad.onnx", "4f4fd094f7d05a852d037c5c190c91fd2c0b87047f4f788da63ad7322e7fbc13"),
    ("tinylid.bin", "40237963d6012b31ac8a62a3efe887f0a1a1a07ed6dd99bf0b3e48b739029876"),
    ("tinypar.tpar", "cc84c450dd4e4fd84932e09f1e4154cced22ce2026a2e949d26ceeca072a4d50"),
    // Speaker diarization (uncompressed ONNX)
    ("speaker_wespeaker.onnx", "ce2c5db3fb2c438f1d58de35577c951bc27ea0d41ef74968de4a480a1a59e39b"),
    // All official TinyASR language packs (.tzf.gz wire digests)
    ("am.tzf", "51a75b6df8bdc1b1d220015c5a9849499dfe63b8e1c59b7e9d4fa5777f6bb827"),
    ("ar.tzf", "ab77dcb6a17fd2b4b0d0ecf1534f6b1147ab28dbabcd6e5a4c4340bdd5eeb4e3"),
    ("be.tzf", "550c75a2e67f7d9a8f9a294a30d174ea3d4e6823035ce7905581f034c406f744"),
    ("bg-sr-hr-bs-sl-mk.tzf", "5a0818f88129b4ca15a6e5684901329a056661d9b8b8025d69ac8bb242d9d189"),
    ("bn.tzf", "acf676cdf33b97072f83224a5af7af105f1a4d86d7e448b6a4afc5d387cba791"),
    ("el.tzf", "d3f8672c1908d2bcc34c92ee33b32ea89deea0c0e94559b923d5b4a7f3cc2361"),
    ("en-es-it-pt.tzf", "7f2dcfcf16abd076769291aff538afa48ae08697c1ec69b90c7b9896f28b2e20"),
    ("en-fa.tzf", "026ec5da9f9eede7619f2c18e1fe2766a389dd6368f998572d2edc7cb9e36411"),
    ("en-km.tzf", "3c967ecf85208ef859f8610084df306b844f01a82f072aeda1413f960774d590"),
    ("en-ru-uk.tzf", "5215d4e6c90b9c119f1267862d83833ba5b6ea9c28c5df4ebefe4265e26f2f53"),
    ("fa.tzf", "88dce8f9af55e337f325834222808017fe5764a35e5a8ac52375b4779808e71f"),
    ("fr-de.tzf", "bad824503ae2250abab9004e36e863746e540209e01200a2294314e185a6b226"),
    ("gu-bn-pa-si-or-as.tzf", "5199fb8981ed019731d7baa1b078043607814b9c10ee76f0ef741a4583d9c83d"),
    ("he.tzf", "dcda824d137c690816796803af6dfccaab82beb3a1d9387e446803b12aa2d365"),
    ("hi-mr-ur.tzf", "e3e961db0dfb0fc7508b70015280a1e7aae97d5a458840ca08b7d475e59a94ed"),
    ("hu-fi-et.tzf", "1a9748a89206e1dd0d34111d36e9c26e6ce81118da9258287601adcaaebca353"),
    ("id-ms.tzf", "5f4dc3a9a59b4ffbac3dfcef3cbd487c1859cb3967f38c1400e7a85230ae7eac"),
    ("ja.tzf", "a45ae9ceefd835f445129186d305162ee40a2c7603b2c8bd762e4a51cbb303d7"),
    ("ka-hy.tzf", "28977ea8f4dae34968e1bc8f717dc8c34773fdbad97e5991c4fa369e22e5d73b"),
    ("kk-ky.tzf", "9af0bc3bb49824d7c5e02a9f81118b19d5d8984af75479a8ab18e8e0ccc7bd12"),
    ("ko.tzf", "90628502ceb88b0d06f7d47a0d01f2a2c5be7ff5df940050c8a58837396a24f0"),
    ("ku.tzf", "142e1985f19571e75761fecd7d40d27d67f6c21090e4245cdebbb28205b08ae8"),
    ("lt-lv.tzf", "908d833e27a77289c20ff114b9567e45836d33eb7b79af037df649906b7d6991"),
    ("mn.tzf", "4ad0c074a4996f2e7de27a96504b5967fb53dc218b1c701c7c7b34d87f50f295"),
    ("my.tzf", "d0deec7b8c745e5f66424c3b98e745d300b0c5f881372a040216dfcbdffda7ce"),
    ("nl-sv-no-da-is-af.tzf", "f3953e13b986071c11fc333ae6d9ca973fc0a67e9364fb5203e4ac7082e8d234"),
    ("pl-cs-sk.tzf", "66ecf9a7b787e9dc77e8b1eb56357e38f309101ea8c531825b34961f8da891fd"),
    ("ro-sq.tzf", "3ded1e7a2330cf38ebabbf1521d90f91ab6f3c32fbf01be009910fc190546d91"),
    ("ta-te-kn-ml.tzf", "650a602c38c3472f0edc7aed79419fa059dc1b8887dc2e49e2333503add04853"),
    ("tg.tzf", "362f72d70df36b7c7dfeb78b440165d2c3035468dcb39eed0997aa371ebe2f69"),
    ("th-lo.tzf", "0293cfe94a3a344c308365e348570427d6436f7bcc737da961d69eedc4c2b7d8"),
    ("tk.tzf", "17c8a03f92f6a80f3d20536fea81b685b8fe801f7b2226c767cf0f27fb27c967"),
    ("tr-az.tzf", "8c24de3262e4615cb0734a32be7ebf9e48eaddf60d9a9bfd4f95d16bb0691a78"),
    ("tt-ba.tzf", "3417ec872ce7cd9fff0935534a01d788d05b66d5c3e1b6c84f2b46d020442052"),
    ("uz.tzf", "28593eb4d94907077162a508c3953913e25ee1ae7e1c49888812e86e4a955546"),
    ("vi.tzf", "57435cb0ccc03aabd571b15fe550dcb5474f7abc75d4e7f541aaa7d5cf6d25fe"),
    ("yue.tzf", "8e7cce5aed5c546930259bb7f0eb5073b72194c2a403775b5b30e00c32fec29e"),
    ("zh.tzf", "533cd1ccf30fc6f4e0308dfa81f80f0323bacc51a927c1850a24e7a8e176bb59"),
];

/// Returns the pinned download SHA-256 digest (hex lowercase) for `filename`, if known.
pub fn pinned_sha256(filename: &str) -> Option<&'static str> {
    PINNED_DOWNLOAD_SHA256
        .iter()
        .find_map(|(name, digest)| (*name == filename).then_some(*digest))
}

/// Returns the required pinned SHA-256 digest for `filename`, rejecting unpinned model files.
pub fn require_pinned_sha256(filename: &str) -> Result<&'static str, String> {
    pinned_sha256(filename).ok_or_else(|| {
        format!("refusing to download unpinned model file '{filename}': no pinned SHA-256")
    })
}

/// Computes the lowercase hex SHA-256 digest of a file (zero external dependencies).
pub fn sha256_file_hex(path: &Path) -> Result<String, String> {
    let mut f = fs::File::open(path)
        .map_err(|e| format!("failed to open {} for SHA-256 check: {e}", path.display()))?;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    loop {
        let n = std::io::Read::read(&mut f, &mut buf)
            .map_err(|e| format!("failed reading {} for SHA-256 check: {e}", path.display()))?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
    }
    Ok(hasher.finalize_hex())
}

#[cfg(feature = "download")]
fn verify_digest_or_remove(
    filename: &str,
    expected: &str,
    actual: &str,
    tmp_path: &Path,
) -> Result<(), String> {
    if !actual.eq_ignore_ascii_case(expected) {
        let _ = fs::remove_file(tmp_path);
        return Err(format!(
            "SHA-256 mismatch for {filename}: expected {expected}, got {actual}"
        ));
    }
    Ok(())
}

#[cfg(feature = "download")]
struct HashingReader<R> {
    inner: R,
    hasher: Sha256,
}

#[cfg(feature = "download")]
impl<R> HashingReader<R> {
    fn new(inner: R) -> Self {
        Self {
            inner,
            hasher: Sha256::new(),
        }
    }

    fn finalize_hex(self) -> String {
        self.hasher.finalize_hex()
    }
}

#[cfg(feature = "download")]
impl<R: Read> Read for HashingReader<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.hasher.update(&buf[..n]);
        }
        Ok(n)
    }
}

#[cfg(feature = "download")]
fn verify_and_gunzip_stream<R: Read>(
    reader: R,
    filename: &str,
    expected_gz_sha256: &str,
    tmp_path: &Path,
) -> Result<u64, String> {
    let mut hashing = HashingReader::new(reader);
    let mut decoder = GzDecoder::new(&mut hashing);
    let mut out = File::create(tmp_path)
        .map_err(|e| format!("failed to create {}: {e}", tmp_path.display()))?;

    let written = io::copy(&mut decoder, &mut out).map_err(|e| {
        let _ = fs::remove_file(tmp_path);
        format!("failed while downloading/decompressing {filename}.gz: {e}")
    })?;
    out.flush()
        .map_err(|e| format!("failed to flush {}: {e}", tmp_path.display()))?;
    let _ = out.sync_all();
    drop(out);
    drop(decoder);

    // Drain any trailing bytes after the gzip member so the SHA-256 covers the entire stream.
    io::copy(&mut hashing, &mut io::sink()).map_err(|e| {
        let _ = fs::remove_file(tmp_path);
        format!("failed finishing stream for {filename}.gz: {e}")
    })?;
    let actual = hashing.finalize_hex();
    verify_digest_or_remove(filename, expected_gz_sha256, &actual, tmp_path)?;
    Ok(written)
}

#[cfg(feature = "download")]
fn http_agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(15))
        .timeout_read(std::time::Duration::from_secs(60))
        .timeout_write(std::time::Duration::from_secs(30))
        .build()
}

/// Minimal FIPS 180-4 SHA-256 implementation using only Rust stdlib.
/// Computes a lowercase hex SHA-256 digest of `data` (pure Rust, zero external crates).
pub fn sha256_hex(data: &[u8]) -> String {
    let mut h = Sha256::new();
    h.update(data);
    h.finalize_hex()
}

struct Sha256 {
    state: [u32; 8],
    buf: [u8; 64],
    buf_len: usize,
    total_bits: u64,
}

impl Sha256 {
    fn new() -> Self {
        Self {
            state: [
                0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a,
                0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19,
            ],
            buf: [0u8; 64],
            buf_len: 0,
            total_bits: 0,
        }
    }

    fn update(&mut self, mut data: &[u8]) {
        self.total_bits = self.total_bits.wrapping_add((data.len() as u64) * 8);
        if self.buf_len > 0 {
            let take = (64 - self.buf_len).min(data.len());
            self.buf[self.buf_len..self.buf_len + take].copy_from_slice(&data[..take]);
            self.buf_len += take;
            data = &data[take..];
            if self.buf_len == 64 {
                let block = self.buf;
                self.compress(&block);
                self.buf_len = 0;
            }
        }
        let (chunks, rem) = data.as_chunks::<64>();
        for chunk in chunks {
            self.compress(chunk);
        }
        if !rem.is_empty() {
            self.buf[..rem.len()].copy_from_slice(rem);
            self.buf_len = rem.len();
        }
    }

    fn finalize_hex(mut self) -> String {
        let mut pad = [0u8; 128];
        pad[0] = 0x80;
        let rem = self.buf_len;
        let pad_len = if rem < 56 { 56 - rem } else { 120 - rem };
        let total = self.total_bits;
        self.update(&pad[..pad_len]);
        self.update(&total.to_be_bytes());
        let mut out = String::with_capacity(64);
        for word in self.state {
            use std::fmt::Write as _;
            let _ = write!(out, "{word:08x}");
        }
        out
    }

    fn compress(&mut self, block: &[u8; 64]) {
        const K: [u32; 64] = [
            0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
            0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
            0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
            0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
            0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
            0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
            0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
            0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
        ];
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes([
                block[i * 4],
                block[i * 4 + 1],
                block[i * 4 + 2],
                block[i * 4 + 3],
            ]);
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16].wrapping_add(s0).wrapping_add(w[i - 7]).wrapping_add(s1);
        }
        let [mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut h] = self.state;
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = h.wrapping_add(s1).wrapping_add(ch).wrapping_add(K[i]).wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            h = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        self.state[0] = self.state[0].wrapping_add(a);
        self.state[1] = self.state[1].wrapping_add(b);
        self.state[2] = self.state[2].wrapping_add(c);
        self.state[3] = self.state[3].wrapping_add(d);
        self.state[4] = self.state[4].wrapping_add(e);
        self.state[5] = self.state[5].wrapping_add(f);
        self.state[6] = self.state[6].wrapping_add(g);
        self.state[7] = self.state[7].wrapping_add(h);
    }
}

#[derive(Debug, Clone, Copy)]
pub struct LangMeta {
    pub code: &'static str,
    pub name: &'static str,
    pub native: &'static str,
    pub pack: &'static str,
}

/// Curated catalog of TinyASR languages with display names and official `.tzf` pack mappings.
pub const LANG_CATALOG: &[LangMeta] = &[
    LangMeta { code: "fi", name: "Finnish", native: "Suomi", pack: "hu-fi-et.tzf" },
    LangMeta { code: "en", name: "English", native: "English", pack: "en-ru-uk.tzf" },
    LangMeta { code: "sv", name: "Swedish", native: "Svenska", pack: "nl-sv-no-da-is-af.tzf" },
    LangMeta { code: "et", name: "Estonian", native: "Eesti", pack: "hu-fi-et.tzf" },
    LangMeta { code: "hu", name: "Hungarian", native: "Magyar", pack: "hu-fi-et.tzf" },
    LangMeta { code: "de", name: "German", native: "Deutsch", pack: "fr-de.tzf" },
    LangMeta { code: "fr", name: "French", native: "Français", pack: "fr-de.tzf" },
    LangMeta { code: "es", name: "Spanish", native: "Español", pack: "en-es-it-pt.tzf" },
    LangMeta { code: "it", name: "Italian", native: "Italiano", pack: "en-es-it-pt.tzf" },
    LangMeta { code: "pt", name: "Portuguese", native: "Português", pack: "en-es-it-pt.tzf" },
    LangMeta { code: "nl", name: "Dutch", native: "Nederlands", pack: "nl-sv-no-da-is-af.tzf" },
    LangMeta { code: "no", name: "Norwegian", native: "Norsk", pack: "nl-sv-no-da-is-af.tzf" },
    LangMeta { code: "da", name: "Danish", native: "Dansk", pack: "nl-sv-no-da-is-af.tzf" },
    LangMeta { code: "is", name: "Icelandic", native: "Íslenska", pack: "nl-sv-no-da-is-af.tzf" },
    LangMeta { code: "ru", name: "Russian", native: "Русский", pack: "en-ru-uk.tzf" },
    LangMeta { code: "uk", name: "Ukrainian", native: "Українська", pack: "en-ru-uk.tzf" },
    LangMeta { code: "pl", name: "Polish", native: "Polski", pack: "pl-cs-sk.tzf" },
    LangMeta { code: "cs", name: "Czech", native: "Čeština", pack: "pl-cs-sk.tzf" },
    LangMeta { code: "sk", name: "Slovak", native: "Slovenčina", pack: "pl-cs-sk.tzf" },
    LangMeta { code: "lt", name: "Lithuanian", native: "Lietuvių", pack: "lt-lv.tzf" },
    LangMeta { code: "lv", name: "Latvian", native: "Latviešu", pack: "lt-lv.tzf" },
    LangMeta { code: "ja", name: "Japanese", native: "日本語", pack: "ja.tzf" },
    LangMeta { code: "ko", name: "Korean", native: "한국어", pack: "ko.tzf" },
    LangMeta { code: "zh", name: "Chinese", native: "中文", pack: "zh.tzf" },
    LangMeta { code: "yue", name: "Cantonese", native: "粵語", pack: "yue.tzf" },
    LangMeta { code: "ar", name: "Arabic", native: "العربية", pack: "ar.tzf" },
    LangMeta { code: "tr", name: "Turkish", native: "Türkçe", pack: "tr-az.tzf" },
    LangMeta { code: "el", name: "Greek", native: "Ελληνικά", pack: "el.tzf" },
    LangMeta { code: "he", name: "Hebrew", native: "עברית", pack: "he.tzf" },
    LangMeta { code: "fa", name: "Persian", native: "فارسی", pack: "fa.tzf" },
    LangMeta { code: "hi", name: "Hindi", native: "हिन्दी", pack: "hi-mr-ur.tzf" },
    LangMeta { code: "vi", name: "Vietnamese", native: "Tiếng Việt", pack: "vi.tzf" },
    LangMeta { code: "id", name: "Indonesian", native: "Bahasa Indonesia", pack: "id-ms.tzf" },
    LangMeta { code: "th", name: "Thai", native: "ไทย", pack: "th-lo.tzf" },
    LangMeta { code: "ro", name: "Romanian", native: "Română", pack: "ro-sq.tzf" },
    LangMeta { code: "bg", name: "Bulgarian", native: "Български", pack: "bg-sr-hr-bs-sl-mk.tzf" },
    LangMeta { code: "hr", name: "Croatian", native: "Hrvatski", pack: "bg-sr-hr-bs-sl-mk.tzf" },
    LangMeta { code: "sr", name: "Serbian", native: "Српски", pack: "bg-sr-hr-bs-sl-mk.tzf" },
    LangMeta { code: "sl", name: "Slovenian", native: "Slovenščina", pack: "bg-sr-hr-bs-sl-mk.tzf" },
];

/// Maps normalized language codes to their official TinyASR `.tzf` pack filename (uncompressed).
pub fn default_pack_for_lang(lang: &str) -> Option<&'static str> {
    let base = lang.trim().to_ascii_lowercase().replace('_', "-");
    let primary = base.split('-').next().unwrap_or("");
    if let Some(meta) = LANG_CATALOG.iter().find(|m| m.code == primary) {
        return Some(meta.pack);
    }
    match primary {
        "nb" | "nn" | "af" => Some("nl-sv-no-da-is-af.tzf"),
        "bs" | "mk" => Some("bg-sr-hr-bs-sl-mk.tzf"),
        "sq" => Some("ro-sq.tzf"),
        "az" => Some("tr-az.tzf"),
        "ms" => Some("id-ms.tzf"),
        "lo" => Some("th-lo.tzf"),
        "mr" | "ur" => Some("hi-mr-ur.tzf"),
        "ta" | "te" | "kn" | "ml" => Some("ta-te-kn-ml.tzf"),
        "gu" | "bn" | "pa" | "si" | "or" | "as" => Some("gu-bn-pa-si-or-as.tzf"),
        "ka" | "hy" => Some("ka-hy.tzf"),
        "kk" | "ky" => Some("kk-ky.tzf"),
        "tt" | "ba" => Some("tt-ba.tzf"),
        "uz" => Some("uz.tzf"),
        "be" => Some("be.tzf"),
        "am" => Some("am.tzf"),
        "ku" => Some("ku.tzf"),
        "mn" => Some("mn.tzf"),
        "my" => Some("my.tzf"),
        "tg" => Some("tg.tzf"),
        "tk" => Some("tk.tzf"),
        "km" => Some("en-km.tzf"),
        _ => None,
    }
}

pub fn pack_for_lang(lang: &str, overrides: &BTreeMap<String, String>) -> Result<String, String> {
    if let Some(custom) = overrides.get(lang) {
        return Ok(custom.clone());
    }
    let lower = lang.trim().to_ascii_lowercase();
    if let Some(custom) = overrides.get(&lower) {
        return Ok(custom.clone());
    }
    default_pack_for_lang(lang)
        .map(str::to_string)
        .ok_or_else(|| {
            format!(
                "unknown TinyASR language code '{lang}'. Add a pack override in config.toml [languages.pack_overrides]."
            )
        })
}

/// Returns the Hugging Face `.gz` download URL for an uncompressed TinyASR filename
/// (e.g. `"hu-fi-et.tzf"` -> `"https://.../hu-fi-et.tzf.gz"`).
pub fn hf_gz_url(uncompressed_name: &str) -> String {
    format!("{HF_BASE_URL}/{uncompressed_name}.gz")
}

/// Ensures required model files for `langs` (+ Silero VAD, optionally tinylid and tinypar) exist locally.
#[cfg(feature = "download")]
pub fn download_models(
    models_dir: &Path,
    langs: &[String],
    overrides: &BTreeMap<String, String>,
    include_lid: bool,
    include_para: bool,
    force: bool,
) -> Result<Vec<PathBuf>, String> {
    fs::create_dir_all(models_dir)
        .map_err(|e| format!("failed to create models dir {}: {e}", models_dir.display()))?;

    let mut files_to_fetch: BTreeSet<String> = BTreeSet::new();
    files_to_fetch.insert(VAD_FILE.to_string());
    if include_lid {
        files_to_fetch.insert(LID_FILE.to_string());
    }
    if include_para {
        files_to_fetch.insert(PARA_FILE.to_string());
    }
    for lang in langs {
        let pack = pack_for_lang(lang, overrides)?;
        files_to_fetch.insert(pack);
    }

    let mut paths = Vec::new();
    for file_name in files_to_fetch {
        let dest = models_dir.join(&file_name);
        if dest.exists() && !force {
            eprintln!("[models] already present: {}", dest.display());
            paths.push(dest);
            continue;
        }
        download_and_gunzip(&file_name, &dest, None)?;
        paths.push(dest);
    }

    Ok(paths)
}

/// Downloads a single `.tzf` / `.bin` / `.onnx` model file with optional progress callback `(0..=100)`.
#[cfg(feature = "download")]
pub fn download_file_with_progress<F>(
    models_dir: &Path,
    uncompressed_name: &str,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    fs::create_dir_all(models_dir)
        .map_err(|e| format!("failed to create models dir {}: {e}", models_dir.display()))?;
    let dest = models_dir.join(uncompressed_name);
    if dest.exists() {
        on_progress(100);
        return Ok(dest);
    }
    download_and_gunzip(uncompressed_name, &dest, Some(&mut on_progress))?;
    on_progress(100);
    Ok(dest)
}

/// Downloads an uncompressed model file directly from `url` (e.g. `speaker_wespeaker.onnx`)
/// with progress reporting `(0..=100)` and atomic temp-file rename.
#[cfg(feature = "download")]
pub fn download_raw_url_with_progress<F>(
    models_dir: &Path,
    dest_name: &str,
    url: &str,
    mut on_progress: F,
) -> Result<PathBuf, String>
where
    F: FnMut(u8),
{
    fs::create_dir_all(models_dir)
        .map_err(|e| format!("failed to create models dir {}: {e}", models_dir.display()))?;
    let dest = models_dir.join(dest_name);
    if dest.exists() {
        on_progress(100);
        return Ok(dest);
    }
    let expected = require_pinned_sha256(dest_name)?;
    eprintln!("[models] downloading {url} ...");
    let resp = http_agent()
        .get(url)
        .set("User-Agent", "tiny-dictate/0.2")
        .call()
        .map_err(|e| format!("failed to download {url}: {e}"))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());

    let tmp_path = dest.with_extension(format!("tmp.{}", std::process::id()));
    let mut reader = ProgressReader::new(
        resp.into_reader(),
        total_bytes,
        dest_name,
        Some(&mut on_progress),
    );
    let mut out = File::create(&tmp_path)
        .map_err(|e| format!("failed to create {}: {e}", tmp_path.display()))?;
    let written = io::copy(&mut reader, &mut out).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed downloading {dest_name}: {e}")
    })?;
    out.flush()
        .map_err(|e| format!("failed flushing {}: {e}", tmp_path.display()))?;
    let _ = out.sync_all();
    drop(out);
    let actual = sha256_file_hex(&tmp_path)?;
    verify_digest_or_remove(dest_name, expected, &actual, &tmp_path)?;
    fs::rename(&tmp_path, &dest).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed finalizing {}: {e}", dest.display())
    })?;
    eprintln!(
        "\r[models] saved {} ({:.1} MiB)            ",
        dest.display(),
        written as f64 / (1024.0 * 1024.0)
    );
    on_progress(100);
    Ok(dest)
}

#[cfg(feature = "download")]
fn download_and_gunzip(
    uncompressed_name: &str,
    dest: &Path,
    progress_cb: Option<&mut dyn FnMut(u8)>,
) -> Result<(), String> {
    let expected = require_pinned_sha256(uncompressed_name)?;
    let gz_name = format!("{uncompressed_name}.gz");
    let url = format!("{HF_BASE_URL}/{gz_name}");
    eprintln!("[models] downloading {url} ...");

    let resp = http_agent()
        .get(&url)
        .set("User-Agent", "tiny-dictate/0.2")
        .call()
        .map_err(|e| format!("failed to download {url}: {e}"))?;

    let total_bytes = resp
        .header("Content-Length")
        .and_then(|v| v.parse::<u64>().ok());

    let tmp_path = dest.with_extension(format!("tmp.{}", std::process::id()));
    let reader = ProgressReader::new(resp.into_reader(), total_bytes, &gz_name, progress_cb);
    let written = verify_and_gunzip_stream(reader, uncompressed_name, expected, &tmp_path)?;

    fs::rename(&tmp_path, dest).map_err(|e| {
        let _ = fs::remove_file(&tmp_path);
        format!("failed to finalize {}: {e}", dest.display())
    })?;

    eprintln!(
        "\r[models] saved {} ({:.1} MiB uncompressed)            ",
        dest.display(),
        written as f64 / (1024.0 * 1024.0)
    );
    Ok(())
}

/// Lists downloaded model files in `models_dir`.
pub fn list_local_models(models_dir: &Path) -> Result<Vec<(String, u64)>, String> {
    if !models_dir.exists() {
        return Ok(Vec::new());
    }
    let mut entries = Vec::new();
    let rd = fs::read_dir(models_dir)
        .map_err(|e| format!("failed to read {}: {e}", models_dir.display()))?;
    for entry in rd.flatten() {
        let path = entry.path();
        if path.is_file()
            && let Ok(meta) = entry.metadata()
        {
            entries.push((entry.file_name().to_string_lossy().into_owned(), meta.len()));
        }
    }
    entries.sort_by(|a, b| a.0.cmp(&b.0));
    Ok(entries)
}

#[cfg(feature = "download")]
struct ProgressReader<'a, R> {
    inner: R,
    total: Option<u64>,
    read: u64,
    last_printed: u64,
    last_pct: u8,
    label: String,
    cb: Option<&'a mut dyn FnMut(u8)>,
}

#[cfg(feature = "download")]
impl<'a, R> ProgressReader<'a, R> {
    fn new(
        inner: R,
        total: Option<u64>,
        label: &str,
        cb: Option<&'a mut dyn FnMut(u8)>,
    ) -> Self {
        Self {
            inner,
            total,
            read: 0,
            last_printed: 0,
            last_pct: 0,
            label: label.to_string(),
            cb,
        }
    }
}

#[cfg(feature = "download")]
impl<R: Read> Read for ProgressReader<'_, R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.read += n as u64;
        if let Some(total) = self.total {
            let pct = ((self.read as f64 / total.max(1) as f64) * 99.0).clamp(0.0, 99.0) as u8;
            if pct >= self.last_pct.saturating_add(4) || n == 0 {
                self.last_pct = pct;
                if let Some(cb) = self.cb.as_deref_mut() {
                    cb(pct);
                }
            }
        }
        if self.read - self.last_printed >= 2 * 1024 * 1024 || n == 0 {
            self.last_printed = self.read;
            let mb = self.read as f64 / (1024.0 * 1024.0);
            if let Some(total) = self.total {
                let total_mb = total as f64 / (1024.0 * 1024.0);
                let pct = (self.read as f64 / total.max(1) as f64) * 100.0;
                eprint!(
                    "\r[models] {}: {:.1} / {:.1} MiB ({:.0}%)",
                    self.label, mb, total_mb, pct
                );
            } else {
                eprint!("\r[models] {}: {:.1} MiB", self.label, mb);
            }
            let _ = io::stderr().flush();
        }
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn maps_finnish_and_english_packs() {
        assert_eq!(default_pack_for_lang("fi"), Some("hu-fi-et.tzf"));
        assert_eq!(default_pack_for_lang("en"), Some("en-ru-uk.tzf"));
        assert_eq!(default_pack_for_lang("EN"), Some("en-ru-uk.tzf"));
        assert_eq!(default_pack_for_lang("sv"), Some("nl-sv-no-da-is-af.tzf"));
        assert!(LANG_CATALOG.len() >= 30);
    }

    #[test]
    fn sha256_matches_standard_test_vector() {
        let mut h = Sha256::new();
        h.update(b"abc");
        assert_eq!(
            h.finalize_hex(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }

    #[test]
    fn hf_base_url_uses_pinned_revision_not_main() {
        assert!(
            !HF_BASE_URL.contains("/main/"),
            "HF_BASE_URL must not point to mutable /main/: {HF_BASE_URL}"
        );
        assert!(
            HF_BASE_URL.contains(&format!("/resolve/{HF_REVISION}/")),
            "HF_BASE_URL must embed HF_REVISION ({HF_REVISION}): {HF_BASE_URL}"
        );
        let sample = hf_gz_url("hu-fi-et.tzf");
        assert!(!sample.contains("/main/"));
        assert!(sample.ends_with("/hu-fi-et.tzf.gz"));
    }

    #[test]
    fn every_catalog_and_core_model_has_valid_sha256_pin_and_unpinned_is_rejected() {
        let is_hex64 = |s: &str| s.len() == 64 && s.bytes().all(|b| b.is_ascii_hexdigit());
        for core in [VAD_FILE, LID_FILE, PARA_FILE, "speaker_wespeaker.onnx"] {
            let pin = require_pinned_sha256(core).unwrap_or_else(|e| panic!("{core}: {e}"));
            assert!(is_hex64(pin), "invalid pin for {core}: {pin}");
        }
        for meta in LANG_CATALOG {
            let pin = require_pinned_sha256(meta.pack)
                .unwrap_or_else(|e| panic!("{} ({}): {e}", meta.code, meta.pack));
            assert!(is_hex64(pin), "invalid pin for {}: {pin}", meta.pack);
        }
        for extra_lang in [
            "nb", "nn", "af", "bs", "mk", "sq", "az", "ms", "lo", "mr", "ur", "ta", "te", "kn",
            "ml", "gu", "bn", "pa", "si", "or", "as", "ka", "hy", "kk", "ky", "tt", "ba", "uz",
            "be", "am", "ku", "mn", "my", "tg", "tk", "km",
        ] {
            let pack = default_pack_for_lang(extra_lang).expect(extra_lang);
            let pin = require_pinned_sha256(pack).unwrap_or_else(|e| panic!("{pack}: {e}"));
            assert!(is_hex64(pin), "invalid pin for {pack}: {pin}");
        }
        assert!(require_pinned_sha256("unpinned-custom.tzf").is_err());
    }

    #[cfg(feature = "download")]
    #[test]
    fn gunzip_stream_verifies_wire_sha256_and_rejects_mismatch() {
        use flate2::{Compression, write::GzEncoder};
        let mut enc = GzEncoder::new(Vec::new(), Compression::default());
        enc.write_all(b"tiny-dictate verified model payload").unwrap();
        let gz_bytes = enc.finish().unwrap();
        let expected = sha256_hex(&gz_bytes);

        let tmp = std::env::temp_dir().join(format!(
            "td-sha-verify-{}.tmp",
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let written = verify_and_gunzip_stream(&gz_bytes[..], "test.tzf", &expected, &tmp)
            .expect("matching wire sha256 should succeed");
        assert_eq!(written, 35);
        assert_eq!(
            fs::read(&tmp).unwrap(),
            b"tiny-dictate verified model payload"
        );
        let _ = fs::remove_file(&tmp);

        let bad_hash = "0".repeat(64);
        let err = verify_and_gunzip_stream(&gz_bytes[..], "test.tzf", &bad_hash, &tmp)
            .expect_err("mismatched wire sha256 must fail");
        assert!(err.contains("SHA-256 mismatch"), "got: {err}");
        assert!(!tmp.exists(), "temp file must be removed on mismatch");
    }
}
