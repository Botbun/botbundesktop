use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::{AppHandle, Emitter};

pub const EMBED_MODEL: &str = "nomic-embed-text";
pub const DEFAULT_CHAT_MODEL: &str = "qwen3:4b";
/// Keep the model loaded between messages so replies start instantly.
pub const KEEP_ALIVE: &str = "30m";

/// How much the model is allowed to read at once.
///
/// Ollama defaults to 4096 — and when a prompt exceeds it, it SILENTLY DROPS
/// the overflow. Measured: an 17k-token prompt reached the model as 43 tokens,
/// with the user's document gone and no error. The model then answers
/// confidently from nothing.
///
/// qwen2.5 is trained for 32k, so 4096 was leaving 8x on the table. Context
/// costs RAM though (roughly 0.5 GB per 8k for a 3B model), so this is chosen
/// against the machine rather than maxed blindly.
pub fn context_size(ram_gb: u64, vram_gb: u64) -> u32 {
    let by_ram = match ram_gb {
        0..=7 => 4_096,
        8..=15 => 8_192,
        16..=31 => 16_384,
        _ => 32_768,
    };
    if vram_gb == 0 {
        // No card, or a brain on another machine whose card we cannot see.
        // System RAM is the only figure available and the old behaviour is
        // right: a thin client must not shrink a big brain's window.
        return by_ram;
    }
    // The context lives in video memory beside the weights, so a window sized
    // from system RAM pushes the model off the card. Measured on a 4 GB
    // GTX 1650 with 23 GB of RAM: a 16K window left 0.56 GB of a 3.21 GB model
    // running on the processor, which costs far more than the context was
    // worth. Whichever is smaller wins.
    let by_vram = match vram_gb {
        0..=4 => 4_096,
        5..=8 => 8_192,
        9..=16 => 16_384,
        _ => 32_768,
    };
    by_ram.min(by_vram)
}

/// Where Ollama keeps the downloaded weights.
///
/// `OLLAMA_MODELS` if it is set, otherwise Ollama's own default under the home
/// directory. Read fresh rather than cached: the whole point of the setting is
/// that it changes.
pub fn model_store() -> std::path::PathBuf {
    if let Ok(dir) = std::env::var("OLLAMA_MODELS") {
        let dir = dir.trim();
        if !dir.is_empty() {
            return std::path::PathBuf::from(dir);
        }
    }
    let home = std::env::var("USERPROFILE")
        .or_else(|_| std::env::var("HOME"))
        .unwrap_or_default();
    std::path::PathBuf::from(home).join(".ollama").join("models")
}

/// How much a directory holds, in bytes. Zero when it does not exist.
pub fn dir_size(dir: &std::path::Path) -> u64 {
    let Ok(entries) = std::fs::read_dir(dir) else { return 0 };
    entries
        .flatten()
        .map(|e| match e.file_type() {
            Ok(ft) if ft.is_dir() => dir_size(&e.path()),
            Ok(_) => e.metadata().map(|m| m.len()).unwrap_or(0),
            Err(_) => 0,
        })
        .sum()
}

/// The most a reply may run to before it is cut off.
///
/// The rail asks for three sentences. Anything past this is the model
/// deliberating at the user, and every token of it is time spent generating
/// something that will be read as padding.
pub const MAX_REPLY_TOKENS: u32 = 300;

/// Whether this model reasons out loud before answering.
///
/// Qwen3 is a hybrid: left alone it emits a `<think>` block — often hundreds
/// of tokens of deliberation — before the first word of the actual answer. For
/// a maths problem that is the point. For "what am I holding", it is a minute
/// of silence in front of someone who asked a one-line question.
pub fn thinks_aloud(model: &str) -> bool {
    let m = model.to_ascii_lowercase();
    m.starts_with("qwen3") || m.starts_with("deepseek-r1")
}

/// Remove any reasoning block the model emitted anyway.
///
/// Belt and braces to `think: false`: a model that ignores the flag, or an
/// Ollama too old to honour it, would otherwise put its private deliberation
/// in front of the user as though it were the answer.
pub fn strip_thinking(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;

    // A closing tag with no opening one.
    //
    // Seen from gpt-4o-mini through the cloud path: the reply began mid-
    // deliberation and the first tag in it was `</think>`, so the paired scan
    // below found nothing to do and the whole of the model's working reached
    // the screen as the answer. Whatever came before that tag is deliberation
    // by definition — the tag is the model saying so.
    if let Some(close) = rest.find("</think>") {
        let opened = rest.find("<think>").map(|o| o < close).unwrap_or(false);
        if !opened {
            rest = &rest[close + "</think>".len()..];
        }
    }
    while let Some(a) = rest.find("<think>") {
        out.push_str(&rest[..a]);
        match rest[a..].find("</think>") {
            Some(b) => rest = &rest[a + b + "</think>".len()..],
            // Unclosed: everything after it is deliberation, and there is no
            // answer in this response to salvage.
            None => return out.trim().to_string(),
        }
    }
    out.push_str(rest);
    out.trim().to_string()
}

#[derive(Serialize, Clone)]
pub struct CatalogModel {
    pub name: &'static str,
    pub tier: &'static str,
    pub blurb: &'static str,
    pub download_gb: f32,
    /// Total system RAM (GB) we consider comfortable for this model.
    pub needs_ram_gb: u64,
    /// Video RAM (GB) needed to hold the whole model on the GPU.
    ///
    /// The number that decides whether an answer takes two seconds or two
    /// minutes, and the one this catalogue used to ignore entirely. Weights
    /// plus roughly a gigabyte for the context. A model that does not fit here
    /// still runs — Ollama splits the layers and the CPU takes the rest — but
    /// "runs" and "is worth waiting for" are different claims.
    pub vram_gb: u64,
    pub coding: bool,
}

/// Models BotBun can install, smallest to largest, at 4-bit.
///
/// Picked for the job this app actually gives a model: read a short block of
/// facts — the holdings, the limits, one token's numbers — and answer in three
/// sentences. That is instruction-following and keeping several figures
/// straight at once. It is not creative writing and it is not code, so the
/// coding models that used to be in here are gone; they were never what a
/// trader needed and they crowded out the sizes that fit.
///
/// A model that answers in two seconds is worth more here than a cleverer one
/// that takes forty. A question about a position is asked while the position
/// is moving.
///
/// `needs_ram_gb` is *total system* RAM — not free RAM, and not VRAM. Most
/// machines this ships to have no usable GPU, so the weights sit in the same
/// memory as Windows (~4 GB) and this app's own webview (~1.5 GB). The numbers
/// below are roughly `weights x 1.5 + 6 GB`, which is what it takes to answer
/// without the machine paging.
pub const CATALOG: &[CatalogModel] = &[
    CatalogModel {
        name: "qwen3:1.7b",
        tier: "Tiny",
        blurb: "Runs on almost anything. It will read the numbers back; do not ask it to reason about them.",
        download_gb: 1.4,
        needs_ram_gb: 8,
        vram_gb: 3,
        coding: false,
    },
    CatalogModel {
        name: "qwen2.5:3b",
        tier: "Fast",
        blurb: "Straight to the answer, in about a second. Does not reason out loud, which is why it is quick.",
        download_gb: 1.9,
        needs_ram_gb: 8,
        vram_gb: 3,
        coding: false,
    },
    CatalogModel {
        name: "qwen3:4b",
        tier: "Careful",
        // The old blurb said "answers in a couple of seconds", which is not
        // true of a reasoning model on a 4 GB card: measured at 195 seconds
        // for a three-sentence answer, against 1.3 for qwen2.5:3b.
        blurb: "Thinks before it answers, and takes minutes to do it on a small card. Better reasoning, far slower.",
        download_gb: 2.5,
        needs_ram_gb: 8,
        vram_gb: 4,
        coding: false,
    },
    CatalogModel {
        name: "gemma3:4b",
        tier: "Fast",
        blurb: "Google's small one, at much the same speed. Wordier, and better at plain explanation.",
        download_gb: 3.3,
        needs_ram_gb: 8,
        vram_gb: 5,
        coding: false,
    },
    CatalogModel {
        name: "qwen3:8b",
        tier: "Balanced",
        blurb: "Holds several figures at once without losing one. The pick for a 16 GB machine.",
        download_gb: 5.2,
        needs_ram_gb: 16,
        vram_gb: 7,
        coding: false,
    },
    CatalogModel {
        name: "gemma4:12b",
        tier: "Smart",
        blurb: "Clearly stronger reasoning, and a far longer memory of the conversation. Wants 24 GB.",
        download_gb: 7.6,
        needs_ram_gb: 24,
        vram_gb: 10,
        coding: false,
    },
    CatalogModel {
        name: "qwen3:14b",
        tier: "Max",
        blurb: "The best answers on this list, and slow without a GPU. Wants a roomy machine.",
        download_gb: 9.3,
        needs_ram_gb: 32,
        vram_gb: 12,
        coding: false,
    },
];

/// The largest model this machine can answer with *quickly*.
///
/// This used to ask only whether a model fitted in system RAM, which is a
/// question about whether it runs at all, not about whether anyone will wait
/// for it. On a machine with 23 GB of RAM and a 4 GB card it duly recommended
/// an 8B — five gigabytes that cannot fit on the GPU, so Ollama splits the
/// layers, the CPU takes the rest, and a three-sentence answer never arrives.
///
/// So: if the whole model fits in video memory, it is fast and the largest
/// such model wins. If nothing does, the machine is answering on its CPU and
/// the cap is a small model regardless of how much RAM is going spare — a
/// question asked while a position moves is worth answering in seconds or not
/// at all.
pub fn recommended_for(ram_gb: u64, vram_gb: u64) -> &'static str {
    let usable = || CATALOG.iter().filter(|m| !m.coding);
    let smallest = usable().next().map(|m| m.name).unwrap_or(DEFAULT_CHAT_MODEL);

    // Fits on the card, and does not think out loud.
    //
    // "Largest that fits" is the right rule for capability and the wrong one
    // for this machine. A reasoning model generates several hundred tokens of
    // deliberation before its first word, and on a small card that is minutes:
    // qwen3:4b took 195 seconds to answer a question qwen2.5:3b answered in
    // 1.3. Below 8 GB of video memory the reasoning is not worth the wait, so
    // a model that answers directly wins even though it is smaller.
    if vram_gb > 0 && vram_gb < 8 {
        if let Some(m) = usable()
            .filter(|m| m.vram_gb <= vram_gb && !thinks_aloud(m.name))
            .next_back()
        {
            return m.name;
        }
    }

    if let Some(m) = usable().filter(|m| m.vram_gb <= vram_gb).next_back() {
        return m.name;
    }
    usable()
        .filter(|m| m.needs_ram_gb <= ram_gb && m.download_gb <= CPU_ONLY_MAX_GB)
        .next_back()
        .map(|m| m.name)
        .unwrap_or(smallest)
}

/// The largest download worth running without a GPU.
///
/// Above roughly this, CPU inference on an ordinary desktop drops to a few
/// tokens a second, and the rail's own three-sentence answer takes minutes.
pub const CPU_ONLY_MAX_GB: f32 = 3.5;

/// Whether this model runs on the GPU rather than the processor.
///
/// The difference between an answer in two seconds and one in two minutes, so
/// it is shown rather than left for the user to discover by waiting.
pub fn runs_on_gpu(vram_needed: u64, vram_gb: u64) -> bool {
    vram_gb > 0 && vram_needed <= vram_gb
}

/// How a model sits on a machine: "good", "tight" or "too_big".
///
/// "Tight" used to mean anything up to twice the RAM the model wants, which
/// on a 16 GB machine described a 14B as merely slow. It is not slow, it
/// pages — and a trading question answered four minutes later is not an
/// answer. Half again is the honest limit.
pub fn fit_for(needs_ram_gb: u64, ram_gb: u64) -> &'static str {
    if needs_ram_gb <= ram_gb {
        "good"
    } else if needs_ram_gb <= ram_gb + ram_gb / 2 {
        "tight"
    } else {
        "too_big"
    }
}

#[derive(Serialize, Clone)]
pub struct Hardware {
    pub ram_gb: u64,
    pub free_disk_gb: u64,
    pub cpu_cores: usize,
    pub cpu_name: String,
    /// Video RAM (GB), 0 when there is no GPU we can use.
    pub vram_gb: u64,
    pub gpu_name: String,
}

/// What the GPU has, asked of the driver.
///
/// `nvidia-smi` ships with every NVIDIA driver and lands in System32, so this
/// is a cheap question with a reliable answer where it matters. Anything else —
/// AMD, Intel, no card — reports nothing and the machine is treated as
/// CPU-only, which is the safe direction to be wrong in: it recommends a
/// smaller model than strictly necessary rather than one that crawls.
fn gpu() -> (u64, String) {
    let out = std::process::Command::new("nvidia-smi")
        .args(["--query-gpu=name,memory.total", "--format=csv,noheader,nounits"])
        .output();
    let Ok(out) = out else { return (0, String::new()) };
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(line) = text.lines().next() else { return (0, String::new()) };
    let Some((name, mib)) = line.rsplit_once(',') else { return (0, String::new()) };
    let mib: u64 = mib.trim().parse().unwrap_or(0);
    (mib / 1024, name.trim().to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The setting is the environment variable Ollama itself reads, so this
    /// must agree with it exactly — including that an empty value means "not
    /// set" rather than "the root of the drive".
    #[test]
    fn an_empty_store_setting_falls_back_to_the_default() {
        // Not asserted against a literal path: the default is the user's home,
        // which differs per machine. What matters is that it is never empty and
        // never the bare relative path an empty variable would produce.
        let p = model_store();
        assert!(p.is_absolute() || p.components().count() > 1, "{p:?}");
        assert!(p.ends_with("models") || std::env::var("OLLAMA_MODELS").is_ok(), "{p:?}");
    }

    /// A directory that is not there holds nothing, rather than failing.
    #[test]
    fn measuring_a_missing_directory_is_zero_not_an_error() {
        assert_eq!(dir_size(std::path::Path::new("Z:/nothing/here/at/all")), 0);
    }

    #[test]
    fn only_the_models_that_reason_are_told_not_to() {
        assert!(thinks_aloud("qwen3:8b"));
        assert!(thinks_aloud("qwen3:1.7b"));
        assert!(thinks_aloud("deepseek-r1:7b"));
        // Sending `think` to these is an error, not a no-op.
        assert!(!thinks_aloud("gemma3:4b"));
        assert!(!thinks_aloud("gemma4:12b"));
        assert!(!thinks_aloud("qwen2.5:3b"));
        assert!(!thinks_aloud("llama3.2:3b"));
    }

    /// Every model in the catalogue that reasons must be one we handle, or its
    /// deliberation reaches the user as though it were the answer.
    #[test]
    fn the_catalogue_agrees_about_which_models_reason() {
        for m in CATALOG {
            if m.name.starts_with("qwen3") {
                assert!(thinks_aloud(m.name), "{}", m.name);
            }
        }
    }

    #[test]
    fn a_reasoning_block_is_removed_and_the_answer_kept() {
        assert_eq!(strip_thinking("<think>hmm, let me see</think>You hold 3 tokens."), "You hold 3 tokens.");
        assert_eq!(strip_thinking("  plain answer  "), "plain answer");
        assert_eq!(strip_thinking("a<think>x</think>b<think>y</think>c"), "abc");
    }

    /// A block that never closes is deliberation all the way down. Showing the
    /// half of it that arrived would be showing the user the model's notes.
    #[test]
    fn an_unfinished_reasoning_block_yields_nothing_rather_than_notes() {
        assert_eq!(strip_thinking("<think>still working on it"), "");
        assert_eq!(strip_thinking("Answer first.<think>then musing"), "Answer first.");
    }

    /// The shape a cloud model produced: deliberation, a closing tag, and the
    /// answer after it — with the opening tag never sent. The paired scan saw
    /// no `<think>` and passed the lot through as the reply.
    #[test]
    fn a_closing_tag_without_an_opening_one_still_ends_the_thinking() {
        assert_eq!(
            strip_thinking("I should check the wallet first. </think> You hold no ROBIN."),
            "You hold no ROBIN."
        );
        // A pair that is the right way round is untouched by the new branch.
        assert_eq!(strip_thinking("<think>musing</think>Answer."), "Answer.");
        // And a stray opener still swallows everything after it.
        assert_eq!(strip_thinking("<think>still working"), "");
    }

    /// The flag is shared, or a cancel raised on one clone never reaches the
    /// download running on another — which is every cancel, since the pull and
    /// the cancel arrive on different commands.
    #[test]
    fn a_cancel_reaches_the_clone_doing_the_downloading() {
        let a = Ollama::at("http://127.0.0.1:11434", 16);
        let b = a.clone();
        assert!(!b.pull_cancelled());
        a.cancel_pull();
        assert!(b.pull_cancelled(), "the flag must be the same flag");
    }

    // --- the model catalogue ------------------------------------------------

    /// `recommended_for` takes the last entry that fits, so a catalogue out of
    /// order recommends the wrong model and says nothing about it.
    #[test]
    fn the_catalogue_is_sorted_by_what_it_asks_of_the_machine() {
        let mut prev = 0;
        for m in CATALOG {
            assert!(
                m.needs_ram_gb >= prev,
                "{} needs {} GB, after an entry needing {}",
                m.name,
                m.needs_ram_gb,
                prev
            );
            prev = m.needs_ram_gb;
        }
    }

    /// A bare name pulls whatever `latest` points at that week, which is how a
    /// machine ends up running a model nobody chose.
    #[test]
    fn every_model_names_its_size() {
        for m in CATALOG {
            let (family, size) = m.name.split_once(':').unwrap_or_else(|| {
                panic!("{} has no size tag — `ollama pull` would take `latest`", m.name)
            });
            assert!(!family.is_empty() && !size.is_empty(), "{}", m.name);
        }
    }

    /// The fallback has to be a real entry, or the first run installs a name
    /// the catalogue cannot describe.
    #[test]
    fn the_default_is_in_the_catalogue() {
        assert!(CATALOG.iter().any(|m| m.name == DEFAULT_CHAT_MODEL), "{DEFAULT_CHAT_MODEL}");
    }

    /// The machine that produced this rewrite: 23 GB of RAM and a 4 GB card.
    ///
    /// Sizing on RAM alone recommended an 8B — five gigabytes that cannot fit
    /// on a 4 GB GPU, so Ollama splits the layers, an i5 takes the rest, and
    /// "Say OK" had not come back three minutes later.
    ///
    /// "Largest that fits on the card" was the fix for that, and it was still
    /// half the answer. It chose qwen3:4b, which fits and which reasons out
    /// loud: measured on this machine, 195 seconds for a three-sentence answer
    /// about a position, against 1.3 for qwen2.5:3b — a smaller model that
    /// answers directly. Fitting on the card stops the swapping; not thinking
    /// out loud is what makes it quick.
    #[test]
    fn a_small_card_gets_a_model_that_answers_rather_than_deliberates() {
        let pick = recommended_for(23, 4);
        assert_eq!(pick, "qwen2.5:3b");
        assert!(!thinks_aloud(pick), "a small card cannot afford the deliberation");
    }

    /// The reply ceiling is the whole reply for a model that answers directly,
    /// and only the tail of one for a model that thinks first. Applying it to
    /// the second kind spends the budget on reasoning and returns nothing —
    /// which is what three minutes of waiting and a blank answer was.
    #[test]
    fn a_reply_ceiling_is_only_for_models_that_do_not_think_first() {
        assert!(thinks_aloud("qwen3:4b"));
        assert!(!thinks_aloud("qwen2.5:3b"));
        assert!(!thinks_aloud("gemma3:4b"));
    }

    #[test]
    fn a_bigger_card_gets_a_bigger_model() {
        assert_eq!(recommended_for(32, 8), "qwen3:8b");
        assert_eq!(recommended_for(64, 24), "qwen3:14b");
    }

    /// Whatever is recommended for a machine with a GPU must actually fit on
    /// that GPU — that is the entire promise of recommending it.
    #[test]
    fn nothing_recommended_spills_off_the_card() {
        for vram in [3u64, 4, 6, 8, 12, 16, 24] {
            let name = recommended_for(64, vram);
            let m = CATALOG.iter().find(|m| m.name == name).unwrap();
            assert!(runs_on_gpu(m.vram_gb, vram), "{name} needs {} GB on a {vram} GB card", m.vram_gb);
        }
    }

    /// Without a GPU the ceiling is not how much RAM is going spare. A 14B on
    /// a processor answers at a few tokens a second, which for a question
    /// asked while a position moves is the same as not answering.
    #[test]
    fn without_a_gpu_the_recommendation_stays_small_however_much_ram_there_is() {
        for ram in [16u64, 32, 64, 128] {
            let name = recommended_for(ram, 0);
            let m = CATALOG.iter().find(|m| m.name == name).unwrap();
            assert!(
                m.download_gb <= CPU_ONLY_MAX_GB,
                "{name} is {} GB, too much to run on a processor",
                m.download_gb
            );
        }
    }

    #[test]
    fn a_smaller_machine_gets_a_smaller_model() {
        assert_eq!(recommended_for(8, 0), "gemma3:4b");
    }

    /// A machine below the whole catalogue is offered the smallest entry, not
    /// a default that fits no better — and `fit_for` is what says it will
    /// struggle. Recommending something unrunnable while calling it a
    /// recommendation is the failure this pair of functions exists to avoid.
    #[test]
    fn a_machine_too_small_for_anything_is_offered_the_smallest() {
        let name = recommended_for(4, 0);
        assert_eq!(name, CATALOG[0].name);
        let m = CATALOG.iter().find(|m| m.name == name).unwrap();
        assert_ne!(fit_for(m.needs_ram_gb, 4), "good", "and it must not claim to fit");
    }

    /// On any machine that can run something, what is recommended is
    /// something it can run.
    #[test]
    fn nothing_recommended_is_too_big_for_the_machine() {
        for ram in [8u64, 12, 16, 24, 32, 64, 128] {
            let name = recommended_for(ram, 0);
            let Some(m) = CATALOG.iter().find(|m| m.name == name) else { continue };
            assert_eq!(fit_for(m.needs_ram_gb, ram), "good", "{name} on {ram} GB");
        }
    }

    /// The catalogue must stay sorted by VRAM too, because the GPU-first
    /// branch takes the last entry that fits exactly as the RAM branch does.
    #[test]
    fn the_catalogue_is_sorted_by_video_memory_as_well() {
        let mut prev = 0;
        for m in CATALOG {
            assert!(m.vram_gb >= prev, "{} wants {} GB of VRAM, after {prev}", m.name, m.vram_gb);
            prev = m.vram_gb;
        }
    }

    /// A card is only an advantage if there is one.
    #[test]
    fn no_card_means_no_model_claims_to_run_on_it() {
        for m in CATALOG {
            assert!(!runs_on_gpu(m.vram_gb, 0), "{}", m.name);
        }
    }

    /// A 14B on 16 GB pages rather than runs. Calling that "tight" invited it.
    #[test]
    fn a_model_wanting_double_the_ram_is_refused_not_merely_flagged() {
        assert_eq!(fit_for(16, 16), "good");
        assert_eq!(fit_for(24, 16), "tight");
        assert_eq!(fit_for(32, 16), "too_big");
        assert_eq!(fit_for(8, 16), "good");
    }

    /// BotBun may start a brain on this PC and never on anyone else's. If this
    /// misjudges, a thin client tries to spawn Ollama it hasn't got, and the
    /// error sends the user to the wrong computer.
    #[test]
    fn knows_whether_the_brain_is_ours_to_start() {
        assert!(Ollama::at(LOCAL_BASE, 16).is_local());
        assert!(Ollama::at("http://localhost:11434", 16).is_local());
        assert!(!Ollama::at("http://192.168.1.50:11434", 16).is_local());
        assert!(!Ollama::at("http://office-pc:11434", 16).is_local());
        assert!(Ollama::at("http://[::1]:11434", 16).is_local());
        assert!(!Ollama::at("http://127.0.0.1.evil.com:11434", 16).is_local());
        assert!(!Ollama::at("http://localhost.example.com:11434", 16).is_local());
        assert!(!Ollama::at("http://10.0.0.5:11434/localhost", 16).is_local());
    }

    #[test]
    fn context_scales_with_the_machine() {
        assert_eq!(context_size(4, 0), 4_096);
        assert_eq!(context_size(8, 0), 8_192);
        assert_eq!(context_size(16, 0), 16_384);
        assert_eq!(context_size(24, 0), 16_384);
        assert_eq!(context_size(64, 0), 32_768);
    }

    /// The measured case: 23 GB of RAM and a 4 GB card. Sizing the window from
    /// RAM alone asked for 16K and pushed half a gigabyte of the model onto
    /// the processor.
    #[test]
    fn a_small_card_shrinks_the_window_however_much_ram_there_is() {
        assert_eq!(context_size(23, 4), 4_096, "the card decides, not the motherboard");
        assert_eq!(context_size(64, 4), 4_096);
        assert_eq!(context_size(64, 8), 8_192);
        assert_eq!(context_size(64, 24), 32_768);
    }

    /// A big card on a small machine cannot use more context than the machine
    /// can feed it either. Whichever is smaller wins, both ways round.
    #[test]
    fn the_smaller_of_the_two_wins() {
        assert_eq!(context_size(8, 24), 8_192, "RAM still caps it");
        assert_eq!(context_size(64, 4), 4_096, "and so does VRAM");
    }

    /// No card, or a brain on another machine whose card is not ours to see:
    /// fall back to RAM, which is the old behaviour and still correct there.
    #[test]
    fn no_visible_card_keeps_the_ram_sizing() {
        assert_eq!(context_size(64, 0), 32_768);
        assert_eq!(context_size(16, 0), 16_384);
    }

}

pub fn hardware() -> Hardware {
    use sysinfo::{Disks, System};
    let (vram_gb, gpu_name) = gpu();
    let mut sys = System::new();
    sys.refresh_memory();
    sys.refresh_cpu_all();
    let ram_gb = sys.total_memory() / 1_073_741_824;
    let cpu_name = sys
        .cpus()
        .first()
        .map(|c| c.brand().trim().to_string())
        .unwrap_or_default();
    // The drive the models actually go on, not the roomiest one attached.
    //
    // This was `.max()` across every disk, which on a machine with a full
    // 240 GB system drive and a mostly empty 1 TB one reported 244 GB free and
    // approved downloads onto the drive with 22 GB. The longest matching mount
    // point wins, so a store under a mounted folder is measured against the
    // volume holding it rather than that volume's parent.
    let disks = Disks::new_with_refreshed_list();
    let store = model_store();
    let free_disk_gb = disks
        .list()
        .iter()
        .filter(|d| store.starts_with(d.mount_point()))
        .max_by_key(|d| d.mount_point().as_os_str().len())
        .map(|d| d.available_space())
        .or_else(|| disks.list().iter().map(|d| d.available_space()).max())
        .unwrap_or(0)
        / 1_073_741_824;
    Hardware {
        ram_gb,
        free_disk_gb,
        cpu_cores: sys.cpus().len(),
        cpu_name,
        vram_gb,
        gpu_name,
    }
}

#[derive(Clone)]
pub struct Ollama {
    pub base: String,
    client: reqwest::Client,
    /// Tokens the model may read at once. Sized to this machine's RAM at
    /// startup rather than left at Ollama's silent-truncating default.
    pub num_ctx: u32,
    /// Set to stop the download in progress.
    ///
    /// Shared across clones on purpose — the pull runs inside one command and
    /// the cancel arrives on another, so the flag has to be the same flag. A
    /// several-gigabyte download with no way out is a trap, particularly on a
    /// machine with twenty gigabytes free.
    cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

/// What `pull` returns when the user stopped it, as opposed to when it broke.
///
/// A sentinel rather than a bare string comparison at the call site: cancelling
/// is not a failure and must not be reported as one.
pub const PULL_CANCELLED: &str = "cancelled";

#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct ChatMessage {
    pub role: String,
    pub content: String,
}

#[derive(Serialize, Clone)]
pub struct PullProgress {
    pub model: String,
    pub status: String,
    pub total: u64,
    pub completed: u64,
}

pub const LOCAL_BASE: &str = "http://127.0.0.1:11434";

impl Ollama {
    pub fn new() -> Self {
        let hw = hardware();
        let mut o = Self::at(LOCAL_BASE, hw.ram_gb);
        // The local brain is this machine, so its card is knowable and is what
        // actually limits the window.
        o.num_ctx = context_size(hw.ram_gb, hw.vram_gb);
        o
    }

    /// Point at a brain, local or on the network.
    ///
    /// `ram_gb` must be the RAM of the machine **doing the thinking**, not the
    /// one asking. Size the window to a thin client's 8GB and a 64GB brain
    /// gets throttled to a quarter of the context it could hold — and the
    /// symptom is not an error, it is the model quietly forgetting things.
    pub fn at(base: &str, ram_gb: u64) -> Self {
        Self {
            base: base.trim_end_matches('/').to_string(),
            client: reqwest::Client::new(),
            num_ctx: context_size(ram_gb, 0),
            cancel: std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false)),
        }
    }

    /// True when the brain is this machine. Decides whether BotBun may start or
    /// install anything — you cannot launch a process on someone else's PC,
    /// and quietly starting a second local brain when the network one is down
    /// would answer from an empty memory and look like amnesia.
    ///
    /// The host is compared exactly: a substring test let
    /// "http://127.0.0.1.evil.com" or "http://localhost.lan" pass as local.
    pub fn is_local(&self) -> bool {
        reqwest::Url::parse(&self.base)
            .ok()
            .and_then(|u| u.host_str().map(str::to_string))
            .is_some_and(|h| matches!(h.as_str(), "localhost" | "127.0.0.1" | "[::1]"))
    }

    fn exe_path() -> Option<std::path::PathBuf> {
        crate::setup::ollama_exe()
    }

    pub async fn is_running(&self) -> bool {
        self.client
            .get(format!("{}/api/version", self.base))
            .timeout(std::time::Duration::from_secs(2))
            .send()
            .await
            .is_ok()
    }

    /// Make sure the Ollama server is up: reuse a running instance,
    /// otherwise start the installed binary silently.
    /// Stop the local server so it can be started again with a new store.
    ///
    /// Both processes, and the tray one first: `ollama app.exe` supervises
    /// `ollama.exe` and will restart it within seconds — with the old
    /// environment, which is exactly what we are trying to change. Killing the
    /// server alone reliably produces a server that comes back wrong.
    ///
    /// Never for a brain on someone else's machine. Refusing is the whole
    /// point: that process is not ours to end.
    pub async fn stop_local(&self) -> Result<(), String> {
        if !self.is_local() {
            return Err("That brain is on another machine and is not ours to stop.".into());
        }
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            for name in ["ollama app.exe", "ollama.exe"] {
                let _ = std::process::Command::new("taskkill")
                    .args(["/F", "/IM", name])
                    .creation_flags(0x08000000)
                    .output();
            }
        }
        #[cfg(not(windows))]
        {
            let _ = std::process::Command::new("pkill").args(["-f", "ollama"]).output();
        }
        // Until the port is actually free. Starting a new server against a
        // socket the old one still holds fails in a way that looks like the
        // new store being at fault.
        for _ in 0..20 {
            if !self.is_running().await {
                return Ok(());
            }
            tokio::time::sleep(std::time::Duration::from_millis(250)).await;
        }
        Err("Ollama is still running and would not stop.".into())
    }

    pub async fn ensure_running(&self) -> Result<(), String> {
        if self.is_running().await {
            return Ok(());
        }
        // A brain on another PC is not ours to start. Say plainly which machine
        // is unreachable — "could not start BotBun's brain" would be a lie, and
        // would send the user looking on the wrong computer.
        if !self.is_local() {
            return Err(format!(
                "Can't reach the shared brain at {}. Check that computer is on, BotBun is running \
                 on it, and it's sharing its brain.",
                self.base
            ));
        }
        let exe = Self::exe_path().ok_or_else(|| {
            "Ollama is not installed. Please install it from ollama.com and restart BotBun."
                .to_string()
        })?;
        let mut cmd = std::process::Command::new(exe);
        cmd.arg("serve");
        // Handed to the server explicitly rather than left to whatever the
        // environment happened to hold when something else started it. On the
        // machine this was written for, `OLLAMA_MODELS` pointed at another
        // drive and the weights were on C: anyway, because the process that
        // started Ollama predated the setting and nothing ever reconciled the
        // two.
        cmd.env("OLLAMA_MODELS", model_store());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(0x08000000); // CREATE_NO_WINDOW
        }
        cmd.spawn().map_err(|e| format!("Could not start BotBun's brain: {e}"))?;
        for _ in 0..60 {
            tokio::time::sleep(std::time::Duration::from_millis(500)).await;
            if self.is_running().await {
                return Ok(());
            }
        }
        Err("BotBun's brain did not start in time. Try restarting the app.".to_string())
    }

    pub async fn list_models(&self) -> Vec<String> {
        let resp = self
            .client
            .get(format!("{}/api/tags", self.base))
            .send()
            .await;
        let Ok(resp) = resp else { return vec![] };
        let Ok(v) = resp.json::<serde_json::Value>().await else {
            return vec![];
        };
        v["models"]
            .as_array()
            .map(|arr| {
                arr.iter()
                    .filter_map(|m| m["name"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    }

    /// Pull a model, emitting `pull-progress` events for the UI.
    /// Stop the download in progress. Harmless when none is running.
    pub fn cancel_pull(&self) {
        self.cancel.store(true, std::sync::atomic::Ordering::SeqCst);
    }

    /// True while a download is being stopped.
    pub fn pull_cancelled(&self) -> bool {
        self.cancel.load(std::sync::atomic::Ordering::SeqCst)
    }

    pub async fn pull(&self, model: &str, app: &AppHandle) -> Result<(), String> {
        // Cleared here rather than after the last download, so a cancel that
        // lands as one pull ends cannot silently kill the next one.
        self.cancel.store(false, std::sync::atomic::Ordering::SeqCst);

        let resp = self
            .client
            .post(format!("{}/api/pull", self.base))
            .json(&json!({ "model": model, "stream": true }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let mut stream = resp.bytes_stream();
        let mut buf = Vec::new();
        while let Some(chunk) = stream.next().await {
            // Between chunks, which is often enough: the stream reports every
            // few hundred kilobytes. Dropping the response closes the
            // connection; Ollama keeps the layers it already has, so pressing
            // install again resumes rather than starting over.
            if self.pull_cancelled() {
                return Err(PULL_CANCELLED.to_string());
            }
            let chunk = chunk.map_err(|e| e.to_string())?;
            buf.extend_from_slice(&chunk);
            while let Some(pos) = buf.iter().position(|&b| b == b'\n') {
                let line: Vec<u8> = buf.drain(..=pos).collect();
                if let Ok(v) = serde_json::from_slice::<serde_json::Value>(&line) {
                    if let Some(err) = v["error"].as_str() {
                        return Err(err.to_string());
                    }
                    app.emit(
                        "pull-progress",
                        PullProgress {
                            model: model.to_string(),
                            status: v["status"].as_str().unwrap_or("").to_string(),
                            total: v["total"].as_u64().unwrap_or(0),
                            completed: v["completed"].as_u64().unwrap_or(0),
                        },
                    )
                    .ok();
                }
            }
        }
        Ok(())
    }

    pub async fn delete_model(&self, model: &str) -> Result<(), String> {
        let resp = self
            .client
            .delete(format!("{}/api/delete", self.base))
            .json(&json!({ "model": model }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        if resp.status().is_success() {
            Ok(())
        } else {
            Err(format!("Could not remove {model}"))
        }
    }

    /// Non-streaming completion. The rail's local answers come through here.
    pub async fn generate(&self, model: &str, system: &str, prompt: &str) -> Result<String, String> {
        let reasons = thinks_aloud(model);

        let mut options = json!({
            "temperature": 0.1,
            "num_ctx": self.num_ctx,
        });
        // A ceiling on the reply, and only on models whose reply is the whole
        // of what they generate.
        //
        // A reasoning model spends several hundred tokens deliberating before
        // its first word, and that spend counts against this budget. Measured
        // here: qwen3:4b used all 300 on reasoning and returned an empty
        // `content`, which reached the user as three minutes of waiting and
        // then nothing. Capping a model that thinks out loud does not shorten
        // the answer, it removes it.
        if !reasons {
            options["num_predict"] = json!(MAX_REPLY_TOKENS);
        }

        let mut body = json!({
            "model": model,
            "messages": [
                { "role": "system", "content": system },
                { "role": "user", "content": prompt }
            ],
            "stream": false,
            "keep_alive": KEEP_ALIVE,
            "options": options
        });
        // Asking for thinking is what keeps thinking out of the answer.
        //
        // This was `false`, which reads as "do not deliberate" and is not what
        // it does. Ollama 0.34.0 accepts it and qwen3 reasons regardless — but
        // having been told no reasoning was coming, Ollama stops splitting it
        // into `message.thinking` and leaves it in `message.content` with no
        // `<think>` tags around it. So the flag that was meant to hide the
        // deliberation was the reason it was on screen, presented as the
        // answer. With `true`, `content` holds the answer by itself.
        if reasons {
            body["think"] = json!(true);
        }

        let resp = self
            .client
            .post(format!("{}/api/chat", self.base))
            // Loading several gigabytes off a busy disk is slow the first time
            // and instant afterwards, so this is generous. It exists so that a
            // model which will never answer says so, instead of leaving
            // "Thinking..." on screen for the rest of the day.
            .timeout(std::time::Duration::from_secs(300))
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_timeout() {
                    format!(
                        "{model} did not answer within five minutes. It is usually too \
                         large for this machine — pick a smaller one under Settings, AI."
                    )
                } else {
                    e.to_string()
                }
            })?;
        let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        if let Some(err) = v["error"].as_str() {
            return Err(err.to_string());
        }
        let msg = &v["message"];
        // `thinking` is read only to be discarded. It is the model's private
        // working and the whole point is that it does not reach the user;
        // naming it here is what keeps it out of `content`.
        let answer = strip_thinking(msg["content"].as_str().unwrap_or(""));
        if answer.is_empty() {
            let thought = msg["thinking"].as_str().unwrap_or("").len();
            if thought > 0 {
                // It answered, in a sense. It just never stopped deliberating
                // long enough to say anything, and silence is the one result
                // that gives the user nothing to act on.
                return Err(format!(
                    "{model} spent the whole reply thinking and never reached an answer. Reasoning models are slow on this machine — under Settings, AI, pick one that does not think out loud."
                ));
            }
        }
        Ok(answer)
    }

    /// Generate JSON constrained to a schema. Ollama enforces the shape during
    /// decoding, so malformed output is impossible — no more lost memories.
    pub async fn generate_schema(
        &self,
        model: &str,
        system: &str,
        prompt: &str,
        schema: serde_json::Value,
    ) -> Result<serde_json::Value, String> {
        let resp = self
            .client
            .post(format!("{}/api/chat", self.base))
            .json(&json!({
                "model": model,
                "messages": [
                    { "role": "system", "content": system },
                    { "role": "user", "content": prompt }
                ],
                "stream": false,
                "keep_alive": KEEP_ALIVE,
                "format": schema,
                "options": { "temperature": 0.1, "num_ctx": self.num_ctx }
            }))
            .send()
            .await
            .map_err(|e| e.to_string())?;
        let v: serde_json::Value = resp.json().await.map_err(|e| e.to_string())?;
        if let Some(err) = v["error"].as_str() {
            return Err(err.to_string());
        }
        let content = v["message"]["content"].as_str().unwrap_or("");
        serde_json::from_str(content)
            .map_err(|e| format!("model returned unusable JSON: {e}"))
    }

}
