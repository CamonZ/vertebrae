//! The backbone: a GGUF model llama.cpp embeds each prompt with, read by
//! the heads it ships with.
use anyhow::{ensure, Context, Result};
use llama_cpp_2::{
    context::{
        params::{KvCacheType, LlamaContextParams, LlamaPoolingType},
        LlamaContext,
    },
    llama_backend::LlamaBackend,
    llama_batch::LlamaBatch,
    model::{params::LlamaModelParams, LlamaModel},
};
use sha2::{Digest, Sha256};
use std::{
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
};
use vertebrae_code_scoring::{Gates, Heads, Job, Scores};

const LIMIT: usize = 8192;
const BATCH: usize = 512;

fn fit_token_budget<T>(tokens: &mut Vec<T>) {
    if tokens.len() > LIMIT {
        let head = LIMIT * 2 / 3;
        tokens.drain(head..tokens.len() - (LIMIT - head));
    }
}

fn find_gguf(dir: &Path) -> Result<PathBuf> {
    for candidate in ["qwen35-0.8b-aposd-v2-q4_k_m.gguf", "vertebrae-q4_k_m.gguf"] {
        let path = dir.join(candidate);
        if path.is_file() {
            return Ok(path);
        }
    }
    let mut matches: Vec<PathBuf> = fs::read_dir(dir)?
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|path| path.is_file() && path.extension().is_some_and(|ext| ext == "gguf"))
        .collect();
    matches.sort();
    ensure!(
        matches.len() == 1,
        "expected one .gguf model file in {}, found {}",
        dir.display(),
        matches.len()
    );
    Ok(matches.remove(0))
}

pub(crate) struct Model {
    backbone: LlamaModel,
    backend: LlamaBackend,
    heads: Heads,
    digest: String,
}
impl Model {
    pub fn load(dir: &Path) -> Result<Self> {
        let heads = Heads::load(dir)?;
        let path = find_gguf(dir)?;
        let mut hash = Sha256::new();
        std::io::copy(&mut fs::File::open(&path)?, &mut hash)?;
        llama_cpp_2::send_logs_to_tracing(Default::default());
        let backend = LlamaBackend::init()?;
        let params = LlamaModelParams::default().with_n_gpu_layers(if cfg!(target_os = "macos") {
            u32::MAX
        } else {
            0
        });
        let backbone = LlamaModel::load_from_file(&backend, &path, &params)
            .with_context(|| format!("failed to load GGUF model {}", path.display()))?;
        ensure!(
            backbone.n_embd_out() as usize == heads.hidden_size(),
            "unexpected backbone width {} (manifest expects {})",
            backbone.n_embd_out(),
            heads.hidden_size()
        );
        Ok(Self {
            backbone,
            backend,
            heads,
            digest: format!("{:x}", hash.finalize()),
        })
    }

    pub fn new_context(&self) -> Result<LlamaContext<'_>> {
        let params = LlamaContextParams::default()
            .with_embeddings(true)
            .with_pooling_type(LlamaPoolingType::Last)
            .with_n_ctx(NonZeroU32::new(LIMIT as u32))
            .with_n_batch(BATCH as u32)
            .with_n_ubatch(BATCH as u32)
            .with_type_k(KvCacheType::Q8_0)
            .with_type_v(KvCacheType::Q8_0)
            .with_flash_attention_policy(1);

        self.backbone
            .new_context(&self.backend, params)
            .context("failed to create llama context")
    }

    fn decode<'ctx>(&self, ctx: &'ctx mut LlamaContext<'_>, prompt: &str) -> Result<&'ctx [f32]> {
        let mut tokens = self
            .backbone
            .vocab()
            .tokenize(prompt.as_bytes(), true, false);
        fit_token_budget(&mut tokens);

        let mut batch = LlamaBatch::new(BATCH, 1);
        for (index, chunk) in tokens.chunks(BATCH).enumerate() {
            batch.clear();
            for (offset, token) in chunk.iter().enumerate() {
                batch.add(*token, (index * BATCH + offset) as i32, &[0], true)?;
            }
            ctx.decode(&mut batch).context("llama decode failed")?;
        }

        let hidden = ctx
            .embeddings_seq_ith(0)
            .context("failed to read sequence embeddings")?;
        ensure!(
            hidden.len() == self.heads.hidden_size(),
            "unexpected embedding width {} (expected {})",
            hidden.len(),
            self.heads.hidden_size()
        );
        Ok(hidden)
    }

    fn embed<'ctx>(&self, ctx: &'ctx mut LlamaContext<'_>, prompt: &str) -> Result<&'ctx [f32]> {
        ctx.clear_kv_cache();
        self.decode(ctx, prompt)
    }

    pub fn score(
        &self,
        ctx: &mut LlamaContext<'_>,
        job: &Job,
        gates: &mut Gates,
    ) -> Result<Scores> {
        self.heads.score(job, gates, &self.digest, &mut |prompt| {
            self.embed(ctx, prompt).map(<[f32]>::to_vec)
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;
    use vertebrae_code_scoring::Source;
    use vertebrae_syntax::semantic::LineSpan;

    /// Embeddings and scores from one reused context equal those of a
    /// fresh context per prompt, in any order.
    pub(crate) fn scores_against_fresh_contexts(dir: &Path) {
        let model = Model::load(dir).unwrap();
        let long = format!(
            "fn long() {{\n{} }}\n",
            "    std::hint::black_box(42);\n".repeat(75)
        );
        let jobs: Vec<Job> = [
            Source::new("a.rs", "fn add(a: i32, b: i32) -> i32 { a + b }\n")
                .function(LineSpan { start: 1, end: 1 }),
            Source::new("b.rs", long.as_str()).function(LineSpan { start: 1, end: 76 }),
            Source::new("c.rs", "let result = value.checked_add(1);\n")
                .block(LineSpan { start: 1, end: 1 }),
        ]
        .into_iter()
        .map(Option::unwrap)
        .collect();

        let fresh: Vec<_> = jobs
            .iter()
            .map(|job| {
                let mut ctx = model.new_context().unwrap();
                model.score(&mut ctx, job, &mut Gates::default()).unwrap()
            })
            .collect();

        let mut ctx = model.new_context().unwrap();
        for index in [0, 1, 2, 1, 0, 2] {
            let actual = model
                .score(&mut ctx, &jobs[index], &mut Gates::default())
                .unwrap();
            let expected = &fresh[index];
            assert!(!expected.heads.is_empty());
            assert!(actual.heads.keys().eq(expected.heads.keys()));
            for (head, probes) in &expected.heads {
                assert!(actual.heads[head].keys().eq(probes.keys()));
                for (probe, expected) in probes {
                    let actual = actual.heads[head][probe];
                    assert!(
                        (actual - expected).abs() <= 1e-5,
                        "{head}/{probe}: {actual} != {expected} for input {index}"
                    );
                }
            }
        }
    }

    #[test]
    fn only_over_budget_inputs_lose_the_middle() {
        for len in [LIMIT - 1, LIMIT, LIMIT + 1, 2 * LIMIT] {
            let mut ids: Vec<_> = (0..len).collect();
            fit_token_budget(&mut ids);
            let head = 5461;
            let tail = 2731;
            let expected: Vec<_> = if len <= LIMIT {
                (0..len).collect()
            } else {
                (0..head).chain(len - tail..len).collect()
            };
            assert_eq!(ids, expected);
        }
    }
}
