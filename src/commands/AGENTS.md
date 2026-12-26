# Command handlers

- Give each independent CLI its own module and register it in `mod.rs`. Keep Claude and Codex in separate files. Share session parsing and lookup infrastructure through `sessions.rs`.
- Extend a family only when the commands genuinely share operand semantics and validation. For example, `filesystem.rs` covers file and directory arguments, and `transfer.rs` covers sources and destinations for mv, cp and ln. Shared lookup infrastructure alone does not justify grouping unrelated CLIs.
- Keep syntax, argument roles, validation and command-specific ranking in this directory. Use `../sources/` for data access, caching and fixed queries. Keep remote lookups opt-in.
- Let history, learned templates and live names compete under the same ranking rules. Users own exclusions through `foreshell never`. Do not add command or flag blacklists, special repetition requirements or category penalties.
- Preserve quoting, privacy and checks for invalid arguments. A missing file can invalidate a candidate. An unavailable lookup should allow history fallback.
- Test short prefixes, learned follow-ups, exclusions and restoration. Use isolated fixtures for live queries and check existing suggestions after adding a handler.
