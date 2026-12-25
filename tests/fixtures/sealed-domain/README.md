# Shared files of a sealed domain, as each release stores them

`oneharness-core-<release>/terms.yaml.sealed` is `<root>/files/terms.yaml` exactly as
that release of `oneharness-core` wrote it: 0.44.2 is the last this engine linked that
writes the JSON format, 0.44.4 the first that writes the binary one. `tests/e2e/sealed.rs`
launches a sealed node over each.

Each was recorded by a program depending on `oneharness-core = "=<release>"` that declares
domain `vault` with `files = ["terms.yaml"]`, calls `init`, replaces the key file with 32
bytes of `0x5a`, then `open_live`, writes `written-by: oneharness-core <release>` and a
newline to `terms.yaml` in the area's `files_dir()`, and calls `close`. The domain and file
names are authenticated with the content, so a fixture opens under those names alone.
