# Local Opus decoder fix

Based on [Rusopus 0.1.1](https://github.com/TadeuszWolfGang/Rusopus/tree/82fe31d5d8e5aa6b94f1fc2e306d39c69f27e6e8/crates/opus-decoder).
The crates.io archive SHA-256 is 15ae32c275dabb0cd2c863460bf349e9abc3568ba2abf0f9eb7b7d2edeeed07e.
The source and README come from that archive. The license files come from the upstream repository.
The standalone manifest omits upstream benchmarks, integration test targets and development dependencies.

CELT time division can turn eight short blocks into sixteen. Keep the intermediate
PVQ collapse mask as u32 until the existing post-TF fold combines the high and
low blocks. The final per-band mask remains eight bits. Tests in celt/vq.rs
and celt/bands.rs cover both steps.

Run cargo test --manifest-path vendor/opus-decoder/Cargo.toml --lib from the producer root.

The mixed-radix FFT in src/celt/kiss_fft.rs comes from
[TadeuszWolfGang's Rusopus performance change](https://github.com/TadeuszWolfGang/Rusopus/commit/ecb22cf694314eb09384de32a9b9a68059b6ff54).
The CELT module and MDCT use the same commit's reusable output, FFT and scratch buffers. The mask fix above
remains in place. The FFT tests compare all CELT sizes against a direct DFT.
