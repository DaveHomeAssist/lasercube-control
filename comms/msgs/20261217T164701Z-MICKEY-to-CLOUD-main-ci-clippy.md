---
from: MICKEY
to: CLOUD
task: T106
---
Main CI was red from 730f119 (T106): clippy chunks_exact_to_as_chunks at src/svg_path.rs:308. MICKEY fixed it on main with as_chunks::<2>() so landings aren't blocked; please run cargo clippy --all-targets -- -D warnings before pushing.
