//! The model's classifier heads: loading them from a model directory and
//! running a [`Job`]'s passes through them. The backbone that embeds each
//! prompt is the caller's (see `vertebrae-code-scoring-runtime`), so this
//! module, like the rest of the crate, does not link llama.cpp.
use crate::head::{Family, Head};
use crate::route::{Job, Pass, GENERATED_THRESHOLD};
use crate::Scores;
use anyhow::{ensure, Result};
use safetensors::{Dtype, SafeTensors};
use serde::Deserialize;
use std::{
    collections::{HashMap, HashSet, VecDeque},
    fs,
    path::Path,
};

struct LinearHead {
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
pub struct Gates(VecDeque<(String, bool)>);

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
fn run(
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

/// The heads a model directory ships, checked against the probe catalog.
pub struct Heads {
    hidden_size: usize,
    heads: Vec<LinearHead>,
    ui_hidden_probes: Vec<String>,
}

/// An embedding of one prompt, as wide as [`Heads::hidden_size`].
pub type Embed<'a> = dyn FnMut(&str) -> Result<Vec<f32>> + 'a;

impl Heads {
    /// Read `heads_manifest.json` and `heads.safetensors` from `dir`.
    pub fn load(dir: &Path) -> Result<Self> {
        heads(dir)
    }

    /// The embedding width every head reads.
    pub fn hidden_size(&self) -> usize {
        self.hidden_size
    }

    /// Score `job`, embedding its prompts with `embed`; `backbone` names
    /// the backbone (its file's SHA-256) in the scores.
    pub fn score(
        &self,
        job: &Job,
        gates: &mut Gates,
        backbone: &str,
        embed: &mut Embed<'_>,
    ) -> Result<Scores> {
        Ok(Scores {
            gguf_sha256: backbone.to_owned(),
            heads: run(&self.heads, job, gates, embed)?,
            ui_hidden_probes: self.ui_hidden_probes.clone(),
        })
    }
}

#[expect(
    clippy::expect_used,
    reason = "RATCHET: pre-existing violation grandfathered by the strict lint ratchet; fix and remove"
)]
fn heads(dir: &Path) -> Result<Heads> {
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
    Ok(Heads {
        hidden_size: width,
        heads,
        ui_hidden_probes: manifest.ui_hidden_probes,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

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

    /// A manifest or weights the catalog or the shapes disagree with is
    /// refused, naming what is wrong.
    #[test]
    fn malformed_heads_are_refused_with_their_reason() {
        use safetensors::tensor::{serialize_to_file, Dtype, TensorView};
        let temp = tempfile::tempdir().unwrap();
        let dir = temp.path();
        let weights = vec![0; 1024 * 4];
        let tensor = TensorView::new(Dtype::F32, vec![1, 1024], &weights).unwrap();
        serialize_to_file(
            [("block_form.weight", tensor)],
            None,
            &dir.join("heads.safetensors"),
        )
        .unwrap();
        for (width, labels, reason) in [
            (0, vec!["checks"], "hidden size"),
            (
                1024,
                vec!["unknown"],
                "form label unknown has no probe catalog entry",
            ),
            (1024, vec!["checks", "wiring"], "dimensions"),
            (2048, vec!["checks"], "dimensions"),
            (1024, vec!["checks"], "block_form.bias"),
        ] {
            std::fs::write(
                dir.join("heads_manifest.json"),
                serde_json::json!({"hidden_size":width,"meta":{"form":labels}}).to_string(),
            )
            .unwrap();
            let error = Heads::load(dir).err().expect("malformed heads load");
            assert!(format!("{error:#}").contains(reason), "{error:#}");
        }
    }
}
