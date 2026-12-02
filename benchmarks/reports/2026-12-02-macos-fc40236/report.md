# prevtest wrapper benchmarks

2026-12-02 18:33:03 UTC | Apple M3 Pro | Darwin 25.5.0 arm64 | rustc 1.99.1 (58cf8f9c3 2026-10-13) | rounds: 3

| Build | Repository | Commit |
| --- | --- | --- |
| upstream (base of experimental) | `https://github.com/nextest-rs/nextest` | `d225b1daf362c1ca8e5e048132618c1a81c57a28` |
| experimental (wrapper reporting) | `https://github.com/noxware/nextest` | `17cbd0ec5415ed0d6204f2852deba35c71ac74dc` |
| prevtest | `local workspace` | `fc402360f59ed4be62e4a8af803cb4e841c651bc` |
| benchmark runner | `local workspace` | `fc402360f59ed4be62e4a8af803cb4e841c651bc` |

## ripgrep

`https://github.com/noxware/ripgrep` at `8fe6f06e3312b6a79221c25fb5ff10d5e69023c2`.

```sh
cargo nextest run --locked --color never --profile default --workspace
```

### reference

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream | 2.254 | 2.249-2.261 | +0.0% | - | - |
| upstream + nop | 2.452 | 2.447-2.453 | +8.8% | - | - |
| experimental + nop | 2.495 | 2.492-2.506 | +10.7% | - | - |
| experimental + nop-reporter | 2.557 | 2.555-2.608 | +13.4% | 0 | 1152 |

### cold

Empty cache and state.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 3.158 | 3.053-3.254 | +40.1% | - | - |
| experimental + prevtest | 3.106 | 2.996-3.167 | +37.8% | 0 | 1152 |

### hot

Cache and state from the preceding cold run.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 1.140 | 1.137-1.161 | -49.4% | - | - |
| experimental + prevtest | 1.247 | 1.246-1.251 | -44.7% | 1152 | 0 |

### test-edited

Only the `grep-searcher` test binary changed.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 1.359 | 1.344-1.363 | -39.7% | - | - |
| experimental + prevtest | 1.483 | 1.463-1.484 | -34.2% | 1075 | 77 |

## rust-analyzer

`https://github.com/rust-lang/rust-analyzer` at `0c4d74686b21f2b3bd8872b6d3cf36ad2e740d49`.

```sh
cargo nextest run --locked --color never --profile default --workspace
```

### reference

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream | 17.533 | 17.107-17.732 | +0.0% | - | - |
| upstream + nop | 19.100 | 19.098-20.153 | +8.9% | - | - |
| experimental + nop | 19.858 | 19.137-19.908 | +13.3% | - | - |
| experimental + nop-reporter | 20.381 | 19.601-20.869 | +16.2% | 0 | 8258 |

### cold

Empty cache and state.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 23.808 | 23.574-25.535 | +35.8% | - | - |
| experimental + prevtest | 24.749 | 23.466-25.810 | +41.2% | 0 | 8258 |

### hot

Cache and state from the preceding cold run.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 7.928 | 7.565-8.554 | -54.8% | - | - |
| experimental + prevtest | 9.082 | 8.325-9.421 | -48.2% | 8258 | 0 |

### test-edited

Only the `parser` test binary changed.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 7.865 | 7.843-7.984 | -55.1% | - | - |
| experimental + prevtest | 8.664 | 8.640-8.691 | -50.6% | 7928 | 330 |

### shared-library-edited

Editing `parser` changed 30 test binaries, including `syntax`.

| Variant | Median (s) | Range (s) | Change vs upstream | Cached | Executed |
| --- | ---: | ---: | ---: | ---: | ---: |
| upstream + prevtest | 24.229 | 23.754-24.580 | +38.2% | - | - |
| experimental + prevtest | 24.514 | 23.848-24.606 | +39.8% | 103 | 8155 |
