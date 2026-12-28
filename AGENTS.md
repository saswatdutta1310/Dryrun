1. Work directly on main, one task at a time. Never create branches, worktrees or merges. Start only when git status is clean. Touch only the paths the task names. If you need another path, stop and ask.
2. One logical change per commit. Every commit builds and passes tests.
3. Before each commit run: cargo fmt --all --check; cargo clippy --workspace --all-targets -- -D warnings; cargo test --workspace.
4. Commit messages use Conventional Commits, imperative mood, subject under 72 characters. Add a short body only to explain why. No emojis, no filler words, no tool or assistant names, no Co-authored-by or generated-by trailers. Use the git identity already configured.
5. Tests ship in the same commit as the code they cover.
6. No unwrap or expect outside tests. No TODO stubs presented as finished. Comments explain why, not what.
7. Never weaken or delete a test to make it pass. Report failures honestly.
8. Never push, rebase or rewrite history. When done, rerun the checks, list the new commits and stop.
9. The suggested commit messages must match what the commit really does. Adjust the wording if it does not.

## Parallel work

These rules override any conflicting rule above:

- Another agent is working in this folder on main. Uncommitted files outside your task paths are theirs. Do not edit, stage, move or delete them.
- A dirty git status is expected.
- Never run git add -A, git add ., git commit -a, stash, reset, restore, checkout, clean or amend.
- Stage your files by name, then commit with: git commit -m "<message>" -- <your paths>
- Never run cargo fmt on the whole workspace. Check only your crate with cargo fmt, clippy and test using -p <crate>.
- When creating a crate, add a valid Cargo.toml and source file together, so the workspace always loads.
- Commit Cargo.lock only with a change that adds or updates your dependencies.
- If git reports index.lock, wait and retry. Never delete the lock file.
- If another crate causes a failure, report it and do not fix it.
