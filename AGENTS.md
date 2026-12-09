# Workspace conventions

- Keep hardware, software and protocol policy specific to downstream models in those models.
- Use native Rust module paths, the workspace lint configuration and safe Rust.
- Preserve public behavior and consumer fixtures. Add a failing behavioral test before changing behavior.
- Keep repository paths portable. Stage source and reproducible test inputs only.
- Run the Rust 1.96 verification commands in the README before releases. Publish only with explicit authorization.
