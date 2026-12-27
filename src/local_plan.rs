//! What can run on this PC, and what it would cost: the catalog of models Lumilite can run itself, and the estimate
//! behind Settings -> This PC (graphics memory, memory and a comparative speed for a chosen setup).
//!
//! Pure: hardware comes in as a `Hw`, so everything here is unit-tested. The memory figures are fitted to
//! `llama-fit-params` dry runs of each file (its projected model + context + compute buffers, which a real load
//! matched within ~2% on an RTX 3060 Ti), not guessed from file sizes. Speed is deliberately comparative: tokens a
//! second differ from PC to PC, but "the same model with its experts in memory is about 3x slower" holds anywhere.
//!
//! Over the limit means spilling: on Windows a program that asks for more graphics memory than is free doesn't fail,
//! the driver quietly moves part of it into system memory and the model runs 5-10x slower. Measured 2026-11-27:
//! 100 -> 8.5 tokens/s once a 3D avatar took the last 110 MB. So the limit keeps a margin below the card's size.

use serde_json::{Value, json};

/// A model Lumilite can download and run with its own llama-server.
pub struct Model {
    pub id: &'static str,
    pub name: &'static str,
    pub blurb: &'static str,
    pub repo: &'static str,
    pub file: &'static str,
    pub bytes: u64,
    pub sha256: &'static str,
    /// The name sent to the server. Contains "qwen3" so llm.rs treats it as a model that reasons in its own template.
    pub api_name: &'static str,
    /// MiB of weights placed on the card when nothing is offloaded, and MiB that always stay in memory (embeddings).
    pub gpu_mib: f64,
    pub host_mib: f64,
    /// Offloadable units: expert layers for a mixture-of-experts model (--n-cpu-moe), whole layers for a dense one.
    pub units: u32,
    pub moe: bool,
    /// MiB moved from the card to memory per offloaded unit.
    pub unit_mib: f64,
    /// Share of an offloaded unit's bytes read for each token (a few experts out of many; 1.0 for a dense layer).
    pub active: f64,
    /// Context: fixed recurrent state (MiB) + KiB per token at f16 for the attention layers' cache.
    pub ctx_fixed_mib: f64,
    pub kv_kib_f16: f64,
    /// Working buffers: MiB at no context, plus MiB per 1024 tokens (card side, then memory side).
    pub compute_mib: f64,
    pub host_compute_mib: f64,
    pub max_ctx: u32,
    pub default_ctx: u32,
    /// Sampling the model card recommends with thinking off.
    pub temp: f64,
    pub top_p: f64,
    pub top_k: u32,
    pub presence: f64,
    /// It is kept on disk and read on demand through memory-mapping, so it costs almost no memory.
    /// A model with one must always be memory-mapped: lazy-loading the table depends on it.
    pub extra: Option<(&'static str, u64, &'static str)>,
    /// Extra flags for llama-server, e.g. metadata overrides a pinned build needs.
    pub overrides: &'static [&'static str],
    /// The checksum a copy downloaded before Lumilite recorded checksums on disk has. When it differs from sha256 the
    /// file was replaced upstream, and that copy is offered as an update (it still runs meanwhile).
    pub old_sha256: Option<&'static str>,
    /// MiB of graphics memory its multi-token-prediction head costs when it drafts tokens (0: it has none), and the
    /// part that is its experts, which go to memory with the rest when every expert layer is there. The head guesses
    /// the next tokens and the model checks them in one pass, so it writes faster with the same output.
    pub mtp_mib: f64,
    pub mtp_experts_mib: f64,
    /// Its picture reader (a llama.cpp "mmproj" projector), if it can see: (file in the repo, bytes, sha256). Optional:
    /// downloaded and loaded only when Settings -> This PC's "Let it see images" is on (local.chat.vision).
    pub vision: Option<(&'static str, u64, &'static str)>,
    /// The repo the picture reader comes from, when the model's own repo has none.
    pub vision_repo: Option<&'static str>,
    /// The folder under the models folder its files go in, for a repo that keeps them at its top level. None: the
    /// path inside the repo is used as it is.
    pub folder: Option<&'static str>,
}

pub const CATALOG: &[Model] = &[
    Model {
        id: "bonsai25-27b",
        name: "Bonsai 2.5 27B",
        blurb: "Qwen3.8 27B squeezed to 1.76 bits a weight by Prism ML. The strongest at tools and coding that fits an 8 GB card.",
        repo: "prism-ml/Ternary-Bonsai-2.5-27B-GGUF",
        file: "Ternary-Bonsai-2.5-27B-PTQ1_0.gguf",
        bytes: 5_993_834_848,
        sha256: "929560ec9d37cf3cadd4b00cc87b51c570082a628dd830b4692dc0b2ed18dbbe",
        api_name: "qwen3.8-bonsai-2.5-27b",
        gpu_mib: 5440.0,
        host_mib: 265.0,
        units: 64,
        moe: false,
        unit_mib: 85.0,
        active: 1.0,
        ctx_fixed_mib: 149.0,
        kv_kib_f16: 64.0,
        compute_mib: 525.0,
        host_compute_mib: 40.0,
        max_ctx: 131072,
        default_ctx: 16384,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: None,
        overrides: &[],
        old_sha256: None,
        vision: None,
        vision_repo: None,
        folder: None,
        mtp_mib: 0.0,
        mtp_experts_mib: 0.0,
    },
    Model {
        id: "qwen36-35b-a3b",
        name: "Qwen3.6 35B-A3B",
        blurb: "A mixture of experts: 35B in all, about 3B used per word. Its experts can live in system memory, so it runs on small cards if the PC has 24 GB or more.",
        repo: "unsloth/Qwen3.6-35B-A3B-GGUF",
        file: "Qwen3.6-35B-A3B-UD-IQ4_XS.gguf",
        bytes: 17_730_509_792,
        sha256: "649d7508507b84638732c4f52c24c8b15843c6dca2f3ff793ae07c14a67ebbb3",
        api_name: "qwen3.6-35b-a3b",
        gpu_mib: 16383.0,
        host_mib: 515.0,
        units: 40,
        moe: true,
        unit_mib: 361.5,
        active: 0.034, // 8 of 256 experts + the shared one
        ctx_fixed_mib: 62.0,
        kv_kib_f16: 20.0,
        compute_mib: 505.0,
        host_compute_mib: 16.0,
        max_ctx: 262144,
        default_ctx: 65536,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: None,
        overrides: &[],
        old_sha256: None,
        vision: None,
        vision_repo: None,
        folder: None,
        mtp_mib: 0.0,
        mtp_experts_mib: 0.0,
    },
    Model {
        id: "qwen4-35b-a3b",
        name: "Qwen4 35B-A3B",
        blurb: "The new one: 1M context, 256 experts, and an n-gram table it reads from disk, so it fits 32 GB PCs. Strongest at long documents and tools.",
        repo: "unsloth/Qwen4-35B-A3B-GGUF",
        file: "UD-IQ3_XXS/Qwen4-35B-A3B-UD-IQ3_XXS-00001-of-00002.gguf",
        bytes: 17_214_963_808,
        sha256: "baf836c679dd4613b4a91948a70e9aa7ca7ce4f5195083f9e46b60b6c0cd9f30",
        api_name: "qwen4-35b-a3b",
        gpu_mib: 16000.0,
        host_mib: 500.0,
        units: 40,
        moe: true,
        unit_mib: 355.0,
        active: 0.034, // 8 of 256 experts + the shared one
        ctx_fixed_mib: 70.0,
        kv_kib_f16: 18.0,
        compute_mib: 520.0,
        host_compute_mib: 16.0,
        max_ctx: 262144,
        default_ctx: 65536,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: Some(("UD-IQ3_XXS/Qwen4-35B-A3B-UD-IQ3_XXS-00002-of-00002.gguf", 11_520_258_240, "419b93856e79a6f2338160d98d3b6b75042c57786af92c3010405b7b808dc4b4")),
        // Prism b12303 knows the Qwen4 architecture but not its "qwen4" pre-tokenizer name.
        // Mainline maps qwen4 to the qwen35 rules plus ignore_merges; until Prism catches up,
        // point the tokenizer at the qwen35 rules it does know.
        overrides: &["--override-kv", "tokenizer.ggml.pre=str:qwen35"],
        // 2026-12-07: Qwen's official MTP head replaced the first file's (same size). On the RTX 3060 Ti, 2 drafts,
        // all experts in memory: 26.3 -> 30.6 tokens/s (the old head: 28.7); 79% of drafts accepted (old: 66%).
        old_sha256: Some("5dd9d1b30830d9573649aa1d2d2e5a6533e2f6c8eba27bd6e042c6a2adb50ecb"),
        // Unsloth's BF16 projector, the same bytes Strata pins for this model (it reads it with strata-vision)
        vision: Some(("mmproj-BF16.gguf", 902_822_144, "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e")),
        vision_repo: None,
        folder: None,
        mtp_mib: 930.0,       // measured: +930 MiB on the card with 2 drafts
        mtp_experts_mib: 392.0, // +538 once its experts are in memory too
    },
    Model {
        id: "qwen4-35b-a3b-q4km",
        name: "Qwen4 35B-A3B · Q4_K_M",
        blurb: "The same Qwen4 35B-A3B one step up from the 3-bit default: sharper on hard reasoning and code, a few GB bigger. For Strata and llama.cpp alike.",
        repo: "unsloth/Qwen4-35B-A3B-GGUF",
        file: "UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00001-of-00002.gguf",
        bytes: 23_664_328_800,
        sha256: "bb2091e0443984bb21d06ac1329fb9930e8e7120",
        api_name: "qwen4-35b-a3b-q4km",
        gpu_mib: 19700.0,
        host_mib: 500.0,
        units: 40,
        moe: true,
        unit_mib: 355.0,
        active: 0.034, // 8 of 256 experts + the shared one
        ctx_fixed_mib: 70.0,
        kv_kib_f16: 18.0,
        compute_mib: 520.0,
        host_compute_mib: 16.0,
        max_ctx: 262144,
        default_ctx: 65536,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: Some(("UD-Q4_K_M/Qwen4-35B-A3B-UD-Q4_K_M-00002-of-00002.gguf", 11_520_258_240, "d07a191ed24f98cdb0e28a92d46696ef5ffbcfa3")),
        // Same reasoning as the IQ3_XXS entry: the pinned build doesn't know the "qwen4" pre-tokenizer name yet.
        overrides: &["--override-kv", "tokenizer.ggml.pre=str:qwen35"],
        old_sha256: None,
        // Unsloth's BF16 projector, the same bytes Strata pins for this model (it reads it with strata-vision)
        vision: Some(("mmproj-BF16.gguf", 902_822_144, "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e")),
        vision_repo: None,
        folder: None,
        // The MTP head: measured for the IQ3_XXS file; same head, same cost
        mtp_mib: 930.0,       // measured: +930 MiB on the card with 2 drafts
        mtp_experts_mib: 392.0, // +538 once its experts are in memory too
    },
    Model {
        id: "qwen4-35b-a3b-q5km",
        name: "Qwen4 35B-A3B · Q5_K_M",
        blurb: "A third step up from the 3-bit default: close to the full model on hard reasoning and code, still small enough for a 48 GB PC with the whole context. For Strata and llama.cpp alike.",
        repo: "unsloth/Qwen4-35B-A3B-GGUF",
        file: "UD-Q5_K_M/Qwen4-35B-A3B-UD-Q5_K_M-00001-of-00002.gguf",
        bytes: 27_017_822_816,
        sha256: "c771c1adb2327a9948a272853e727b2e416a2e8f05b1f2dd4dfc73a9cb05db5d",
        api_name: "qwen4-35b-a3b-q5km",
        gpu_mib: 23500.0,
        host_mib: 500.0,
        units: 40,
        moe: true,
        unit_mib: 355.0,
        active: 0.034, // 8 of 256 experts + the shared one
        ctx_fixed_mib: 70.0,
        kv_kib_f16: 18.0,
        compute_mib: 520.0,
        host_compute_mib: 16.0,
        max_ctx: 262144,
        default_ctx: 65536,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        // The same PLE shard Strata's Q5_K_XL row pins (byte-identical, checked against the HF API), so the
        // engine reads it with the same table; Strata runs this folder as that build.
        extra: Some(("UD-Q5_K_M/Qwen4-35B-A3B-UD-Q5_K_M-00002-of-00002.gguf", 15_360_344_256, "936673997e4764f046df6db5b59875c26b2b7cd0dfeb4e369458b02bb9c2f25e")),
        // Same reasoning as the IQ3_XXS entry: the pinned build doesn't know the "qwen4" pre-tokenizer name yet.
        overrides: &["--override-kv", "tokenizer.ggml.pre=str:qwen35"],
        old_sha256: None,
        // Unsloth's BF16 projector, the same bytes Strata pins for this model (it reads it with strata-vision)
        vision: Some(("mmproj-BF16.gguf", 902_822_144, "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e")),
        vision_repo: None,
        folder: None,
        // The MTP head: measured for the IQ3_XXS file; same head, same cost
        mtp_mib: 930.0,       // measured: +930 MiB on the card with 2 drafts
        mtp_experts_mib: 392.0, // +538 once its experts are in memory too
    },
    // personal editions only: the public one doesn't offer it (docs/editions.md)
    #[cfg(feature = "lumi")]
    Model {
        id: "qwen4-35b-a3b-uncensored-q5kxl",
        name: "Qwen4 35B-A3B Uncensored · Q5_K_XL",
        blurb: "A community edit of Qwen4 35B-A3B that refuses less, at 5 bits with an 8-bit lookup table. The biggest download here (50 GB); wants a 48 GB PC. For Strata and llama.cpp alike.",
        repo: "DarkKitsune/Qwen4-35B-A3B-Uncensored-UD-Q5_K_XL-PLEQ8_0",
        file: "qwen4-35b-a3b-UD-Q5_K_XL-00001-of-00002.gguf",
        bytes: 27_838_636_672,
        sha256: "4de7184e863b7631d4e130c915339da57e65134a9ed8b03adaf7e27a98135f3c",
        api_name: "qwen4-35b-a3b-uncensored-q5kxl",
        // from the file's own tensor sizes: 23024 MiB of experts in 40 layers, 2442 of the rest, 398 of embeddings
        gpu_mib: 25500.0,
        host_mib: 525.0,
        units: 40,
        moe: true,
        unit_mib: 575.0,
        active: 0.034, // 8 of 256 experts + the shared one
        ctx_fixed_mib: 70.0,
        kv_kib_f16: 18.0,
        compute_mib: 520.0,
        host_compute_mib: 16.0,
        max_ctx: 262144,
        default_ctx: 65536,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: Some(("qwen4-35b-a3b-UD-Q5_K_XL-00002-of-00002.gguf", 21_760_487_648, "f1ff5ab69df9530bbb40f7a534550e861a1d7acc10c3358c06c486273bf069c6")),
        // Same reasoning as the IQ3_XXS entry: the pinned build doesn't know the "qwen4" pre-tokenizer name yet.
        overrides: &["--override-kv", "tokenizer.ggml.pre=str:qwen35"],
        old_sha256: None,
        // The repo has no picture reader; only the text model was edited, so Unsloth's for the original fits
        vision: Some(("mmproj-BF16.gguf", 902_822_144, "db3ccef727493272bd338ca87a3e186caaf5fe442118de1c561f7e07ac15a70e")),
        vision_repo: Some("unsloth/Qwen4-35B-A3B-GGUF"),
        folder: Some("Qwen4-35B-A3B-Uncensored-UD-Q5_K_XL"),
        // The IQ3_XXS measurement plus what this file's MTP head is bigger by (630 MiB of experts, not 432)
        mtp_mib: 1130.0,
        mtp_experts_mib: 590.0,
    },
    Model {
        id: "qwen35-9b",
        name: "Qwen3.5 9B",
        blurb: "A smaller all-rounder for 6 GB cards, or for leaving room on bigger ones. Fine for chat and small edits; weaker at long coding tasks.",
        repo: "unsloth/Qwen3.5-9B-GGUF",
        file: "Qwen3.5-9B-Q4_K_M.gguf",
        bytes: 5_680_522_464,
        sha256: "03b74727a860a56338e042c4420bb3f04b2fec5734175f4cb9fa853daf52b7e8",
        api_name: "qwen3.5-9b",
        gpu_mib: 4861.0,
        host_mib: 545.0,
        units: 32,
        moe: false,
        unit_mib: 152.0,
        active: 1.0,
        ctx_fixed_mib: 50.0,
        kv_kib_f16: 32.0,
        compute_mib: 517.0,
        host_compute_mib: 32.0,
        max_ctx: 262144,
        default_ctx: 32768,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: None,
        overrides: &[],
        old_sha256: None,
        vision: None,
        vision_repo: None,
        folder: None,
        mtp_mib: 0.0,
        mtp_experts_mib: 0.0,
    },
    Model {
        id: "qwen35-4b",
        name: "Qwen3.5 4B",
        blurb: "The small one: runs on 4 GB cards, or on the processor alone at a usable pace. For questions and quick help more than real work.",
        repo: "unsloth/Qwen3.5-4B-GGUF",
        file: "Qwen3.5-4B-Q4_K_M.gguf",
        bytes: 2_740_937_888,
        sha256: "00fe7986ff5f6b463e62455821146049db6f9313603938a70800d1fb69ef11a4",
        api_name: "qwen3.5-4b",
        gpu_mib: 2603.0,
        host_mib: 497.0,
        units: 32,
        moe: false,
        unit_mib: 81.0,
        active: 1.0,
        ctx_fixed_mib: 50.0,
        kv_kib_f16: 32.0,
        compute_mib: 505.0,
        host_compute_mib: 20.0,
        max_ctx: 262144,
        default_ctx: 32768,
        temp: 0.7,
        top_p: 0.8,
        top_k: 20,
        presence: 1.5,
        extra: None,
        overrides: &[],
        old_sha256: None,
        vision: None,
        vision_repo: None,
        folder: None,
        mtp_mib: 0.0,
        mtp_experts_mib: 0.0,
    },
];

pub fn model(id: &str) -> Option<&'static Model> {
    CATALOG.iter().find(|m| m.id == id)
}

/// Chatterbox, Lumilite's speech engine (voice.rs runs it). Measured on an RTX 3060 Ti and a Ryzen 9 5950X.
pub const SPEECH_GPU_VRAM_MIB: f64 = 3500.0;
pub const SPEECH_GPU_RAM_MIB: f64 = 3200.0; // its process keeps ~3.2 GB resident even with the model on the card
pub const SPEECH_CPU_RAM_MIB: f64 = 4000.0;
/// Seconds of speech made per second of work: ~2.0 on a 448 GB/s card, ~0.5 on 32 processor threads.
const SPEECH_RT_GPU_PER_GBS: f64 = 2.0 / 448.0;
const SPEECH_RT_CPU_PER_THREAD: f64 = 0.5 / 32.0;

/// How much of each kind of memory bandwidth reading weights actually gets (fitted: Bonsai 49 tokens/s fully on a
/// 3060 Ti; Qwen3.6 ~24 tokens/s with 36-40 expert layers in dual-channel DDR4-3000).
const GPU_EFF: f64 = 0.62;
const RAM_EFF: f64 = 0.27;
/// Whole layers in memory read it far better than scattered experts (Qwen3.5 4B with 26 of 32 layers in memory:
/// ~9.5 tokens/s, about 46% of the bandwidth).
const RAM_EFF_DENSE: f64 = 0.46;
/// Cache types and their size against f16.
pub const CACHES: &[(&str, f64)] = &[("f16", 1.0), ("q8_0", 0.531), ("q4_0", 0.281)];
/// The CUDA runtime's share (inside the dry-run figures already), and what Windows needs to keep in memory.
const CUDA_MIB: f64 = 0.0; // the dry runs already cover it: a real load used ~2% less than projected
const RAM_KEEP_MIB: f64 = 3072.0;
pub const DEFAULT_MARGIN_MIB: f64 = 400.0;

#[derive(Clone, Debug, Default)]
pub struct Hw {
    pub gpu: String,
    pub vram_total: f64,
    pub vram_used: f64,
    pub ram_total: f64,
    pub ram_used: f64,
    pub threads: usize,
    pub gpu_gbs: f64,
    pub ram_gbs: f64,
}

/// Memory bandwidth (GB/s) of common NVIDIA cards; the longest matching name wins, so "3060 Ti" beats "3060".
const CARDS: &[(&str, f64)] = &[
    ("1060", 192.0), ("1070", 256.0), ("1080 Ti", 484.0), ("1080", 320.0), ("1650", 128.0), ("1660", 192.0),
    ("2060", 336.0), ("2070", 448.0), ("2080 Ti", 616.0), ("2080", 448.0),
    ("3050", 224.0), ("3060 Ti", 448.0), ("3060", 360.0), ("3070 Ti", 608.0), ("3070", 448.0), ("3080 Ti", 912.0),
    ("3080", 760.0), ("3090 Ti", 1008.0), ("3090", 936.0),
    ("4060 Ti", 288.0), ("4060", 272.0), ("4070 Ti", 504.0), ("4070", 504.0), ("4080", 717.0), ("4090", 1008.0),
    ("5060 Ti", 448.0), ("5060", 448.0), ("5070 Ti", 896.0), ("5070", 672.0), ("5080", 960.0), ("5090", 1792.0),
];

pub fn card_gbs(name: &str, vram_mib: f64) -> f64 {
    CARDS
        .iter()
        .filter(|(n, _)| name.contains(n))
        .max_by_key(|(n, _)| n.len())
        .map(|(_, b)| *b)
        .unwrap_or_else(|| if vram_mib > 0.0 { (vram_mib / 1024.0 * 45.0).clamp(150.0, 1000.0) } else { 0.0 })
}

/// Dual channel on desktop boards however many sticks; 8 bytes per transfer per channel.
pub fn ram_gbs(mts: u32, sticks: u32) -> f64 {
    let mts = if mts == 0 { 3200 } else { mts };
    let channels = sticks.clamp(1, 2) as f64;
    mts as f64 * 8.0 * channels / 1000.0
}

/// One setup to estimate. `offload` is expert layers (MoE) or layers (dense) kept in memory instead of on the card.
#[derive(Clone, Debug)]
pub struct Config {
    pub model: String,
    pub device: String, // gpu | split | cpu
    pub ctx: u32,
    pub cache: String,
    pub offload: u32,
    pub speech: String, // gpu | cpu | off
    pub margin: f64,
    /// How llama-server loads the model file: auto | low_ram | mmap (local_server::no_mmap decides).
    pub load: String,
    /// Whether the brain actually runs here (provider.kind == "local"); a cloud brain leaves the card to speech.
    pub local_chat: bool,
    /// Whether the speech engine really runs here (voice.engine == "chatterbox"); a cloud voice takes nothing.
    pub local_speech: bool,
    /// Load the model's picture reader too, if it has one (local.chat.vision).
    pub vision: bool,
}

impl Config {
    pub fn from_settings(st: &Value) -> Config {
        let l = &st["local"];
        let c = &l["chat"];
        Config {
            model: c["model"].as_str().unwrap_or("").into(),
            device: c["device"].as_str().unwrap_or("gpu").into(),
            ctx: c["ctx"].as_u64().unwrap_or(16384) as u32,
            cache: c["cache"].as_str().unwrap_or("q4_0").into(),
            offload: c["offload"].as_u64().unwrap_or(0) as u32,
            speech: l["speech"]["device"].as_str().unwrap_or("auto").into(),
            margin: l["margin_mb"].as_f64().unwrap_or(DEFAULT_MARGIN_MIB),
            load: c["load"].as_str().unwrap_or("auto").into(),
            local_chat: st["provider"]["kind"].as_str() == Some("local"),
            local_speech: st["voice"]["engine"].as_str() == Some("chatterbox"),
            vision: c["vision"].as_bool().unwrap_or(false),
        }
    }
}

pub struct Cost {
    pub vram: f64,
    pub ram: f64,
    pub moe: bool,
    /// Per token: MiB read from the card and from memory.
    pub read_gpu: f64,
    pub read_ram: f64,
}

/// The picture reader goes on the card only on cards this large; on smaller ones it runs on the processor, so it
/// takes no room from the model there (Strata's rule for Qwen4, which llama.cpp's --no-mmproj-offload follows too).
pub const VISION_GPU_MIN_MIB: f64 = 23.0 * 1024.0;
/// What the picture reader costs where it runs: the 861 MiB projector and the working space for one picture.
pub const VISION_MIB: f64 = 1200.0;
pub fn vision_on_gpu(vram_total: f64) -> bool {
    vram_total >= VISION_GPU_MIN_MIB
}

/// What one chat model costs in a given setup. Units beyond the model's count are clamped.
pub fn chat_cost(m: &Model, device: &str, ctx: u32, cache: &str, offload: u32) -> Cost {
    let factor = CACHES.iter().find(|(c, _)| *c == cache).map(|(_, f)| *f).unwrap_or(1.0);
    let k = ctx as f64 / 1024.0;
    let context = m.ctx_fixed_mib + ctx as f64 * m.kv_kib_f16 * factor / 1024.0;
    let host_compute = m.host_compute_mib + k;
    if device == "cpu" {
        let weights = m.gpu_mib + m.host_mib;
        let read = if m.moe { m.gpu_mib - m.units as f64 * m.unit_mib * (1.0 - m.active) } else { m.gpu_mib };
        return Cost { vram: 0.0, ram: weights + context + m.compute_mib + host_compute, moe: m.moe, read_gpu: 0.0, read_ram: read };
    }
    let n = if device == "split" { offload.min(m.units) } else { 0 } as f64;
    let moved = n * m.unit_mib;
    let compute = m.compute_mib + k.min(64.0);
    // the MTP head's experts follow the others into memory once they all are there (local_server::args)
    let mtp_moved = if m.moe && n as u32 >= m.units { m.mtp_experts_mib } else { 0.0 };
    let vram = m.gpu_mib - moved + context + compute + CUDA_MIB + m.mtp_mib - mtp_moved;
    let ram = m.host_mib + moved + host_compute + mtp_moved;
    let read_ram = moved * m.active;
    let read_gpu = if m.moe { (m.gpu_mib - m.units as f64 * m.unit_mib * (1.0 - m.active)) - read_ram } else { m.gpu_mib - moved };
    Cost { vram, ram, moe: m.moe, read_gpu, read_ram }
}

/// Estimated tokens a second (internal only: shown as words and comparisons, never as a number).
pub fn tokens_per_s(c: &Cost, hw: &Hw) -> f64 {
    let gpu = if c.read_gpu > 0.0 && hw.gpu_gbs > 0.0 { c.read_gpu * 1.048_576 / (hw.gpu_gbs * 1000.0 * GPU_EFF) } else { 0.0 };
    let eff = if c.moe { RAM_EFF } else { RAM_EFF_DENSE };
    let ram = if c.read_ram > 0.0 { c.read_ram * 1.048_576 / (hw.ram_gbs.max(10.0) * 1000.0 * eff) } else { 0.0 };
    let t = gpu + ram;
    if t > 0.0 { 1.0 / t } else { 0.0 }
}

pub fn speed_word(tps: f64) -> &'static str {
    match tps {
        x if x >= 40.0 => "Very fast",
        x if x >= 18.0 => "Fast",
        x if x >= 8.0 => "Usable",
        x if x > 0.0 => "Slow",
        _ => "",
    }
}

/// 0..1 for the speed bar, on a log scale so "slow" and "very fast" both show.
pub fn speed_bar(tps: f64) -> f64 {
    if tps <= 0.0 { 0.0 } else { ((tps.ln() - 2.0_f64.ln()) / (120.0_f64.ln() - 2.0_f64.ln())).clamp(0.03, 1.0) }
}

pub fn speech_rt(device: &str, hw: &Hw) -> f64 {
    match device {
        "gpu" => hw.gpu_gbs * SPEECH_RT_GPU_PER_GBS,
        "cpu" => hw.threads as f64 * SPEECH_RT_CPU_PER_THREAD,
        _ => 0.0,
    }
}

fn mib_gb(x: f64) -> f64 {
    (x / 1024.0 * 10.0).round() / 10.0
}

/// The whole picture for a setup: each part's share, the totals against the limits, speed, and which other choices
/// would still fit. `own_vram`/`own_ram` are what Lumilite's own engines hold right now (already inside the "used"
/// figures), so they are counted once, as the setup's parts, not twice.
pub fn plan(cfg: &Config, hw: &Hw, own_vram: f64, own_ram: f64) -> Value {
    let vram_limit = (hw.vram_total - cfg.margin).max(0.0);
    let ram_limit = (hw.ram_total - RAM_KEEP_MIB).max(0.0);
    let other_vram = (hw.vram_used - own_vram).max(0.0);
    let other_ram = (hw.ram_used - own_ram).max(0.0);
    let has_gpu = hw.vram_total > 0.0;

    let chat = model(&cfg.model);
    let device = if has_gpu { cfg.device.as_str() } else { "cpu" };
    // The named model only costs memory when the brain really runs it here; with the brain in the
    // cloud the card is free, so "auto" speech can have it.
    let mut cost = if cfg.local_chat { chat.map(|m| chat_cost(m, device, cfg.ctx, &cfg.cache, cfg.offload)) } else { None };
    if let (Some(c), Some(m)) = (cost.as_mut(), chat) {
        if cfg.vision && m.vision.is_some() {
            if device != "cpu" && vision_on_gpu(hw.vram_total) { c.vram += VISION_MIB } else { c.ram += VISION_MIB }
        }
    }
    let (cv, cr) = cost.as_ref().map(|c| (c.vram, c.ram)).unwrap_or((0.0, 0.0));

    // speech: "auto" takes the card when what's left there fits it, else the processor
    // A cloud voice (Fish Audio) runs nothing on this PC: it takes nothing whatever its device setting says.
    let want_speech = if cfg.local_speech { cfg.speech.as_str() } else { "off" };
    let speech = match want_speech {
        "auto" if has_gpu && other_vram + cv + SPEECH_GPU_VRAM_MIB <= vram_limit => "gpu",
        "auto" => "cpu",
        "gpu" if !has_gpu => "cpu",
        s => s,
    };
    let (sv, sr) = match speech {
        "gpu" => (SPEECH_GPU_VRAM_MIB, SPEECH_GPU_RAM_MIB),
        "cpu" => (0.0, SPEECH_CPU_RAM_MIB),
        _ => (0.0, 0.0),
    };
    let vram = other_vram + cv + sv;
    let ram = other_ram + cr + sr;
    let tps = cost.as_ref().map(|c| tokens_per_s(c, hw)).unwrap_or(0.0);
    let rt = speech_rt(speech, hw);

    // the choices around this one: does each model fit at all, and how far can the sliders go
    // (speech on "auto" moves to the processor when a model needs the card, so it then costs memory, not the card)
    let (sv_room, sr_room) = if want_speech == "auto" && has_gpu { (0.0, SPEECH_CPU_RAM_MIB) } else { (sv, sr) };
    let room_v = vram_limit - other_vram - sv_room;
    let room_r = ram_limit - other_ram - sr_room;
    let options: Vec<Value> = CATALOG
        .iter()
        .map(|m| {
            let mut modes = vec![];
            for d in ["gpu", "split", "cpu"] {
                if !has_gpu && d != "cpu" || (d == "split" && m.units == 0) {
                    continue;
                }
                // the least memory this mode can take: smallest context we allow, everything offloadable offloaded
                let c = chat_cost(m, d, 4096, "q4_0", m.units);
                let need_v = c.vram - room_v;
                let need_r = c.ram - room_r;
                let why = if need_v > 0.0 {
                    format!("needs {:.1} GB more graphics memory", need_v / 1024.0)
                } else if need_r > 0.0 {
                    format!("needs {:.1} GB more memory", need_r / 1024.0)
                } else {
                    String::new()
                };
                // and how fast it would be at the context chosen now, offloading only as much as it must
                let ctx = cfg.ctx.min(m.max_ctx);
                let off = if d == "split" {
                    (0..=m.units).find(|o| { let c = chat_cost(m, d, ctx, &cfg.cache, *o); c.vram <= room_v && c.ram <= room_r }).unwrap_or(m.units)
                } else {
                    0
                };
                let tps = tokens_per_s(&chat_cost(m, d, ctx, &cfg.cache, off), hw);
                modes.push(json!({"device": d, "fits": why.is_empty(), "why": why, "word": speed_word(tps), "bar": speed_bar(tps),
                                  "score": (tps * 10.0).round() / 10.0}));
            }
            json!({"id": m.id, "name": m.name, "blurb": m.blurb, "download_gb": mib_gb((m.bytes + m.extra.map(|e| e.1).unwrap_or(0)) as f64 / 1_048_576.0),
                   "moe": m.moe, "units": m.units, "max_ctx": m.max_ctx, "default_ctx": m.default_ctx, "modes": modes})
        })
        .collect();

    // slider limits for the chosen model: the largest context and the fewest offloaded units that still fit
    let limits = chat.map(|m| {
        let fits = |ctx: u32, off: u32| {
            let c = chat_cost(m, device, ctx, &cfg.cache, off);
            c.vram <= room_v && c.ram <= room_r
        };
        let mut max_ctx = 0;
        let mut c = 4096;
        while c <= m.max_ctx {
            if fits(c, cfg.offload) {
                max_ctx = c;
            }
            c *= 2;
        }
        let min_off = (0..=m.units).find(|o| fits(cfg.ctx, *o));
        json!({"max_ctx": max_ctx, "min_offload": min_off})
    });

    let over_v = has_gpu && vram > vram_limit;
    let over_r = ram > ram_limit;
    json!({
        "hw": {"gpu": hw.gpu, "vram_gb": mib_gb(hw.vram_total), "ram_gb": mib_gb(hw.ram_total), "threads": hw.threads,
               "gpu_gbs": hw.gpu_gbs, "ram_gbs": (hw.ram_gbs * 10.0).round() / 10.0},
        "vram": {"total": hw.vram_total.round(), "limit": vram_limit.round(), "used": vram.round(), "over": over_v,
                 "parts": [{"id": "other", "mib": other_vram.round()}, {"id": "chat", "mib": cv.round()}, {"id": "speech", "mib": sv.round()}]},
        "ram": {"total": hw.ram_total.round(), "limit": ram_limit.round(), "used": ram.round(), "over": over_r,
                "parts": [{"id": "other", "mib": other_ram.round()}, {"id": "chat", "mib": cr.round()}, {"id": "speech", "mib": sr.round()}]},
        "fits": !over_v && !over_r,
        "speech": {"device": speech, "rt": (rt * 100.0).round() / 100.0,
                   "word": match rt { x if x <= 0.0 => "", x if x >= 1.3 => "Keeps up with talking", x if x >= 0.9 => "Just keeps up", _ => "Falls behind: pauses between sentences" },
                   "bar": (rt / 2.5).clamp(0.0, 1.0)},
        "chat": chat.map(|m| json!({"id": m.id, "name": m.name, "device": device, "word": speed_word(tps), "bar": speed_bar(tps), "score": (tps * 10.0).round() / 10.0})),
        "options": options,
        "limits": limits,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn picture_reader_costs_where_it_runs() {
        let chat = |p: &Value, k: &str| p[k]["parts"][1]["mib"].as_f64().unwrap();
        let mut c = cfg("qwen4-35b-a3b", "split", 16384, "q4_0", 40, "cpu");
        let base = plan(&c, &pc(), 0.0, 0.0);
        c.vision = true;
        // an 8 GB card: the reader runs on the processor, so memory pays and the card doesn't
        let with = plan(&c, &pc(), 0.0, 0.0);
        assert_eq!(chat(&with, "ram") - chat(&base, "ram"), VISION_MIB);
        assert_eq!(chat(&with, "vram"), chat(&base, "vram"));
        // a 24 GB card: on the card
        let big = Hw { vram_total: 24576.0, ..pc() };
        let (b0, b1) = (plan(&Config { vision: false, ..c.clone() }, &big, 0.0, 0.0), plan(&c, &big, 0.0, 0.0));
        assert_eq!(chat(&b1, "vram") - chat(&b0, "vram"), VISION_MIB);
        // a model without a picture reader costs the same either way
        let mut b = cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "cpu");
        let before = plan(&b, &pc(), 0.0, 0.0);
        b.vision = true;
        assert_eq!(chat(&plan(&b, &pc(), 0.0, 0.0), "ram"), chat(&before, "ram"));
        assert!(model("qwen4-35b-a3b").unwrap().vision.is_some() && model("bonsai25-27b").unwrap().vision.is_none());
    }

    fn pc() -> Hw {
        // the PC the numbers were measured on: RTX 3060 Ti, desktop + window holding ~1.2 GB, 32 GB DDR4-3000 x4
        Hw { gpu: "NVIDIA GeForce RTX 3060 Ti".into(), vram_total: 8192.0, vram_used: 1200.0, ram_total: 32768.0, ram_used: 9000.0,
             threads: 32, gpu_gbs: 448.0, ram_gbs: ram_gbs(3000, 4) }
    }
    fn cfg(model: &str, device: &str, ctx: u32, cache: &str, offload: u32, speech: &str) -> Config {
        Config { model: model.into(), device: device.into(), ctx, cache: cache.into(), offload, speech: speech.into(), margin: DEFAULT_MARGIN_MIB, load: "auto".into(), local_chat: true, local_speech: true, vision: false }
    }
    fn near(got: f64, want: f64) {
        assert!((got - want).abs() <= want * 0.10, "estimate {got:.0} is more than 10% from measured {want:.0}");
    }

    // llama-fit-params dry runs (model + context + compute, MiB) on the 3060 Ti, 2026-11-27, plus the CUDA share
    #[test]
    fn bonsai_matches_dry_runs() {
        let m = model("bonsai25-27b").unwrap();
        for (ctx, cache, want) in [(4096, "q4_0", 6191.0), (16384, "q4_0", 6419.0), (32768, "q8_0", 7235.0), (65536, "q4_0", 7331.0), (16384, "f16", 7154.0)] {
            near(chat_cost(m, "gpu", ctx, cache, 0).vram - CUDA_MIB, want);
        }
    }

    #[test]
    fn qwen_matches_dry_runs() {
        let m = model("qwen36-35b-a3b").unwrap();
        for (ctx, cache, off, want_v, want_r) in [(16384, "q8_0", 20, 10001.0, 7667.0), (16384, "q8_0", 36, 4231.0, 13437.0),
                                                   (65536, "q4_0", 40, 2881.0, 15057.0), (65536, "q8_0", 30, 6951.0, 11275.0)] {
            let c = chat_cost(m, "split", ctx, cache, off);
            near(c.vram - CUDA_MIB, want_v);
            near(c.ram, want_r);
        }
    }

    #[test]
    fn small_models_match_dry_runs() {
        for (id, ctx, cache, want) in [("qwen35-9b", 16384, "q8_0", 5716.0), ("qwen35-9b", 65536, "q4_0", 6068.0),
                                       ("qwen35-4b", 4096, "q4_0", 3199.0), ("qwen35-4b", 65536, "q8_0", 4311.0)] {
            near(chat_cost(model(id).unwrap(), "gpu", ctx, cache, 0).vram, want);
        }
    }

    #[test]
    fn speed_order_matches_measurements() {
        let hw = pc();
        let bonsai = tokens_per_s(&chat_cost(model("bonsai25-27b").unwrap(), "gpu", 16384, "q4_0", 0), &hw);
        let qwen = tokens_per_s(&chat_cost(model("qwen36-35b-a3b").unwrap(), "split", 65536, "q8_0", 40), &hw);
        // measured: ~49 and ~24 tokens/s
        assert!((bonsai - 49.0).abs() < 12.0, "bonsai {bonsai}");
        assert!((qwen - 24.0).abs() < 8.0, "qwen {qwen}");
        let small = tokens_per_s(&chat_cost(model("qwen35-4b").unwrap(), "split", 8192, "q4_0", 26), &hw);
        assert!((small - 9.5).abs() < 3.0, "qwen3.5 4b split {small}"); // measured 8.8-10 through the app
        assert_eq!(speed_word(bonsai), "Very fast");
    }

    #[test]
    fn bonsai_and_gpu_speech_dont_share_8gb() {
        let p = plan(&cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "gpu"), &pc(), 0.0, 0.0);
        assert_eq!(p["fits"], false);
        assert_eq!(p["vram"]["over"], true);
        let p = plan(&cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "cpu"), &pc(), 0.0, 0.0);
        assert_eq!(p["fits"], true);
        // auto puts speech on the processor when the card is full
        let p = plan(&cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "auto"), &pc(), 0.0, 0.0);
        assert_eq!(p["speech"]["device"], "cpu");
        let p = plan(&cfg("", "gpu", 16384, "q4_0", 0, "auto"), &pc(), 0.0, 0.0);
        assert_eq!(p["speech"]["device"], "gpu");
    }

    #[test]
    fn options_say_why_not() {
        let mut hw = pc();
        hw.vram_used = 4000.0; // a game holding half the card
        let p = plan(&cfg("", "gpu", 16384, "q4_0", 0, "off"), &hw, 0.0, 0.0);
        let bonsai = p["options"].as_array().unwrap().iter().find(|o| o["id"] == "bonsai25-27b").unwrap();
        let gpu = bonsai["modes"].as_array().unwrap().iter().find(|m| m["device"] == "gpu").unwrap();
        assert_eq!(gpu["fits"], false);
        assert!(gpu["why"].as_str().unwrap().contains("graphics memory"));
        // the MoE model still fits with its experts in memory
        let qwen = p["options"].as_array().unwrap().iter().find(|o| o["id"] == "qwen36-35b-a3b").unwrap();
        assert!(qwen["modes"].as_array().unwrap().iter().any(|m| m["device"] == "split" && m["fits"] == true));
    }

    #[test]
    fn cloud_brain_leaves_the_card_to_speech() {
        let mut c = cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "auto");
        c.local_chat = false;
        let p = plan(&c, &pc(), 0.0, 0.0);
        assert_eq!(p["speech"]["device"], "gpu");
        assert_eq!(p["fits"], true);
        assert_eq!(p["vram"]["parts"][1]["mib"].as_f64().unwrap(), 0.0);
    }

    #[test]
    fn auto_speech_makes_room_for_a_model() {
        // nothing chosen: auto speech sits on the card, yet Bonsai on the card is still offered (speech would move)
        let p = plan(&cfg("", "gpu", 16384, "q4_0", 0, "auto"), &pc(), 0.0, 0.0);
        let bonsai = p["options"].as_array().unwrap().iter().find(|o| o["id"] == "bonsai25-27b").unwrap();
        assert!(bonsai["modes"].as_array().unwrap().iter().any(|m| m["device"] == "gpu" && m["fits"] == true));
        // but a speech engine pinned to the card blocks it
        let p = plan(&cfg("", "gpu", 16384, "q4_0", 0, "gpu"), &pc(), 0.0, 0.0);
        let bonsai = p["options"].as_array().unwrap().iter().find(|o| o["id"] == "bonsai25-27b").unwrap();
        assert!(bonsai["modes"].as_array().unwrap().iter().any(|m| m["device"] == "gpu" && m["fits"] == false));
    }

    #[test]
    fn own_engines_are_not_counted_twice() {
        let mut hw = pc();
        hw.vram_used = 1200.0 + 6700.0; // Bonsai already running
        let p = plan(&cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "cpu"), &hw, 6700.0, 0.0);
        assert_eq!(p["fits"], true);
    }

    #[test]
    fn slider_limits() {
        let p = plan(&cfg("qwen36-35b-a3b", "split", 65536, "q8_0", 0, "cpu"), &pc(), 0.0, 0.0);
        let min = p["limits"]["min_offload"].as_u64().unwrap();
        assert!((20..=40).contains(&min), "min offload {min}");
        let p = plan(&cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "cpu"), &pc(), 0.0, 0.0);
        assert!(p["limits"]["max_ctx"].as_u64().unwrap() >= 16384);
    }

    #[test]
    fn cards_and_memory() {
        assert_eq!(card_gbs("NVIDIA GeForce RTX 3060 Ti", 8192.0), 448.0);
        assert_eq!(card_gbs("NVIDIA GeForce RTX 3060", 12288.0), 360.0);
        assert!(card_gbs("NVIDIA Quadro Something", 8192.0) > 0.0);
        assert_eq!(ram_gbs(3000, 4), 48.0);
        assert_eq!(ram_gbs(3200, 1), 25.6);
    }

    #[test]
    fn qwen4_fits_on_this_pc() {
        // 16 GiB weights + 10.7 GiB engram table that stays on disk, memory-mapped
        let p = plan(&cfg("qwen4-35b-a3b", "split", 8192, "q4_0", 0, "cpu"), &pc(), 0.0, 0.0);
        let q = p["options"].as_array().unwrap().iter().find(|o| o["id"] == "qwen4-35b-a3b").unwrap();
        let fits = q["modes"].as_array().unwrap().iter().any(|m| m["fits"] == true);
        assert!(fits, "qwen4 should fit on the 3060 Ti / 32 GB machine");
        // the MTP head as measured: +930 MiB on the card, +538 once every expert (its own too) is in memory
        let q4 = model("qwen4-35b-a3b").unwrap();
        let (some, all) = (chat_cost(q4, "split", 65536, "q4_0", 30), chat_cost(q4, "split", 65536, "q4_0", 40));
        assert!((some.vram - (chat_cost(q4, "split", 65536, "q4_0", 31).vram + q4.unit_mib) ).abs() < 1.0);
        assert!((all.vram + 40.0 * q4.unit_mib + 392.0 - some.vram - 30.0 * q4.unit_mib).abs() < 1.0, "{} {}", all.vram, some.vram);
        let p = plan(&cfg("qwen4-35b-a3b", "split", 65536, "q4_0", 40, "cpu"), &pc(), 0.0, 0.0);
        assert_eq!(p["fits"], true, "the setup benchmarked with MTP (64K, q4_0, all experts in memory) must still fit");
    }

    #[test]
    fn cloud_voice_takes_nothing() {
        // Fish Audio runs in the cloud: no reservation, whatever the saved speech device says
        let mut c = cfg("bonsai25-27b", "gpu", 16384, "q4_0", 0, "cpu");
        c.local_speech = false;
        let p = plan(&c, &pc(), 0.0, 0.0);
        assert_eq!(p["ram"]["parts"][2]["mib"].as_f64().unwrap(), 0.0);
        assert_eq!(p["speech"]["device"], "off");
        // and the freed room makes a setup fit that wouldn't otherwise: the model needs ~11.1 GB of memory,
        // a busy PC leaves ~14.7 GB of room without the reservation but ~10.7 with it
        let mut hw = pc();
        hw.ram_used = 15_000.0;
        let with = plan(&cfg("qwen36-35b-a3b", "split", 16384, "q8_0", 30, "cpu"), &hw, 0.0, 0.0);
        let mut c2 = cfg("qwen36-35b-a3b", "split", 16384, "q8_0", 30, "cpu");
        c2.local_speech = false;
        let without = plan(&c2, &hw, 0.0, 0.0);
        assert_eq!(with["fits"], false);
        assert_eq!(without["fits"], true);
    }

    #[test]
    fn no_graphics_card_means_processor() {
        let hw = Hw { vram_total: 0.0, ram_total: 16384.0, ram_used: 6000.0, threads: 8, ram_gbs: 25.6, ..Default::default() };
        let p = plan(&cfg("bonsai25-27b", "gpu", 8192, "q4_0", 0, "auto"), &hw, 0.0, 0.0);
        assert_eq!(p["chat"]["device"], "cpu");
        assert_eq!(p["speech"]["device"], "cpu");
    }
}
