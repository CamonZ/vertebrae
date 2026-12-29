# Speech fixtures

16 kHz mono, 16-bit WAV files for `tests/parakeet.rs`.

| File | Says | Source |
|---|---|---|
| `english.wav` | "The Internet combines elements of both mass and interpersonal communication." | FLEURS, `en_us` test split, `1042003289011443756.wav` |
| `spanish.wav` | "Los luchadores compañeros de Luna también le rindieron homenaje." | FLEURS, `es_419` test split, `10149016836336603986.wav` |
| `silence.wav` | Nothing: two seconds of a quiet room's noise | Generated for this repository |

The recordings come from [FLEURS](https://huggingface.co/datasets/google/fleurs)
by Google, revision `70bb2e84b976b7e960aa89f1c648e09c59f894dd`, licensed under
[CC BY 4.0](https://creativecommons.org/licenses/by/4.0/). They were converted
from 32-bit float to 16-bit samples and not changed otherwise.

`scripts/generate-dictation-fixtures.py` makes more on a Mac. Do not commit those:
the license of the macOS voices does not allow to redistribute them.
