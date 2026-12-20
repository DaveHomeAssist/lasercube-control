# Eval roadmap

## Release 1.0: Nesting
status: 🚧
goal: Indentation must form a clean tree.

### Work
    - [🔵] **Dangling child** — no parent above it.
- [🔵] **Parent**
    - [🔵] Child at four spaces
  - [🔵] Sibling at two spaces matches no open level

### Exit gate
- [ ] Suite passes with zero failures
