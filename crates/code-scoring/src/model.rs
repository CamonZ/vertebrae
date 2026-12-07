use super::{Scores, Unit};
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
use safetensors::{Dtype, SafeTensors};
use serde::Deserialize;
use sha2::{Digest, Sha256};
use std::{
    collections::{HashMap, HashSet},
    fs,
    num::NonZeroU32,
    path::{Path, PathBuf},
};

const LIMIT: usize = 8192;
const BATCH: usize = 512;

fn fit_token_budget<T>(tokens: &mut Vec<T>) {
    if tokens.len() > LIMIT {
        let head = LIMIT * 2 / 3;
        tokens.drain(head..tokens.len() - (LIMIT - head));
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum UnitKind {
    Block,
    Hunk,
    Diff,
    File,
    Function,
    TestPair,
}

struct Head {
    name: &'static str,
    kind: UnitKind,
    labels: Vec<String>,
    weights: Vec<f32>,
    bias: Vec<f32>,
    softmax: bool,
}
#[derive(Deserialize)]
struct Manifest {
    hidden_size: usize,
    meta: HashMap<String, Vec<String>>,
    #[serde(default)]
    ui_hidden_probes: Vec<String>,
}

struct LoadedHeads {
    hidden_size: usize,
    heads: Vec<Head>,
    ui_hidden_probes: Vec<String>,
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

fn heads(dir: &Path) -> Result<LoadedHeads> {
    let mut manifest: Manifest =
        serde_json::from_slice(&fs::read(dir.join("heads_manifest.json"))?)?;
    let width = manifest.hidden_size;
    ensure!(width > 0, "unexpected manifest hidden size {width}");
    let bytes = fs::read(dir.join("heads.safetensors"))?;
    let tensors = SafeTensors::deserialize(&bytes)?;
    let mut heads = Vec::new();
    for (name, key, kind, softmax, required) in [
        ("block_form", "form", UnitKind::Block, true, true),
        ("block_subject", "subject", UnitKind::Block, true, true),
        ("block_flags", "block_flags", UnitKind::Block, false, true),
        ("hunk_doing", "doing", UnitKind::Hunk, true, true),
        ("hunk_importance", "importance", UnitKind::Hunk, true, true),
        ("aposd_diff", "diff_probes", UnitKind::Diff, false, true),
        ("aposd_file", "file_probes", UnitKind::File, false, true),
        ("aposd_fn", "fn_probes", UnitKind::Function, false, true),
        (
            "test_quality",
            "test_quality_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "concurrency_and_actors",
            "concurrency_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "resilience_and_observability",
            "resilience_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "type_and_domain",
            "type_domain_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "architecture_and_ddd",
            "architecture_ddd_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "distributed_and_otp",
            "distributed_otp_probes",
            UnitKind::File,
            false,
            false,
        ),
        (
            "test_case_quality",
            "test_case_quality_probes",
            UnitKind::Function,
            false,
            false,
        ),
        (
            "test_pair_quality",
            "test_pair_quality_probes",
            UnitKind::TestPair,
            false,
            false,
        ),
    ] {
        let Some(labels) = manifest.meta.remove(key) else {
            ensure!(!required, "missing {key} labels");
            continue;
        };
        let n = labels.len();
        ensure!(
            n > 0 && labels.iter().collect::<HashSet<_>>().len() == n,
            "invalid {key} labels"
        );
        let read = |suffix: &str, shape: &[usize]| -> Result<Vec<f32>> {
            let t = tensors.tensor(&format!("{name}.{suffix}"))?;
            ensure!(
                t.shape() == shape && t.dtype() == Dtype::F32,
                "invalid {name}.{suffix} dimensions or dtype"
            );
            Ok(t.data()
                .chunks_exact(4)
                .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
                .collect())
        };
        heads.push(Head {
            name,
            kind,
            labels,
            weights: read("weight", &[n, width])?,
            bias: read("bias", &[n])?,
            softmax,
        });
    }
    Ok(LoadedHeads {
        hidden_size: width,
        heads,
        ui_hidden_probes: manifest.ui_hidden_probes,
    })
}

pub(crate) struct Model {
    backbone: LlamaModel,
    backend: LlamaBackend,
    hidden_size: usize,
    heads: Vec<Head>,
    ui_hidden_probes: Vec<String>,
    digest: String,
}
impl Model {
    pub fn load(dir: &Path) -> Result<Self> {
        let loaded = heads(dir)?;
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
            backbone.n_embd_out() as usize == loaded.hidden_size,
            "unexpected backbone width {} (manifest expects {})",
            backbone.n_embd_out(),
            loaded.hidden_size
        );
        Ok(Self {
            backbone,
            backend,
            hidden_size: loaded.hidden_size,
            heads: loaded.heads,
            ui_hidden_probes: loaded.ui_hidden_probes,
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
            hidden.len() == self.hidden_size,
            "unexpected embedding width {} (expected {})",
            hidden.len(),
            self.hidden_size
        );
        Ok(hidden)
    }

    fn embed<'ctx>(&self, ctx: &'ctx mut LlamaContext<'_>, prompt: &str) -> Result<&'ctx [f32]> {
        ctx.clear_kv_cache();
        self.decode(ctx, prompt)
    }

    pub fn score(&self, ctx: &mut LlamaContext<'_>, lang: &str, unit: &Unit) -> Result<Scores> {
        let hidden = self.embed(ctx, &unit.prompt(lang))?;
        self.probe(unit, hidden)
    }

    fn probe(&self, unit: &Unit, hidden: &[f32]) -> Result<Scores> {
        let kind = match unit {
            Unit::Block(_) => UnitKind::Block,
            Unit::Hunk { .. } => UnitKind::Hunk,
            Unit::Diff { .. } => UnitKind::Diff,
            Unit::File(_) => UnitKind::File,
            Unit::Function(_) => UnitKind::Function,
            Unit::TestPair { .. } => UnitKind::TestPair,
        };

        let mut heads = indexmap::IndexMap::new();
        for head in self.heads.iter().filter(|head| head.kind == kind) {
            let mut values: Vec<f32> = head
                .weights
                .chunks_exact(self.hidden_size)
                .zip(&head.bias)
                .map(|(row, b)| row.iter().zip(hidden).map(|(w, h)| w * h).sum::<f32>() + b)
                .collect();

            if head.softmax {
                let max = values.iter().copied().fold(f32::NEG_INFINITY, f32::max);
                values.iter_mut().for_each(|v| *v = (*v - max).exp());
                let sum: f32 = values.iter().sum();
                values.iter_mut().for_each(|v| *v /= sum);
            } else {
                values
                    .iter_mut()
                    .for_each(|v| *v = 1.0 / (1.0 + (-*v).exp()));
            }

            ensure!(
                values.iter().all(|v| v.is_finite()),
                "nonfinite {} probability",
                head.name
            );
            heads.insert(
                head.name.into(),
                head.labels.iter().cloned().zip(values).collect(),
            );
        }

        Ok(Scores {
            gguf_sha256: self.digest.clone(),
            heads,
            ui_hidden_probes: self.ui_hidden_probes.clone(),
        })
    }
}

#[cfg(test)]
pub(super) mod tests {
    use super::*;

    pub(crate) fn scores_against_fresh_contexts(dir: &Path) {
        let model = Model::load(dir).unwrap();
        let inputs = [
            Unit::Function("fn add(a: i32, b: i32) -> i32 { a + b }".into()),
            Unit::Function(format!(
                "fn long() {{\n{} }}",
                "    std::hint::black_box(42);\n".repeat(75)
            )),
            Unit::Block("let result = value.checked_add(1);".into()),
        ];

        let fresh: Vec<_> = inputs
            .iter()
            .map(|unit| {
                let mut ctx = model.new_context().unwrap();
                let hidden = model.decode(&mut ctx, &unit.prompt("rust")).unwrap();
                (hidden.to_vec(), model.probe(unit, hidden).unwrap())
            })
            .collect();

        let mut ctx = model.new_context().unwrap();
        for index in [0, 1, 2, 1, 0, 2] {
            let unit = &inputs[index];
            let hidden = model.embed(&mut ctx, &unit.prompt("rust")).unwrap();
            let (expected_hidden, expected) = &fresh[index];

            assert_eq!(hidden.len(), expected_hidden.len());
            for (actual, expected) in hidden.iter().zip(expected_hidden) {
                assert!(
                    (actual - expected).abs() <= 1e-5,
                    "embedding value {actual} != {expected} for input {index}"
                );
            }

            let actual = model.probe(unit, hidden).unwrap();
            assert_eq!(actual.gguf_sha256, expected.gguf_sha256);
            assert_eq!(actual.ui_hidden_probes, expected.ui_hidden_probes);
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
