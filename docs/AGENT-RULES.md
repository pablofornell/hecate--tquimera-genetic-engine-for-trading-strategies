# Rules for subagents

- Read `docs/SPEC.md` first. It is the contract. If it is wrong or not complete, choose the simplest correct rule and
  say so in the report. If the choice changes another module, stop and report.
- Continue until your task is complete and checked.
- Change only the files in your brief. Others work in the same folder at the same time. Never change the engine repository.
- **No local cargo.** Use `scripts/node.sh <your-name> '<commands>'`. Always use the same name. Exit 125 = still running:
  `cd ~/.cache/tquimera-node/<your-name> && timeout 110 .dccs/bin/dccs logs <job> --follow`. Use `cargo nextest run`.
  The job sees half-done files of others: check your modules with filters and tell their errors from yours.
  Wait if the node is busy. Do not hide an exit code behind `| tail`.
- Run independent checks at the same time, at most 2 jobs. A second job at the same time needs a second name.
- Do not print `.dccs/config.json`. Do not commit or stage. Delete only files that you made.
- MVP: small, clear code. No abstraction without a second user. Comments say why. No `unwrap` on user input.
- `rustfmt --edition 2021 <your files>` and `cargo clippy --all-targets -- -D warnings` must be clean for your files.
- Text for people is in short, simple English.
- Tests must be able to fail: check the important ones with a planted error, then remove it.
- Final report, 25 lines or less: files, public functions, checks with real results, decisions, open problems.
