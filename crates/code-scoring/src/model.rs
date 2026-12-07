use crate::head::{Family, Head};
use crate::route::{Job, Pass, GENERATED_THRESHOLD};
use crate::Scores;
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
    collections::{HashMap, HashSet, VecDeque},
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

pub(crate) struct LinearHead {
    head: Head,
    labels: Vec<String>,
    weights: Vec<f32>,
    bias: Vec<f32>,
}

impl LinearHead {
    fn probabilities(&self, hidden: &[f32]) -> Result<Vec<f32>> {
        let mut values: Vec<f32> = self
            .weights
            .chunks_exact(hidden.len())
            .zip(&self.bias)
            .map(|(row, b)| row.iter().zip(hidden).map(|(w, h)| w * h).sum::<f32>() + b)
            .collect();
        if self.head.spec().softmax {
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
            self.head.name()
        );
        Ok(values)
    }
}

/// Recent generated-code verdicts by gate prompt: a file's units share one,
/// and arrive together.
#[derive(Default)]
pub(crate) struct Gates(VecDeque<(String, bool)>);

impl Gates {
    const CAPACITY: usize = 16;

    fn generated(&mut self, prompt: &str, judge: impl FnOnce() -> Result<bool>) -> Result<bool> {
        if let Some((_, verdict)) = self.0.iter().find(|(seen, _)| seen == prompt) {
            return Ok(*verdict);
        }
        let verdict = judge()?;
        if self.0.len() == Self::CAPACITY {
            self.0.pop_front();
        }
        self.0.push_back((prompt.to_owned(), verdict));
        Ok(verdict)
    }
}

type HeadScores = indexmap::IndexMap<String, indexmap::IndexMap<String, f32>>;

/// Run `job`'s passes: embed each prompt some loaded head reads, and no
/// other. Design heads are dropped when the job's gate finds generated code.
pub(crate) fn run(
    heads: &[LinearHead],
    job: &Job,
    gates: &mut Gates,
    embed: &mut dyn FnMut(&str) -> Result<Vec<f32>>,
) -> Result<HeadScores> {
    fn reads<'a>(heads: &'a [LinearHead], pass: &'a Pass) -> impl Iterator<Item = &'a LinearHead> {
        heads
            .iter()
            .filter(|loaded| pass.heads.contains(&loaded.head))
    }
    let design = job
        .passes()
        .iter()
        .any(|pass| reads(heads, pass).any(|loaded| loaded.head.family() == Family::Design));
    let generated = match job.gate() {
        Some(prompt) if design => gates.generated(prompt, || {
            let Some(flags) = heads.iter().find(|loaded| loaded.head == Head::BlockFlags) else {
                return Ok(false);
            };
            let probabilities = flags.probabilities(&embed(prompt)?)?;
            Ok(flags
                .labels
                .iter()
                .zip(probabilities)
                .any(|(label, p)| label == "generated" && p >= GENERATED_THRESHOLD))
        })?,
        _ => false,
    };

    let mut scores = HeadScores::new();
    for pass in job.passes() {
        let read: Vec<_> = reads(heads, pass)
            .filter(|loaded| !(generated && loaded.head.family() == Family::Design))
            .collect();
        if read.is_empty() {
            continue;
        }
        let hidden = embed(&pass.prompt)?;
        for loaded in read {
            let probabilities = loaded.probabilities(&hidden)?;
            scores.insert(
                loaded.head.name().into(),
                loaded.labels.iter().cloned().zip(probabilities).collect(),
            );
        }
    }
    Ok(scores)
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
    heads: Vec<LinearHead>,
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
    for head in Head::ALL {
        let spec = head.spec();
        let (name, key) = (spec.name, spec.key);
        let required = spec.required;
        let Some(labels) = manifest.meta.remove(key) else {
            ensure!(!required, "missing {key} labels");
            continue;
        };
        let n = labels.len();
        ensure!(
            n > 0 && labels.iter().collect::<HashSet<_>>().len() == n,
            "invalid {key} labels"
        );
        let entry = crate::catalog::head(name).expect("every head has a catalog entry");
        if let Some(label) = labels.iter().find(|label| entry.probe(label).is_none()) {
            anyhow::bail!("{key} label {label} has no probe catalog entry");
        }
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
        heads.push(LinearHead {
            head,
            labels,
            weights: read("weight", &[n, width])?,
            bias: read("bias", &[n])?,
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
    heads: Vec<LinearHead>,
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

    pub fn score(
        &self,
        ctx: &mut LlamaContext<'_>,
        job: &Job,
        gates: &mut Gates,
    ) -> Result<Scores> {
        let heads = run(&self.heads, job, gates, &mut |prompt| {
            self.embed(ctx, prompt).map(<[f32]>::to_vec)
        })?;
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
    use crate::Unit;

    impl Model {
        /// Every head of the unit's kind, unrouted.
        fn probe(&self, unit: &Unit, hidden: &[f32]) -> Result<HeadScores> {
            self.heads
                .iter()
                .filter(|loaded| loaded.head.spec().kind == unit.kind())
                .map(|loaded| {
                    let values = loaded.probabilities(hidden)?;
                    Ok((
                        loaded.head.name().to_owned(),
                        loaded.labels.iter().cloned().zip(values).collect(),
                    ))
                })
                .collect()
        }
    }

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
            assert!(!expected.is_empty());
            assert!(actual.keys().eq(expected.keys()));
            for (head, probes) in expected {
                assert!(actual[head].keys().eq(probes.keys()));
                for (probe, expected) in probes {
                    let actual = actual[head][probe];
                    assert!(
                        (actual - expected).abs() <= 1e-5,
                        "{head}/{probe}: {actual} != {expected} for input {index}"
                    );
                }
            }
        }
    }

    /// Fake heads of width one: `block_flags`' `generated` label is certain
    /// or impossible by its bias, so the oracle knows the gate's verdict.
    fn fake_heads(loaded: &[Head], generated: bool) -> Vec<LinearHead> {
        loaded
            .iter()
            .map(|&head| {
                let labels: Vec<String> = match head {
                    Head::BlockFlags => vec!["generated".into(), "example".into()],
                    _ => vec!["a".into(), "b".into()],
                };
                let bias = match (head, generated) {
                    (Head::BlockFlags, true) => vec![20.0, -20.0],
                    (Head::BlockFlags, false) => vec![-20.0, -20.0],
                    _ => vec![0.0, 0.0],
                };
                LinearHead {
                    head,
                    weights: vec![0.0; labels.len()],
                    labels,
                    bias,
                }
            })
            .collect()
    }

    #[hegel::test]
    fn runs_only_passes_a_loaded_head_reads(tc: hegel::TestCase) {
        use crate::Source;
        use hegel::generators as gs;
        use vertebrae_syntax::semantic::LineSpan;

        // Required heads are always loaded; each optional one may be absent.
        let loaded: Vec<Head> = Head::ALL
            .into_iter()
            .filter(|head| head.spec().required || tc.draw(gs::booleans()))
            .collect();
        let generated = tc.draw(gs::booleans());
        let heads = fake_heads(&loaded, generated);
        let text = "fn run() { spawn(work()); }\n#[cfg(test)]\nmod tests {\n    #[test]\n    fn runs() {}\n}\n";
        let source = Source::new("src/run.rs", text);
        let span = |n| LineSpan { start: n, end: n };
        let jobs: Vec<Job> = [
            source.file(),
            source.diff("+".into()),
            source.function(span(1)),
            source.function(span(5)),
            source.block(span(1)),
        ]
        .into_iter()
        .flatten()
        .collect();
        let job = &jobs[tc.draw(gs::integers::<usize>().max_value(jobs.len() - 1))];

        let mut gates = Gates::default();
        for round in 0..2 {
            let mut prompts = Vec::new();
            let scores = run(&heads, job, &mut gates, &mut |prompt| {
                prompts.push(prompt.to_owned());
                Ok(vec![1.0])
            })
            .unwrap();

            let routed: Vec<(&Pass, Vec<Head>)> = job
                .passes()
                .iter()
                .map(|pass| {
                    let read = pass
                        .heads
                        .iter()
                        .copied()
                        .filter(|head| loaded.contains(head))
                        .collect();
                    (pass, read)
                })
                .collect();
            let design = routed
                .iter()
                .flat_map(|(_, read)| read)
                .any(|head| head.family() == Family::Design);
            let kept = |head: &Head| !(generated && head.family() == Family::Design);
            let expected: Vec<&str> = routed
                .iter()
                .flat_map(|(_, read)| {
                    read.iter()
                        .filter(|head| kept(head))
                        .map(|head| head.name())
                })
                .collect();
            assert!(scores
                .keys()
                .map(String::as_str)
                .eq(expected.iter().copied()));

            // The gate embeds once per file, then answers from memory.
            let gate = job.gate().filter(|_| design && round == 0).into_iter();
            let read = routed
                .iter()
                .filter(|(_, read)| read.iter().any(kept))
                .map(|(pass, _)| pass.prompt.as_str());
            let expected: Vec<&str> = gate.chain(read).collect();
            assert_eq!(prompts, expected);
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
