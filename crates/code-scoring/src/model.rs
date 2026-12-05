use super::{Scores, Unit};
use anyhow::{ensure, Context, Result};
use llama_cpp_2::{
    context::params::{KvCacheType, LlamaContextParams, LlamaPoolingType},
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
    path::Path,
};

const WIDTH: usize = 2048;
const LIMIT: usize = 8192;
const BATCH: usize = 512;

fn fit_token_budget<T>(tokens: &mut Vec<T>) {
    if tokens.len() > LIMIT {
        let head = LIMIT * 2 / 3;
        tokens.drain(head..tokens.len() - (LIMIT - head));
    }
}

struct Head {
    name: &'static str,
    labels: Vec<String>,
    weights: Vec<f32>,
    bias: Vec<f32>,
    softmax: bool,
}
#[derive(Deserialize)]
struct Manifest {
    hidden_size: usize,
    meta: HashMap<String, Vec<String>>,
}

fn heads(dir: &Path) -> Result<Vec<Head>> {
    let mut manifest: Manifest =
        serde_json::from_slice(&fs::read(dir.join("heads_manifest.json"))?)?;
    ensure!(
        manifest.hidden_size == WIDTH,
        "unexpected manifest hidden size {}",
        manifest.hidden_size
    );
    let bytes = fs::read(dir.join("heads.safetensors"))?;
    let tensors = SafeTensors::deserialize(&bytes)?;
    let mut heads = Vec::new();
    for (name, key, softmax) in [
        ("block_form", "form", true),
        ("block_subject", "subject", true),
        ("block_flags", "block_flags", false),
        ("hunk_doing", "doing", true),
        ("hunk_importance", "importance", true),
        ("aposd_diff", "diff_probes", false),
        ("aposd_file", "file_probes", false),
        ("aposd_fn", "fn_probes", false),
    ] {
        let labels = manifest
            .meta
            .remove(key)
            .with_context(|| format!("missing {key} labels"))?;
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
            labels,
            weights: read("weight", &[n, WIDTH])?,
            bias: read("bias", &[n])?,
            softmax,
        });
    }
    Ok(heads)
}

pub(crate) struct Model {
    backbone: LlamaModel,
    backend: LlamaBackend,
    heads: Vec<Head>,
    digest: String,
}
impl Model {
    pub fn load(dir: &Path) -> Result<Self> {
        let heads = heads(dir)?;
        let path = dir.join("vertebrae-q4_k_m.gguf");
        let mut hash = Sha256::new();
        std::io::copy(&mut fs::File::open(&path)?, &mut hash)?;
        llama_cpp_2::send_logs_to_tracing(Default::default());
        let backend = LlamaBackend::init()?;
        let params = LlamaModelParams::default().with_n_gpu_layers(if cfg!(target_os = "macos") {
            u32::MAX
        } else {
            0
        });
        let backbone = LlamaModel::load_from_file(&backend, path, &params)?;
        ensure!(
            backbone.n_embd_out() == WIDTH as i32,
            "unexpected backbone width"
        );
        Ok(Self {
            backbone,
            backend,
            heads,
            digest: format!("{:x}", hash.finalize()),
        })
    }
    pub fn score(&self, lang: &str, unit: Unit) -> Result<Scores> {
        let mut tokens = self
            .backbone
            .vocab()
            .tokenize(unit.prompt(lang).as_bytes(), true, false);
        fit_token_budget(&mut tokens);
        let params = LlamaContextParams::default()
            .with_embeddings(true)
            .with_pooling_type(LlamaPoolingType::Last)
            .with_n_ctx(NonZeroU32::new(LIMIT as u32))
            .with_n_batch(BATCH as u32)
            .with_n_ubatch(BATCH as u32)
            .with_type_k(KvCacheType::Q8_0)
            .with_type_v(KvCacheType::Q8_0)
            .with_flash_attention_policy(1);
        let mut ctx = self.backbone.new_context(&self.backend, params)?;
        let mut batch = LlamaBatch::new(BATCH, 1);
        for (index, chunk) in tokens.chunks(BATCH).enumerate() {
            batch.clear();
            for (offset, token) in chunk.iter().enumerate() {
                batch.add(*token, (index * BATCH + offset) as i32, &[0], true)?;
            }
            ctx.decode(&mut batch)?;
        }
        let hidden = ctx.embeddings_seq_ith(0)?;
        ensure!(hidden.len() == WIDTH, "unexpected embedding width");
        let range = match unit {
            Unit::Block(_) => 0..3,
            Unit::Hunk { .. } => 3..5,
            Unit::Diff { .. } => 5..6,
            Unit::File(_) => 6..7,
            Unit::Function(_) => 7..8,
        };
        let mut heads = indexmap::IndexMap::new();
        for head in &self.heads[range] {
            let mut values: Vec<f32> = head
                .weights
                .chunks_exact(WIDTH)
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
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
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
