# Agent instructions

## Intellectual property — never commit Stellaris game files

To respect Paradox Interactive's intellectual property (and third-party mod authors' IP):

- **Never** copy, vendor, or commit any Stellaris game files, scripts (`common/`, `events/`, `localisation/`, etc.), assets, or third-party mod files into this repository — not even in `test/` or documentation.
- **Tests must use only minimal, hand-written synthetic test data**, never files or excerpts copied from a Stellaris installation.
- Inspecting a local Stellaris installation during development or reading it dynamically at runtime is fine, as long as none of its files or verbatim contents are committed to the repo.

See also [CLAUDE.md](CLAUDE.md) for additional project notes (such as the private test corpus).
